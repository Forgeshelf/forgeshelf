<script setup lang="ts">
import type { GrantLevel, GrantObject, GroupRule, RuleProvider } from '@forgeshelf/client';
import { computed, onMounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';

import ConfirmDialog from '@/components/ConfirmDialog.vue';
import { client } from '@/services/client';
import { errorMessage } from '@/services/errors';
import { useAuth } from '@/store';

/** Shelves and sources a grant may target, as `kind:id` with their names. */
const props = defineProps<{ targets: { value: string; title: string }[] }>();
const emit = defineEmits<{ notify: [text: string, color?: string] }>();

const { t } = useI18n();
const auth = useAuth();

const PROVIDERS: RuleProvider[] = ['oidc', 'github', 'ldap'];
const LEVELS: GrantLevel[] = ['read', 'maintain', 'admin'];

const rules = ref<GroupRule[]>([]);
const loadError = ref<string | null>(null);

async function load() {
  loadError.value = null;
  try {
    rules.value = await client.listGroupRules();
  } catch (e) {
    loadError.value = errorMessage(e, t);
  }
}
onMounted(load);

function gives(rule: GroupRule): string {
  if (rule.role === 'admin') return t('groupRules.givesAdmin');
  const target =
    rule.object === 'instance'
      ? t('users.instance')
      : (props.targets.find((x) => x.value === `${rule.object}:${rule.objectId}`)?.title ?? t('users.unknownTarget'));
  return `${target} · ${t(`users.level.${rule.level}`)}`;
}

// --- new rule ----------------------------------------------------------

const open = ref(false);
const form = ref({
  provider: 'oidc' as RuleProvider,
  group: '',
  kind: 'grant' as 'admin' | 'grant',
  target: 'instance',
  level: 'read' as GrantLevel,
});
const saving = ref(false);
const formError = ref<string | null>(null);
const valid = computed(() => form.value.group.trim().length > 0);
const targetItems = computed(() => [{ value: 'instance', title: t('users.instance') }, ...props.targets]);

function openCreate() {
  form.value = { provider: 'oidc', group: '', kind: 'grant', target: 'instance', level: 'read' };
  formError.value = null;
  open.value = true;
}

async function save() {
  const f = form.value;
  saving.value = true;
  formError.value = null;
  try {
    if (f.kind === 'admin') {
      await client.createGroupRule({ provider: f.provider, group: f.group.trim(), role: 'admin' });
    } else {
      const [object, id] = f.target.split(':') as [GrantObject, string | undefined];
      await client.createGroupRule({
        provider: f.provider,
        group: f.group.trim(),
        object,
        ...(id ? { id } : {}),
        level: f.level,
      });
    }
    emit('notify', t('groupRules.created', { group: f.group.trim() }));
    open.value = false;
    await load();
  } catch (e) {
    formError.value = errorMessage(e, t);
  } finally {
    saving.value = false;
  }
}

// --- delete ------------------------------------------------------------

const confirmOpen = ref(false);
const toDelete = ref<GroupRule | null>(null);
const deleting = ref(false);

function askDelete(rule: GroupRule) {
  toDelete.value = rule;
  confirmOpen.value = true;
}

async function remove() {
  if (!toDelete.value) return;
  deleting.value = true;
  try {
    await client.deleteGroupRule(toDelete.value.id);
    emit('notify', t('groupRules.deleted', { group: toDelete.value.group }));
    confirmOpen.value = false;
    await load();
  } catch (e) {
    emit('notify', errorMessage(e, t), 'error');
  } finally {
    deleting.value = false;
  }
}
</script>

<template>
  <div class="d-flex align-center flex-wrap ga-2 mt-8 mb-2">
    <h2 class="text-h5">{{ t('groupRules.title') }}</h2>
    <v-spacer />
    <v-btn variant="tonal" prepend-icon="mdi-account-group" data-test="create-rule" @click="openCreate">
      {{ t('groupRules.create') }}
    </v-btn>
  </div>
  <p class="text-medium-emphasis mb-4">{{ t('groupRules.intro') }}</p>
  <v-alert v-if="loadError" type="error" variant="tonal" class="mb-4">{{ loadError }}</v-alert>
  <v-card v-else variant="outlined">
    <v-table data-test="group-rules">
      <thead>
        <tr>
          <th>{{ t('groupRules.provider') }}</th>
          <th>{{ t('groupRules.group') }}</th>
          <th>{{ t('groupRules.gives') }}</th>
          <th />
        </tr>
      </thead>
      <tbody>
        <tr v-if="rules.length === 0">
          <td colspan="4" class="text-medium-emphasis">{{ t('groupRules.none') }}</td>
        </tr>
        <tr v-for="rule in rules" :key="rule.id" :data-test="`rule-${rule.group}`">
          <td>{{ t(`groupRules.providers.${rule.provider}`) }}</td>
          <td>
            <code>{{ rule.group }}</code>
            <v-chip
              v-if="rule.deprecated"
              size="small"
              variant="tonal"
              color="warning"
              class="ms-2"
              :title="t('groupRules.deprecatedHint')"
              data-test="rule-deprecated"
            >
              {{ t('groupRules.deprecated') }}
            </v-chip>
          </td>
          <td class="text-body-2" data-test="rule-gives">{{ gives(rule) }}</td>
          <td class="text-end">
            <v-btn
              v-if="auth.isAdmin || rule.role !== 'admin'"
              icon="mdi-delete"
              size="small"
              variant="text"
              color="error"
              :aria-label="t('common.delete')"
              data-test="delete-rule"
              @click="askDelete(rule)"
            />
          </td>
        </tr>
      </tbody>
    </v-table>
  </v-card>

  <v-dialog v-model="open" max-width="520">
    <v-card :title="t('groupRules.create')">
      <v-form @submit.prevent="valid ? save() : undefined">
        <v-card-text>
          <v-alert v-if="formError" type="error" variant="tonal" class="mb-4" data-test="rule-error">{{ formError }}</v-alert>
          <v-select
            v-model="form.provider"
            :items="PROVIDERS.map((p) => ({ value: p, title: t(`groupRules.providers.${p}`) }))"
            :label="t('groupRules.provider')"
            data-test="rule-provider"
            class="mb-4"
          />
          <v-text-field
            v-model="form.group"
            :label="t('groupRules.group')"
            :hint="t('groupRules.groupHint')"
            persistent-hint
            maxlength="200"
            data-test="rule-group"
            class="mb-4"
          />
          <v-radio-group v-model="form.kind" inline data-test="rule-kind">
            <v-radio value="grant" :label="t('groupRules.kindGrant')" />
            <v-radio value="admin" :label="t('groupRules.givesAdmin')" :disabled="!auth.isAdmin" />
          </v-radio-group>
          <template v-if="form.kind === 'grant'">
            <v-select v-model="form.target" :items="targetItems" :label="t('users.target')" data-test="rule-target" class="mb-4" />
            <v-select
              v-model="form.level"
              :items="LEVELS.map((l) => ({ value: l, title: t(`users.level.${l}`) }))"
              :label="t('users.levelLabel')"
              data-test="rule-level"
            />
          </template>
        </v-card-text>
        <v-card-actions>
          <v-spacer />
          <v-btn variant="text" @click="open = false">{{ t('common.cancel') }}</v-btn>
          <v-btn type="submit" color="accent" variant="flat" :loading="saving" :disabled="!valid" data-test="save-rule">
            {{ t('common.save') }}
          </v-btn>
        </v-card-actions>
      </v-form>
    </v-card>
  </v-dialog>

  <ConfirmDialog
    v-if="confirmOpen"
    v-model="confirmOpen"
    :title="t('groupRules.deleteTitle')"
    :message="t('groupRules.deleteMessage', { group: toDelete?.group ?? '' })"
    :confirm-label="t('common.delete')"
    :loading="deleting"
    @confirm="remove"
  />
</template>
