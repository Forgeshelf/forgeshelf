<script setup lang="ts">
import type { Grant, GrantLevel, ManagedUser, Role, RuleProvider, Shelf, Source } from '@forgeshelf/client';
import { computed, onMounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';

import GroupRules from '@/components/GroupRules.vue';
import { client } from '@/services/client';
import { errorMessage } from '@/services/errors';
import { relativeTime } from '@/services/format';
import { useAuth } from '@/store';

const { t, locale } = useI18n();
const auth = useAuth();

const users = ref<ManagedUser[]>([]);
const sources = ref<Source[]>([]);
const shelves = ref<Shelf[]>([]);
const loading = ref(true);
const loadError = ref<string | null>(null);
const snackbar = ref({ show: false, text: '', color: 'success' });

const LEVELS: GrantLevel[] = ['read', 'maintain', 'admin'];
const MIN_PASSWORD = 8;

function notify(text: string, color = 'success') {
  snackbar.value = { show: true, text, color };
}

async function load() {
  loading.value = true;
  loadError.value = null;
  try {
    [users.value, sources.value, shelves.value] = await Promise.all([
      client.listUsers(),
      client.listSources(),
      client.listShelves(),
    ]);
  } catch (e) {
    loadError.value = errorMessage(e, t);
  } finally {
    loading.value = false;
  }
}
onMounted(load);

// --- account dialog (create or edit) ----------------------------------

const accountOpen = ref(false);
const editing = ref<ManagedUser | null>(null);
const form = ref({ username: '', displayName: '', password: '', role: 'user' as Role, disabled: false, rolePinned: false });
const saving = ref(false);
const accountError = ref<string | null>(null);

const isSelf = computed(() => editing.value?.id === auth.user?.id);
const passwordValid = computed(() => {
  const p = form.value.password;
  return editing.value ? p === '' || p.length >= MIN_PASSWORD : p.length >= MIN_PASSWORD;
});
const accountValid = computed(
  () => (editing.value || /^[A-Za-z0-9._-]{1,64}$/.test(form.value.username.trim())) && passwordValid.value
);

function openCreate() {
  editing.value = null;
  form.value = { username: '', displayName: '', password: '', role: 'user', disabled: false, rolePinned: false };
  accountError.value = null;
  accountOpen.value = true;
}

function openEdit(user: ManagedUser) {
  editing.value = user;
  form.value = {
    username: user.username,
    displayName: user.displayName,
    password: '',
    role: user.role,
    disabled: user.disabledAt !== null,
    rolePinned: user.rolePinned,
  };
  identity.value = { provider: 'oidc', subject: '' };
  accountError.value = null;
  accountOpen.value = true;
}

async function saveAccount() {
  saving.value = true;
  accountError.value = null;
  const f = form.value;
  try {
    if (editing.value) {
      await client.updateUser(editing.value.id, {
        displayName: f.displayName.trim() || editing.value.username,
        role: f.role,
        disabled: f.disabled,
        ...(f.password ? { password: f.password } : {}),
        ...(editing.value.provider ? { rolePinned: f.rolePinned } : {}),
      });
      // A new password ends the sessions: the server sent a new one.
      if (f.password && editing.value.id === auth.user?.id) await auth.resume();
      notify(t('users.saved', { name: editing.value.username }));
    } else {
      await client.createUser({
        username: f.username.trim(),
        ...(f.displayName.trim() ? { displayName: f.displayName.trim() } : {}),
        password: f.password,
        role: f.role,
      });
      notify(t('users.created', { name: f.username.trim() }));
    }
    accountOpen.value = false;
    await load();
  } catch (e) {
    accountError.value = errorMessage(e, t);
  } finally {
    saving.value = false;
  }
}

// --- external identity (in the account dialog) -------------------------

const identity = ref({ provider: 'oidc' as RuleProvider, subject: '' });
const linking = ref(false);
const unlocking = ref(false);

function providerName(provider: string): string {
  return t(`groupRules.providers.${provider}`);
}

async function linkIdentity() {
  if (!editing.value) return;
  linking.value = true;
  accountError.value = null;
  try {
    const user = await client.linkIdentity(editing.value.id, identity.value.provider, identity.value.subject.trim());
    editing.value = user;
    notify(t('users.linked', { name: user.username, provider: providerName(identity.value.provider) }));
    await load();
  } catch (e) {
    accountError.value = errorMessage(e, t);
  } finally {
    linking.value = false;
  }
}

async function unlinkIdentity() {
  if (!editing.value) return;
  linking.value = true;
  accountError.value = null;
  try {
    const user = await client.unlinkIdentity(editing.value.id);
    editing.value = user;
    notify(t('users.unlinked', { name: user.username }));
    await load();
  } catch (e) {
    accountError.value = errorMessage(e, t);
  } finally {
    linking.value = false;
  }
}

async function unlockUser() {
  if (!editing.value) return;
  unlocking.value = true;
  accountError.value = null;
  try {
    await client.unlockUser(editing.value.id);
    notify(t('users.unlocked', { name: editing.value.username }));
  } catch (e) {
    accountError.value = errorMessage(e, t);
  } finally {
    unlocking.value = false;
  }
}

// --- permissions dialog ---------------------------------------------

interface GrantRow {
  target: string | null;
  level: GrantLevel;
}

const grantsOpen = ref(false);
const grantsUser = ref<ManagedUser | null>(null);
const instanceLevel = ref<GrantLevel | null>(null);
const rows = ref<GrantRow[]>([]);
const savingGrants = ref(false);
const grantsError = ref<string | null>(null);

/** Shelves and sources a grant may target, as `kind:id`. */
const targets = computed(() => [
  ...shelves.value.map((s) => ({ value: `shelf:${s.id}`, title: t('users.shelfTarget', { name: `${s.format}/${s.slug}` }) })),
  ...sources.value.map((s) => ({ value: `source:${s.id}`, title: t('users.sourceTarget', { name: `${s.owner}/${s.repo}` }) })),
]);
const levelItems = computed(() => LEVELS.map((l) => ({ value: l, title: t(`users.level.${l}`) })));

/** Grants given by hand: the only ones the dialog edits. */
function localGrants(user: ManagedUser): Grant[] {
  return user.grants.filter((g) => (g.origin ?? 'local') === 'local');
}
/** Grants from a provider's group rules, shown read-only. */
const providerGrants = computed(() =>
  (grantsUser.value?.grants ?? []).filter((g) => (g.origin ?? 'local') !== 'local')
);

function openGrants(user: ManagedUser) {
  grantsUser.value = user;
  const local = localGrants(user);
  instanceLevel.value = local.find((g) => g.object === 'instance')?.level ?? null;
  rows.value = local
    .filter((g) => g.object !== 'instance')
    .map((g) => ({ target: `${g.object}:${g.id}`, level: g.level }));
  grantsError.value = null;
  grantsOpen.value = true;
}

async function saveGrants() {
  if (!grantsUser.value) return;
  const grants: Grant[] = [];
  if (instanceLevel.value) grants.push({ object: 'instance', level: instanceLevel.value });
  for (const row of rows.value) {
    if (!row.target) continue;
    const [object, id] = row.target.split(':') as ['shelf' | 'source', string];
    grants.push({ object, id, level: row.level });
  }
  savingGrants.value = true;
  grantsError.value = null;
  try {
    await client.setUserGrants(grantsUser.value.id, grants);
    notify(t('users.grantsSaved', { name: grantsUser.value.username }));
    grantsOpen.value = false;
    await load();
  } catch (e) {
    grantsError.value = errorMessage(e, t);
  } finally {
    savingGrants.value = false;
  }
}

// --- display ---------------------------------------------------------

function targetName(grant: Grant): string {
  if (grant.object === 'instance') return t('users.instance');
  const found = targets.value.find((x) => x.value === `${grant.object}:${grant.id}`);
  return found?.title ?? t('users.unknownTarget');
}

function summary(user: ManagedUser): string {
  if (user.role === 'admin') return t('users.everything');
  if (user.grants.length === 0) return t('users.noGrant');
  return user.grants.map(grantLabel).join(', ');
}

function grantLabel(g: Grant): string {
  const label = `${targetName(g)} · ${t(`users.level.${g.level}`)}`;
  const origin = g.origin ?? 'local';
  return origin === 'local' ? label : `${label} (${t(`groupRules.providers.${origin}`)})`;
}
</script>

<template>
  <div class="d-flex align-center flex-wrap ga-2 mb-2">
    <h1 class="text-h4">{{ t('users.title') }}</h1>
    <v-spacer />
    <v-btn color="accent" prepend-icon="mdi-account-plus" data-test="create-user" @click="openCreate">
      {{ t('users.create') }}
    </v-btn>
  </div>
  <p class="text-medium-emphasis mb-6">{{ t('users.intro') }}</p>

  <v-alert v-if="loadError" type="error" variant="tonal" class="mb-4">{{ loadError }}</v-alert>
  <v-progress-linear v-if="loading" indeterminate color="accent" class="mb-4" />

  <v-card v-if="!loading && !loadError" variant="outlined">
    <v-table data-test="users">
      <thead>
        <tr>
          <th>{{ t('users.user') }}</th>
          <th>{{ t('users.role') }}</th>
          <th>{{ t('users.permissions') }}</th>
          <th>{{ t('users.createdAt') }}</th>
          <th />
        </tr>
      </thead>
      <tbody>
        <tr v-for="user in users" :key="user.id" :data-test="`user-${user.username}`">
          <td>
            <div class="font-weight-medium">{{ user.displayName }}</div>
            <div class="text-body-2 text-medium-emphasis">{{ user.username }}</div>
            <v-chip
              v-if="user.provider"
              size="x-small"
              variant="tonal"
              prepend-icon="mdi-account-key"
              class="mt-1"
              data-test="user-provider"
            >
              {{ t('users.provider', { name: providerName(user.provider) }) }}
            </v-chip>
          </td>
          <td>
            <v-chip size="small" variant="tonal" :color="user.role === 'admin' ? 'accent-text' : undefined">
              {{ user.role === 'admin' ? t('user.roleAdmin') : t('user.roleUser') }}
            </v-chip>
            <v-chip v-if="user.disabledAt" size="small" variant="tonal" color="error" class="ms-1" data-test="disabled">
              {{ t('users.disabled') }}
            </v-chip>
          </td>
          <td class="text-body-2" data-test="grants-summary">{{ summary(user) }}</td>
          <td class="text-body-2">{{ relativeTime(user.createdAt, locale) }}</td>
          <td class="text-end text-no-wrap">
            <v-btn
              v-if="user.role !== 'admin'"
              icon="mdi-shield-key"
              size="small"
              variant="text"
              :aria-label="t('users.editGrants')"
              data-test="edit-grants"
              @click="openGrants(user)"
            />
            <v-btn
              v-if="auth.isAdmin || user.role !== 'admin'"
              icon="mdi-pencil"
              size="small"
              variant="text"
              :aria-label="t('users.edit')"
              data-test="edit-user"
              @click="openEdit(user)"
            />
          </td>
        </tr>
      </tbody>
    </v-table>
  </v-card>

  <v-dialog v-model="accountOpen" max-width="520">
    <v-card :title="editing ? t('users.editTitle', { name: editing.username }) : t('users.create')">
      <v-form @submit.prevent="accountValid ? saveAccount() : undefined">
        <v-card-text>
          <v-alert v-if="accountError" type="error" variant="tonal" class="mb-4" data-test="user-error">{{ accountError }}</v-alert>
          <v-text-field
            v-if="!editing"
            v-model="form.username"
            :label="t('users.username')"
            :hint="t('users.usernameHint')"
            persistent-hint
            autofocus
            autocomplete="off"
            maxlength="64"
            data-test="user-username"
            class="mb-4"
          />
          <v-text-field
            v-model="form.displayName"
            :label="t('users.displayName')"
            maxlength="100"
            data-test="user-display-name"
            class="mb-4"
          />
          <v-text-field
            v-if="!editing?.provider || auth.isAdmin"
            v-model="form.password"
            type="password"
            autocomplete="new-password"
            :label="editing ? t('users.newPassword') : t('users.password')"
            :hint="t('users.passwordHint', { n: MIN_PASSWORD })"
            persistent-hint
            :error="form.password !== '' && !passwordValid"
            data-test="user-password"
            class="mb-4"
          />
          <v-select
            v-model="form.role"
            :items="[
              { value: 'user', title: t('user.roleUser') },
              { value: 'admin', title: t('user.roleAdmin') },
            ]"
            :label="t('users.role')"
            :hint="auth.isAdmin ? t('users.roleHint') : t('users.roleAdminsOnly')"
            persistent-hint
            :disabled="isSelf || !auth.isAdmin"
            data-test="user-role"
            class="mb-4"
          />
          <v-switch
            v-if="editing"
            v-model="form.disabled"
            color="error"
            :label="t('users.disable')"
            :hint="isSelf ? t('users.notYourself') : t('users.disableHint')"
            persistent-hint
            :disabled="isSelf"
            data-test="user-disabled"
          />
          <v-switch
            v-if="editing?.provider"
            v-model="form.rolePinned"
            color="accent"
            :label="t('users.rolePinned')"
            :hint="t('users.rolePinnedHint')"
            persistent-hint
            :disabled="!auth.isAdmin"
            data-test="user-role-pinned"
          />
          <template v-if="editing">
            <v-divider class="my-4" />
            <div class="text-subtitle-2 mb-1">{{ t('users.identity') }}</div>
            <p class="text-body-2 text-medium-emphasis mb-3">{{ t('users.identityHint') }}</p>
            <div v-if="editing.provider" class="d-flex align-center ga-2" data-test="identity-linked">
              <span class="text-body-2 flex-grow-1">
                {{ t('users.linkedTo', { provider: providerName(editing.provider), subject: editing.externalSubject ?? '' }) }}
              </span>
              <v-btn
                variant="tonal"
                color="error"
                :loading="linking"
                :disabled="!editing.hasPassword || !auth.isAdmin"
                data-test="unlink-identity"
                @click="unlinkIdentity"
              >
                {{ t('users.unlink') }}
              </v-btn>
            </div>
            <p v-if="editing.provider && !editing.hasPassword" class="text-caption text-medium-emphasis mt-1">
              {{ t('users.noPasswordUnlink') }}
            </p>
            <div v-if="!editing.provider && auth.isAdmin" class="d-flex ga-2 align-start">
              <v-select
                v-model="identity.provider"
                :items="(['oidc', 'github', 'ldap'] as RuleProvider[]).map((p) => ({ value: p, title: providerName(p) }))"
                :label="t('groupRules.provider')"
                style="max-width: 11rem"
                data-test="identity-provider"
              />
              <v-text-field
                v-model="identity.subject"
                :label="t('users.subject')"
                maxlength="255"
                class="flex-grow-1"
                data-test="identity-subject"
              />
              <v-btn
                variant="tonal"
                class="mt-2"
                :loading="linking"
                :disabled="!identity.subject.trim()"
                data-test="link-identity"
                @click="linkIdentity"
              >
                {{ t('users.link') }}
              </v-btn>
            </div>
            <v-divider class="my-4" />
            <div class="text-subtitle-2 mb-1">{{ t('users.signIn') }}</div>
            <p class="text-body-2 text-medium-emphasis mb-3">{{ t('users.unlockHint') }}</p>
            <v-btn variant="tonal" :loading="unlocking" data-test="unlock-user" @click="unlockUser">
              {{ t('users.unlock') }}
            </v-btn>
          </template>
        </v-card-text>
        <v-card-actions>
          <v-spacer />
          <v-btn variant="text" @click="accountOpen = false">{{ t('common.cancel') }}</v-btn>
          <v-btn type="submit" color="accent" variant="flat" :loading="saving" :disabled="!accountValid" data-test="save-user">
            {{ editing ? t('common.save') : t('users.create') }}
          </v-btn>
        </v-card-actions>
      </v-form>
    </v-card>
  </v-dialog>

  <v-dialog v-model="grantsOpen" max-width="640">
    <v-card :title="t('users.grantsTitle', { name: grantsUser?.username ?? '' })">
      <v-card-text>
        <v-alert v-if="grantsError" type="error" variant="tonal" class="mb-4">{{ grantsError }}</v-alert>
        <p class="text-body-2 text-medium-emphasis mb-4">{{ t('users.grantsIntro') }}</p>
        <v-alert v-if="providerGrants.length" variant="tonal" density="compact" class="mb-4" data-test="provider-grants">
          {{ t('users.providerGrants') }} {{ providerGrants.map(grantLabel).join(', ') }}
        </v-alert>
        <v-select
          v-model="instanceLevel"
          :items="[{ value: null, title: t('users.level.none') }, ...levelItems]"
          :label="t('users.instanceLevel')"
          :hint="t('users.instanceHint')"
          persistent-hint
          data-test="instance-level"
          class="mb-6"
        />
        <div v-for="(row, i) in rows" :key="i" class="d-flex ga-2 align-center" :data-test="`grant-row-${i}`">
          <v-select v-model="row.target" :items="targets" :label="t('users.target')" class="flex-grow-1" data-test="grant-target" />
          <v-select v-model="row.level" :items="levelItems" :label="t('users.levelLabel')" style="max-width: 11rem" data-test="grant-level" />
          <v-btn icon="mdi-delete" variant="text" color="error" :aria-label="t('common.delete')" data-test="remove-grant" @click="rows.splice(i, 1)" />
        </div>
        <v-btn variant="tonal" prepend-icon="mdi-plus" data-test="add-grant" @click="rows.push({ target: null, level: 'read' })">
          {{ t('users.addGrant') }}
        </v-btn>
      </v-card-text>
      <v-card-actions>
        <v-spacer />
        <v-btn variant="text" @click="grantsOpen = false">{{ t('common.cancel') }}</v-btn>
        <v-btn color="accent" variant="flat" :loading="savingGrants" data-test="save-grants" @click="saveGrants">
          {{ t('common.save') }}
        </v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <GroupRules v-if="!loading && !loadError" :targets="targets" @notify="notify" />

  <v-snackbar v-model="snackbar.show" :color="snackbar.color" timeout="4000" data-test="snackbar">{{ snackbar.text }}</v-snackbar>
</template>
