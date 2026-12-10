<script setup lang="ts">
import type { CreatedReadToken, ReadToken, Shelf } from '@forgeshelf/client';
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

const tokens = ref<ReadToken[]>([]);
const loading = ref(true);
const loadError = ref<string | null>(null);
const snackbar = ref({ show: false, text: '', color: 'success' });

const createOpen = ref(false);
const name = ref('');
const expiry = ref<number | null>(null);
/** Repositories the new token reads; empty: every repository. */
const shelfIds = ref<string[]>([]);
const shelves = ref<Shelf[]>([]);
const creating = ref(false);
const createError = ref<string | null>(null);
const created = ref<CreatedReadToken | null>(null);

const toRevoke = ref<ReadToken | null>(null);
const confirmOpen = ref(false);
const revoking = ref(false);

const EXPIRIES: (number | null)[] = [30, 90, 365, null];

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

function notify(text: string, color = 'success') {
  snackbar.value = { show: true, text, color };
}

async function load() {
  loading.value = true;
  loadError.value = null;
  try {
    tokens.value = await client.listReadTokens();
    shelves.value = await client.listShelves().catch(() => []);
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
  shelfIds.value = [];
  createError.value = null;
  created.value = null;
  createOpen.value = true;
}

async function create() {
  creating.value = true;
  createError.value = null;
  try {
    created.value = await client.createReadToken(name.value.trim(), expiry.value, shelfIds.value);
    await load();
  } catch (e) {
    createError.value = errorMessage(e, t);
  } finally {
    creating.value = false;
  }
}

function askRevoke(token: ReadToken) {
  toRevoke.value = token;
  confirmOpen.value = true;
}

async function revoke() {
  if (!toRevoke.value) return;
  revoking.value = true;
  try {
    await client.revokeReadToken(toRevoke.value.id);
    notify(t('tokens.revoked', { name: toRevoke.value.name }));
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

function status(token: ReadToken): { label: string; color: string } {
  if (token.revokedAt) return { label: t('tokens.status.revoked'), color: 'error' };
  if (!token.active) return { label: t('tokens.status.expired'), color: 'warning' };
  return { label: t('tokens.status.active'), color: 'success' };
}

function shelfLabel(shelf: Shelf): string {
  return shelf.slug === 'default' ? `${shelf.format} (${shelf.name})` : `${shelf.format}/${shelf.slug}`;
}

function scope(token: ReadToken): string {
  if (token.scope === 'none') return t('tokens.noRepository');
  if (!token.shelfIds?.length) return t('tokens.everyRepository');
  return token.shelfIds
    .map((id) => {
      const s = shelves.value.find((x) => x.id === id);
      return s ? shelfLabel(s) : t('tokens.deletedRepository');
    })
    .join(', ');
}

function date(iso: string | null, fallback: string): string {
  return iso ? relativeTime(iso, locale.value) : fallback;
}
</script>

<template>
  <div class="d-flex align-center flex-wrap ga-2 mb-2">
    <h1 class="text-h4">{{ t('tokens.title') }}</h1>
    <v-spacer />
    <v-btn color="accent" prepend-icon="mdi-plus" data-test="create-token" @click="openCreate">
      {{ t('tokens.create') }}
    </v-btn>
  </div>
  <p class="text-medium-emphasis mb-6">{{ t('tokens.intro') }}</p>

  <v-alert v-if="loadError" type="error" variant="tonal" class="mb-4">{{ loadError }}</v-alert>
  <v-progress-linear v-if="loading" indeterminate color="accent" class="mb-4" />

  <v-card v-if="!loading && !loadError && tokens.length === 0" variant="outlined" class="pa-6 text-center text-medium-emphasis" data-test="no-tokens">
    {{ t('tokens.empty') }}
  </v-card>
  <v-card v-else-if="!loading && !loadError" variant="outlined">
    <v-table data-test="tokens">
      <thead>
        <tr>
          <th>{{ t('tokens.name') }}</th>
          <th>{{ t('tokens.status.label') }}</th>
          <th>{{ t('tokens.scope') }}</th>
          <th>{{ t('tokens.createdAt') }}</th>
          <th>{{ t('tokens.lastUsedAt') }}</th>
          <th>{{ t('tokens.expiresAt') }}</th>
          <th />
        </tr>
      </thead>
      <tbody>
        <tr v-for="token in tokens" :key="token.id" :data-test="`token-${token.name}`">
          <td class="font-weight-medium">{{ token.name }}</td>
          <td>
            <v-chip size="small" variant="tonal" :color="status(token).color">{{ status(token).label }}</v-chip>
          </td>
          <td class="text-body-2" data-test="token-scope">{{ scope(token) }}</td>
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
              data-test="revoke-token"
              @click="askRevoke(token)"
            />
          </td>
        </tr>
      </tbody>
    </v-table>
  </v-card>

  <v-dialog v-model="createOpen" max-width="560" :persistent="!!created">
    <v-card :title="created ? t('tokens.createdTitle') : t('tokens.create')">
      <!-- A form: Enter creates the token, like the other dialogs. -->
      <v-form @submit.prevent="created || !name.trim() ? undefined : create()">
      <v-card-text v-if="!created">
        <v-alert v-if="createError" type="error" variant="tonal" class="mb-4" data-test="token-error">{{ createError }}</v-alert>
        <v-text-field
          v-model="name"
          :label="t('tokens.name')"
          :hint="t('tokens.nameHint')"
          persistent-hint
          autofocus
          counter="100"
          maxlength="100"
          data-test="token-name"
          class="mb-4"
        />
        <v-select
          v-model="expiry"
          :items="expiries.map((d) => ({ value: d, title: d ? t('tokens.days', { n: d }) : t('tokens.noExpiry') }))"
          :label="t('tokens.expiresAt')"
          :hint="maxDays !== null ? t('tokens.externalLimit', { n: maxDays }) : undefined"
          :persistent-hint="maxDays !== null"
          data-test="token-expiry"
          class="mb-4"
        />
        <v-autocomplete
          v-model="shelfIds"
          :items="shelves.map((s) => ({ value: s.id, title: shelfLabel(s) }))"
          :label="t('tokens.scope')"
          :hint="t('tokens.scopeHint')"
          persistent-hint
          multiple
          chips
          closable-chips
          data-test="token-shelves"
        />
      </v-card-text>
      <v-card-text v-else>
        <v-alert type="warning" variant="tonal" class="mb-4">{{ t('tokens.secretOnce') }}</v-alert>
        <div class="d-flex align-center ga-2 mb-4">
          <code class="text-body-2 flex-grow-1 text-break user-select-all" data-test="token-secret">{{ created.secret }}</code>
          <v-btn icon="mdi-content-copy" variant="text" :aria-label="t('tokens.copy')" @click="copy(created.secret)" />
        </div>
        <p class="text-body-2 text-medium-emphasis">{{ t('tokens.usage') }}</p>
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
            :disabled="!name.trim()"
            data-test="save-token"
          >
            {{ t('tokens.create') }}
          </v-btn>
        </template>
        <v-btn v-else color="accent" variant="flat" data-test="close-token" @click="closeCreate">{{ t('tokens.done') }}</v-btn>
      </v-card-actions>
      </v-form>
    </v-card>
  </v-dialog>

  <ConfirmDialog
    v-model="confirmOpen"
    :title="t('tokens.revokeTitle')"
    :message="t('tokens.revokeMessage', { name: toRevoke?.name ?? '' })"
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
