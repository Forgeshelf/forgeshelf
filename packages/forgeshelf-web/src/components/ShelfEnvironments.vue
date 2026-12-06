<script setup lang="ts">
import type { Environment, Shelf } from '@forgeshelf/client';
import { onMounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';

import ConfirmDialog from '@/components/ConfirmDialog.vue';
import { client } from '@/services/client';
import { errorMessage } from '@/services/errors';
import { relativeTime } from '@/services/format';

const props = defineProps<{
  shelf: Shelf;
  /** Repository root for the format, e.g. `https://host/apt`. */
  root: string;
  canAdmin: boolean;
}>();
const emit = defineEmits<{ notify: [text: string, color: string] }>();
const { t, locale } = useI18n();

const environments = ref<Environment[]>([]);
const busy = ref<string | null>(null);

async function load() {
  try {
    environments.value = await client.listEnvironments(props.shelf.id);
  } catch (e) {
    emit('notify', errorMessage(e, t), 'error');
  }
}
onMounted(load);

/** Where clients point for the environment. */
function address(env: Environment): string {
  if (props.shelf.format === 'apt') return t('environments.aptSuite', { root: props.root, name: env.name });
  if (props.shelf.format === 'rpm') return `${props.root}/${env.name}`;
  return `${props.root}/${env.name}/repo`;
}

async function act(env: Environment, action: 'promote' | 'rollback') {
  busy.value = `${action}-${env.id}`;
  try {
    if (action === 'promote') await client.promoteEnvironment(env.id);
    else await client.rollbackEnvironment(env.id);
    emit('notify', t(`environments.${action}d`, { name: env.name }), 'success');
    await load();
  } catch (e) {
    emit('notify', errorMessage(e, t), 'error');
  } finally {
    busy.value = null;
  }
}

const createOpen = ref(false);
const name = ref('');
const channel = ref<Environment['channel']>('stable');
const creating = ref(false);
const createError = ref<string | null>(null);
const NAME = /^[a-z][a-z0-9-]{0,31}$/;

function openCreate() {
  name.value = '';
  channel.value = 'stable';
  createError.value = null;
  createOpen.value = true;
}

async function create() {
  creating.value = true;
  createError.value = null;
  try {
    await client.createEnvironment(props.shelf.id, name.value.trim(), channel.value);
    createOpen.value = false;
    emit('notify', t('environments.created', { name: name.value.trim() }), 'success');
    await load();
  } catch (e) {
    createError.value = errorMessage(e, t);
  } finally {
    creating.value = false;
  }
}

const toDelete = ref<Environment | null>(null);
const confirmOpen = ref(false);
const deleting = ref(false);

async function remove() {
  if (!toDelete.value) return;
  deleting.value = true;
  try {
    await client.deleteEnvironment(toDelete.value.id);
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
  <div class="d-flex align-center mt-3">
    <div class="text-overline">{{ t('environments.title') }}</div>
    <v-spacer />
    <v-btn v-if="canAdmin" size="small" variant="text" prepend-icon="mdi-plus" :data-test="`create-env-${shelf.format}`" @click="openCreate">
      {{ t('environments.create') }}
    </v-btn>
  </div>
  <div v-if="environments.length === 0" class="text-body-2 text-medium-emphasis" :data-test="`no-envs-${shelf.format}`">
    {{ t('environments.empty') }}
  </div>
  <v-table v-else density="compact" :data-test="`envs-${shelf.format}`">
    <tbody>
      <tr v-for="env in environments" :key="env.id" :data-test="`env-${shelf.format}-${env.name}`">
        <td>
          <div class="font-weight-medium">{{ env.name }}</div>
          <code class="text-caption">{{ address(env) }}</code>
        </td>
        <td class="text-body-2">
          <template v-if="env.versions[0]">
            {{ t('repositories.packages', env.versions[0].packages) }} ·
            {{ t('environments.from', { channel: t(`repositories.channel.${env.channel}`) }) }}
            <v-chip v-if="env.versions[0].source === 'rollback'" size="x-small" variant="tonal" color="warning" class="ms-1">
              {{ t('environments.rolledBack') }}
            </v-chip>
          </template>
          <span v-else class="text-medium-emphasis">{{ t('environments.notPromoted') }}</span>
        </td>
        <td class="text-caption text-medium-emphasis text-no-wrap">
          <template v-if="env.versions[0]">{{ t('environments.promotedAt', { when: relativeTime(env.versions[0].promotedAt, locale) }) }}</template>
        </td>
        <td v-if="canAdmin" class="text-end text-no-wrap">
          <v-btn
            size="small"
            variant="text"
            prepend-icon="mdi-arrow-up-bold"
            :loading="busy === `promote-${env.id}`"
            data-test="promote-env"
            @click="act(env, 'promote')"
          >
            {{ t('environments.promote') }}
          </v-btn>
          <v-btn
            size="small"
            variant="text"
            prepend-icon="mdi-undo"
            :disabled="env.versions.length < 2"
            :loading="busy === `rollback-${env.id}`"
            data-test="rollback-env"
            @click="act(env, 'rollback')"
          >
            {{ t('environments.rollback') }}
          </v-btn>
          <v-btn
            icon="mdi-delete"
            size="small"
            variant="text"
            color="error"
            :aria-label="t('common.delete')"
            data-test="delete-env"
            @click="(toDelete = env), (confirmOpen = true)"
          />
        </td>
      </tr>
    </tbody>
  </v-table>

  <v-dialog v-model="createOpen" max-width="460">
    <v-card :title="t('environments.create')">
      <v-form @submit.prevent="NAME.test(name.trim()) ? create() : undefined">
        <v-card-text>
          <v-alert v-if="createError" type="error" variant="tonal" class="mb-4" data-test="env-error">{{ createError }}</v-alert>
          <v-text-field
            v-model="name"
            :label="t('environments.name')"
            :hint="t('environments.nameHint')"
            persistent-hint
            autofocus
            maxlength="32"
            data-test="env-name"
            class="mb-4"
          />
          <v-select
            v-model="channel"
            :items="[
              { value: 'stable', title: t('repositories.channel.stable') },
              { value: 'prerelease', title: t('repositories.channel.prerelease') },
            ]"
            :label="t('environments.channel')"
          />
        </v-card-text>
        <v-card-actions>
          <v-spacer />
          <v-btn variant="text" @click="createOpen = false">{{ t('common.cancel') }}</v-btn>
          <v-btn type="submit" color="accent" variant="flat" :loading="creating" :disabled="!NAME.test(name.trim())" data-test="save-env">
            {{ t('environments.create') }}
          </v-btn>
        </v-card-actions>
      </v-form>
    </v-card>
  </v-dialog>

  <ConfirmDialog
    v-if="confirmOpen"
    v-model="confirmOpen"
    :title="t('environments.deleteTitle')"
    :message="t('environments.deleteMessage', { name: toDelete?.name ?? '' })"
    :confirm-label="t('common.delete')"
    :loading="deleting"
    @confirm="remove"
  />
</template>
