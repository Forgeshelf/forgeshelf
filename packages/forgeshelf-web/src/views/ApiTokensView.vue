<script setup lang="ts">
import type { ApiToken, ApiTokenScope, CreatedApiToken, GrantLevel, GrantObject, Shelf, Source } from '@forgeshelf/client';
import { computed, onMounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';

import ConfirmDialog from '@/components/ConfirmDialog.vue';
import { client } from '@/services/client';
import { copyText } from '@/services/clipboard';
import { errorMessage } from '@/services/errors';
import { relativeTime } from '@/services/format';
import { useAuth } from '@/store';

const { t, locale } = useI18n();
const auth = useAuth();

const tokens = ref<ApiToken[]>([]);
const loading = ref(true);
const loadError = ref<string | null>(null);
const snackbar = ref({ show: false, text: '', color: 'success' });

/** One row of the scope being built; `id` is the shelf or source. */
interface ScopeRow {
  object: GrantObject;
  id: string | null;
  level: GrantLevel;
}

const createOpen = ref(false);
const name = ref('');
const expiry = ref<number | null>(null);
const rows = ref<ScopeRow[]>([]);
const shelves = ref<Shelf[]>([]);
const sources = ref<Source[]>([]);
const creating = ref(false);
const createError = ref<string | null>(null);
const created = ref<CreatedApiToken | null>(null);

const toRevoke = ref<ApiToken | null>(null);
const confirmOpen = ref(false);
const revoking = ref(false);

const EXPIRIES: (number | null)[] = [30, 90, 365, null];
const LEVELS: GrantLevel[] = ['read', 'maintain', 'admin'];

/** What the signed-in user holds: a token can be given nothing more. */
const perms = computed(() => {
  const p = auth.user?.permissions;
  return {
    instance: p?.instance ?? null,
    shelves: p?.shelves ?? {},
    sources: p?.sources ?? {},
  };
});
const objects = computed<GrantObject[]>(() => {
  const p = perms.value;
  if (p.instance) return ['instance', 'shelf', 'source'];
  const out: GrantObject[] = [];
  if (Object.keys(p.shelves).length) out.push('shelf');
  if (Object.keys(p.sources).length) out.push('source');
  return out;
});

/** Levels the user may give on `row`: up to what they hold there, or on the
 *  whole instance. */
function levels(row: ScopeRow): GrantLevel[] {
  const p = perms.value;
  const held = row.object === 'shelf' ? p.shelves : row.object === 'source' ? p.sources : {};
  // No target yet: the best held on any object of that kind.
  const own = row.id ? [held[row.id]] : Object.values(held);
  const best = [p.instance, ...own].reduce<number>((max, l) => (l ? Math.max(max, LEVELS.indexOf(l)) : max), -1);
  return LEVELS.slice(0, best + 1);
}

/** Accounts from an identity provider: tokens must expire within a limit. */
const maxDays = computed(() => auth.user?.tokenMaxDays ?? null);
const expiries = computed(() => {
  const max = maxDays.value;
  if (max === null) return EXPIRIES;
  const within = EXPIRIES.filter((d): d is number => d !== null && d < max);
  return [...within, max];
});
function defaultExpiry(): number | null {
  return maxDays.value === null ? 90 : Math.min(90, maxDays.value);
}

/** The server lists the tokens of every account to administrators only. */
const othersTokens = computed(() => tokens.value.some((tk) => tk.createdBy.id !== auth.user?.id));

const complete = computed(
  () => name.value.trim() !== '' && rows.value.length > 0 && rows.value.every((r) => r.object === 'instance' || r.id),
);

function notify(text: string, color = 'success') {
  snackbar.value = { show: true, text, color };
}

async function load() {
  loading.value = true;
  loadError.value = null;
  try {
    tokens.value = await client.listApiTokens();
    if (perms.value.instance) {
      shelves.value = await client.listShelves().catch(() => []);
      sources.value = await client.listSources().catch(() => []);
    } else {
      // The lists need a grant on the whole instance: fetch the user's
      // sources one by one. Shelves have no such route and show their id.
      const own = await Promise.all(Object.keys(perms.value.sources).map((id) => client.getSource(id).catch(() => null)));
      sources.value = own.filter((s): s is Source => s !== null);
    }
  } catch (e) {
    loadError.value = errorMessage(e, t);
  } finally {
    loading.value = false;
  }
}
onMounted(load);

function openCreate() {
  name.value = '';
  expiry.value = defaultExpiry();
  rows.value = objects.value.length ? [{ object: objects.value[0], id: null, level: 'read' }] : [];
  createError.value = null;
  created.value = null;
  createOpen.value = true;
}

function addRow() {
  const object = objects.value.includes('source') ? 'source' : objects.value[0];
  if (object) rows.value.push({ object, id: null, level: 'read' });
}

/** A level the row's new target does not allow falls back to the highest
 *  it does. */
function clampLevel(row: ScopeRow) {
  const allowed = levels(row);
  if (!allowed.includes(row.level)) row.level = allowed[allowed.length - 1] ?? 'read';
}

function targets(object: GrantObject): { value: string; title: string }[] {
  const p = perms.value;
  if (object === 'shelf') {
    if (p.instance) return shelves.value.map((s) => ({ value: s.id, title: shelfLabel(s) }));
    return Object.keys(p.shelves).map((id) => {
      const s = shelves.value.find((x) => x.id === id);
      return { value: id, title: s ? shelfLabel(s) : id };
    });
  }
  if (object === 'source') {
    const own = p.instance ? sources.value : sources.value.filter((s) => s.id in p.sources);
    return own.map((s) => ({ value: s.id, title: `${s.owner}/${s.repo}` }));
  }
  return [];
}

async function create() {
  creating.value = true;
  createError.value = null;
  const scopes: ApiTokenScope[] = rows.value.map((r) =>
    r.object === 'instance' ? { object: r.object, level: r.level } : { object: r.object, id: r.id!, level: r.level },
  );
  try {
    // In days: counted on the server's clock, whatever the browser's.
    created.value = await client.createApiToken(name.value.trim(), scopes, expiry.value);
    await load();
  } catch (e) {
    createError.value = errorMessage(e, t);
  } finally {
    creating.value = false;
  }
}

function askRevoke(token: ApiToken) {
  toRevoke.value = token;
  confirmOpen.value = true;
}

async function revoke() {
  if (!toRevoke.value) return;
  revoking.value = true;
  try {
    await client.revokeApiToken(toRevoke.value.id);
    notify(t('apiTokens.revoked', { name: toRevoke.value.name }));
    confirmOpen.value = false;
    await load();
  } catch (e) {
    notify(errorMessage(e, t), 'error');
  } finally {
    revoking.value = false;
  }
}

async function copy(text: string) {
  // No clipboard outside a secure context (plain http): select it by hand.
  if (await copyText(text)) notify(t('tokens.copied'));
  else notify(t('tokens.copyFailed'), 'warning');
}

/** The secret is only in this dialog: it cannot be dismissed by accident, and is
 *  dropped from memory once closed. */
function closeCreate() {
  createOpen.value = false;
  created.value = null;
}

function status(token: ApiToken): { label: string; color: string } {
  if (token.revokedAt) return { label: t('tokens.status.revoked'), color: 'error' };
  if (!token.active) return { label: t('tokens.status.expired'), color: 'warning' };
  return { label: t('tokens.status.active'), color: 'success' };
}

function shelfLabel(shelf: Shelf): string {
  return shelf.slug === 'default' ? `${shelf.format} (${shelf.name})` : `${shelf.format}/${shelf.slug}`;
}

/** `Instance: read`, `Source cli/cli: maintain`… */
function scopeLabel(scope: ApiTokenScope): string {
  const level = t(`users.level.${scope.level}`);
  if (scope.object === 'instance') return `${t('apiTokens.object.instance')}: ${level}`;
  const target =
    scope.object === 'shelf'
      ? shelves.value.find((s) => s.id === scope.id)
      : sources.value.find((s) => s.id === scope.id);
  // Without the instance lists, an unknown shelf is no proof of deletion.
  const label = !target
    ? perms.value.instance
      ? t('apiTokens.deleted')
      : scope.id!
    : 'owner' in target
      ? `${target.owner}/${target.repo}`
      : shelfLabel(target as Shelf);
  return `${t(`apiTokens.object.${scope.object}`)} ${label}: ${level}`;
}

function date(iso: string | null, fallback: string): string {
  return iso ? relativeTime(iso, locale.value) : fallback;
}
</script>

<template>
  <div class="d-flex align-center flex-wrap ga-2 mb-2">
    <h1 class="text-h4">{{ t('apiTokens.title') }}</h1>
    <v-spacer />
    <v-btn color="accent" prepend-icon="mdi-plus" data-test="create-api-token" @click="openCreate">
      {{ t('tokens.create') }}
    </v-btn>
  </div>
  <p class="text-medium-emphasis mb-6">{{ t('apiTokens.intro') }}</p>

  <v-alert v-if="loadError" type="error" variant="tonal" class="mb-4">{{ loadError }}</v-alert>
  <v-progress-linear v-if="loading" indeterminate color="accent" class="mb-4" />

  <v-card
    v-if="!loading && !loadError && tokens.length === 0"
    variant="outlined"
    class="pa-6 text-center text-medium-emphasis"
    data-test="no-api-tokens"
  >
    {{ t('apiTokens.empty') }}
  </v-card>
  <v-card v-else-if="!loading && !loadError" variant="outlined">
    <v-table data-test="api-tokens">
      <thead>
        <tr>
          <th>{{ t('tokens.name') }}</th>
          <th v-if="othersTokens">{{ t('apiTokens.createdBy') }}</th>
          <th>{{ t('tokens.status.label') }}</th>
          <th>{{ t('apiTokens.scope') }}</th>
          <th>{{ t('tokens.createdAt') }}</th>
          <th>{{ t('tokens.lastUsedAt') }}</th>
          <th>{{ t('tokens.expiresAt') }}</th>
          <th />
        </tr>
      </thead>
      <tbody>
        <tr v-for="token in tokens" :key="token.id" :data-test="`api-token-${token.name}`">
          <td class="font-weight-medium">{{ token.name }}</td>
          <td v-if="othersTokens" class="text-body-2" data-test="api-token-creator">{{ token.createdBy.username }}</td>
          <td>
            <v-chip size="small" variant="tonal" :color="status(token).color">{{ status(token).label }}</v-chip>
          </td>
          <td class="text-body-2" data-test="api-token-scope">
            <div v-for="(scope, i) in token.scopes" :key="i">{{ scopeLabel(scope) }}</div>
          </td>
          <td class="text-body-2">{{ date(token.createdAt, '') }}</td>
          <td class="text-body-2">{{ date(token.lastUsedAt, t('tokens.never')) }}</td>
          <td class="text-body-2">{{ token.expiresAt ? date(token.expiresAt, '') : t('tokens.noExpiry') }}</td>
          <td class="text-end">
            <v-btn
              v-if="!token.revokedAt"
              icon="mdi-cancel"
              size="small"
              variant="text"
              color="error"
              :aria-label="t('tokens.revoke')"
              data-test="revoke-api-token"
              @click="askRevoke(token)"
            />
          </td>
        </tr>
      </tbody>
    </v-table>
  </v-card>

  <v-dialog v-model="createOpen" max-width="680" :persistent="!!created">
    <v-card :title="created ? t('tokens.createdTitle') : t('tokens.create')">
      <!-- A form: Enter creates the token, like the other dialogs. -->
      <v-form @submit.prevent="created || !complete ? undefined : create()">
        <v-card-text v-if="!created">
          <v-alert v-if="createError" type="error" variant="tonal" class="mb-4" data-test="api-token-error">{{ createError }}</v-alert>
          <v-text-field
            v-model="name"
            :label="t('tokens.name')"
            :hint="t('apiTokens.nameHint')"
            persistent-hint
            autofocus
            counter="100"
            maxlength="100"
            data-test="api-token-name"
            class="mb-4"
          />
          <v-select
            v-model="expiry"
            :items="expiries.map((d) => ({ value: d, title: d ? t('tokens.days', { n: d }) : t('tokens.noExpiry') }))"
            :label="t('tokens.expiresAt')"
            :hint="maxDays !== null ? t('tokens.externalLimit', { n: maxDays }) : undefined"
            :persistent-hint="maxDays !== null"
            data-test="api-token-expiry"
            class="mb-4"
          />
          <div class="text-subtitle-2 mb-1">{{ t('apiTokens.scope') }}</div>
          <p class="text-body-2 text-medium-emphasis mb-3">{{ t('apiTokens.scopeHint') }}</p>
          <v-alert v-if="!objects.length" type="info" variant="tonal" class="mb-3" data-test="nothing-to-delegate">
            {{ t('apiTokens.nothingToDelegate') }}
          </v-alert>
          <div v-for="(row, i) in rows" :key="i" class="d-flex flex-wrap align-center ga-2 mb-2" :data-test="`scope-${i}`">
            <v-select
              v-model="row.object"
              :items="objects.map((o) => ({ value: o, title: t(`apiTokens.object.${o}`) }))"
              :label="t('apiTokens.objectLabel')"
              density="compact"
              hide-details
              style="max-width: 150px"
              data-test="scope-object"
              @update:model-value="
                row.id = null;
                clampLevel(row);
              "
            />
            <v-autocomplete
              v-if="row.object !== 'instance'"
              v-model="row.id"
              :items="targets(row.object)"
              :label="t(`apiTokens.object.${row.object}`)"
              density="compact"
              hide-details
              class="flex-grow-1"
              style="min-width: 180px"
              data-test="scope-target"
              @update:model-value="clampLevel(row)"
            />
            <v-spacer v-else />
            <v-select
              v-model="row.level"
              :items="levels(row).map((l) => ({ value: l, title: t(`users.level.${l}`) }))"
              :label="t('users.levelLabel')"
              density="compact"
              hide-details
              style="max-width: 150px"
              data-test="scope-level"
            />
            <v-btn
              icon="mdi-close"
              size="small"
              variant="text"
              :disabled="rows.length === 1"
              :aria-label="t('apiTokens.removeScope')"
              @click="rows.splice(i, 1)"
            />
          </div>
          <v-btn v-if="objects.length" variant="text" prepend-icon="mdi-plus" size="small" data-test="add-scope" @click="addRow">
            {{ t('apiTokens.addScope') }}
          </v-btn>
        </v-card-text>
        <v-card-text v-else>
          <v-alert type="warning" variant="tonal" class="mb-4">{{ t('tokens.secretOnce') }}</v-alert>
          <div class="d-flex align-center ga-2 mb-4">
            <code class="text-body-2 flex-grow-1 text-break user-select-all" data-test="api-token-secret">{{ created.secret }}</code>
            <v-btn icon="mdi-content-copy" variant="text" :aria-label="t('tokens.copy')" @click="copy(created.secret)" />
          </div>
          <p class="text-body-2 text-medium-emphasis">{{ t('apiTokens.usage') }}</p>
        </v-card-text>
        <v-card-actions>
          <v-spacer />
          <template v-if="!created">
            <v-btn variant="text" @click="createOpen = false">{{ t('common.cancel') }}</v-btn>
            <v-btn
              type="submit"
              color="accent"
              variant="flat"
              :loading="creating"
              :disabled="!complete"
              data-test="save-api-token"
            >
              {{ t('tokens.create') }}
            </v-btn>
          </template>
          <v-btn v-else color="accent" variant="flat" data-test="close-api-token" @click="closeCreate">{{ t('tokens.done') }}</v-btn>
        </v-card-actions>
      </v-form>
    </v-card>
  </v-dialog>

  <ConfirmDialog
    v-model="confirmOpen"
    :title="t('tokens.revokeTitle')"
    :message="t('apiTokens.revokeMessage', { name: toRevoke?.name ?? '' })"
    :confirm-label="t('tokens.revoke')"
    :loading="revoking"
    @confirm="revoke"
  />

  <v-snackbar v-model="snackbar.show" :color="snackbar.color" timeout="4000" data-test="snackbar">{{ snackbar.text }}</v-snackbar>
</template>

<style scoped>
.user-select-all {
  user-select: all;
}
</style>
