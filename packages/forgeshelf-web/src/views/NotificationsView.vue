<script setup lang="ts">
import type { NotificationChannel, NotificationChannelInput, NotificationTargetInput, Source } from '@forgeshelf/client';
import { computed, onMounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';

import ConfirmDialog from '@/components/ConfirmDialog.vue';
import { client } from '@/services/client';
import { errorMessage } from '@/services/errors';
import { relativeTime } from '@/services/format';

const { t, locale } = useI18n();

type Kind = NotificationTargetInput['kind'];
const KINDS: Kind[] = ['webhook', 'ntfy', 'email'];
const ICONS: Record<Kind, string> = { webhook: 'mdi-webhook', ntfy: 'mdi-bell-ring', email: 'mdi-email' };

const channels = ref<NotificationChannel[]>([]);
const sources = ref<Source[]>([]);
const emailConfigured = ref(true);
const loading = ref(true);
const loadError = ref<string | null>(null);
const snackbar = ref({ show: false, text: '', color: 'success' });
const testing = ref<string | null>(null);

function notify(text: string, color = 'success') {
  snackbar.value = { show: true, text, color };
}

async function load() {
  loadError.value = null;
  try {
    const [list, srcs] = await Promise.all([client.listNotifications(), client.listSources()]);
    channels.value = list.channels;
    emailConfigured.value = list.emailConfigured;
    sources.value = srcs;
  } catch (e) {
    loadError.value = errorMessage(e, t);
  } finally {
    loading.value = false;
  }
}
onMounted(load);

// --- dialog ------------------------------------------------------------

const dialogOpen = ref(false);
const editing = ref<NotificationChannel | null>(null);
const saving = ref(false);
const formError = ref<string | null>(null);
const form = ref({
  name: '',
  kind: 'webhook' as Kind,
  url: '',
  server: 'https://ntfy.sh',
  topic: '',
  to: '',
  /** Typed secret; empty keeps the stored one when editing. */
  secret: '',
  clearSecret: false,
  enabled: true,
  includePrereleases: false,
  sourceIds: [] as string[],
});

/** The stored settings do not decrypt: nothing stored is kept. */
const unreadable = computed(() => !!editing.value?.unreadable);

const hasStoredSecret = computed(() => {
  const target = editing.value?.target;
  if (!target || unreadable.value || target.kind !== form.value.kind) return false;
  return target.kind === 'webhook' ? target.hasSecret : target.kind === 'ntfy' ? target.hasToken : false;
});

/** The stored webhook URL and ntfy topic are never read back: an empty field keeps them. */
const keepsUrl = computed(() => !unreadable.value && editing.value?.target.kind === 'webhook' && form.value.kind === 'webhook');
const serverChanged = computed(() => {
  const target = editing.value?.target;
  return (
    !unreadable.value &&
    target?.kind === 'ntfy' &&
    form.value.kind === 'ntfy' &&
    (target.serverNeedsTopic || form.value.server.trim().replace(/\/+$/, '') !== target.server)
  );
});
/** A kept topic would leave for the new server: it must be typed again. */
const keepsTopic = computed(
  () => !unreadable.value && editing.value?.target.kind === 'ntfy' && form.value.kind === 'ntfy' && !serverChanged.value,
);

const urlPlaceholder = computed(() => {
  const target = editing.value?.target;
  return keepsUrl.value && target?.kind === 'webhook' ? target.url : 'https://ci.example.org/hooks/forgeshelf';
});

/** A stored secret is not carried to a new destination: it must be typed again. */
const destinationChanged = computed(() => {
  const target = editing.value?.target;
  const f = form.value;
  if (!target || target.kind !== f.kind) return false;
  if (target.kind === 'webhook') return f.url.trim() !== '';
  if (target.kind === 'ntfy') return serverChanged.value || f.topic.trim() !== '';
  return false;
});

const secretRequired = computed(() => hasStoredSecret.value && destinationChanged.value && !form.value.clearSecret);

function secretHint(fallback: string): string {
  if (secretRequired.value) return t('notifications.secretAgain');
  return hasStoredSecret.value ? t('notifications.secretKept') : t(fallback);
}

function openCreate() {
  editing.value = null;
  form.value = {
    name: '',
    kind: 'webhook',
    url: '',
    server: 'https://ntfy.sh',
    topic: '',
    to: '',
    secret: '',
    clearSecret: false,
    enabled: true,
    includePrereleases: false,
    sourceIds: [],
  };
  formError.value = null;
  dialogOpen.value = true;
}

function openEdit(channel: NotificationChannel) {
  editing.value = channel;
  const tg = channel.target;
  form.value = {
    name: channel.name,
    kind: tg.kind,
    url: '',
    server: tg.kind === 'ntfy' && !channel.unreadable ? tg.server : 'https://ntfy.sh',
    topic: '',
    to: tg.kind === 'email' ? tg.to.join(', ') : '',
    secret: '',
    clearSecret: false,
    enabled: channel.enabled,
    includePrereleases: channel.includePrereleases,
    sourceIds: [...channel.sourceIds],
  };
  formError.value = null;
  dialogOpen.value = true;
}

/** Secret to send: absent keeps it, '' removes it. */
function secretField(): string | undefined {
  if (form.value.clearSecret) return '';
  return form.value.secret.trim() ? form.value.secret.trim() : undefined;
}

function input(): NotificationChannelInput {
  const f = form.value;
  let target: NotificationTargetInput;
  if (f.kind === 'webhook') target = { kind: 'webhook', url: f.url.trim() || undefined, secret: secretField() };
  else if (f.kind === 'ntfy') target = { kind: 'ntfy', server: f.server.trim(), topic: f.topic.trim() || undefined, token: secretField() };
  else target = { kind: 'email', to: f.to.split(/[\s,;]+/).filter(Boolean) };
  return {
    name: f.name.trim(),
    target,
    enabled: f.enabled,
    includePrereleases: f.includePrereleases,
    sourceIds: f.sourceIds,
  };
}

const valid = computed(() => {
  const f = form.value;
  if (!f.name.trim()) return false;
  if (secretRequired.value && !f.secret.trim()) return false;
  if (f.kind === 'webhook') return (keepsUrl.value && !f.url.trim()) || /^https?:\/\//.test(f.url.trim());
  if (f.kind === 'ntfy') {
    const topic = f.topic.trim();
    return /^https?:\/\//.test(f.server.trim()) && ((keepsTopic.value && !topic) || /^[A-Za-z0-9_-]{1,64}$/.test(topic));
  }
  return f.to.trim().length > 0;
});

async function save() {
  saving.value = true;
  formError.value = null;
  try {
    if (editing.value) await client.updateNotification(editing.value.id, input());
    else await client.createNotification(input());
    notify(t('notifications.saved', { name: form.value.name.trim() }));
    dialogOpen.value = false;
    await load();
  } catch (e) {
    formError.value = errorMessage(e, t);
  } finally {
    saving.value = false;
  }
}

// --- actions -----------------------------------------------------------

async function sendTest(channel: NotificationChannel) {
  testing.value = channel.id;
  try {
    const outcome = await client.testNotification(channel.id);
    if (outcome.ok) notify(t('notifications.testSent', { name: channel.name }));
    else notify(t('notifications.testFailed', { error: outcome.error ?? '' }), 'error');
    await load();
  } catch (e) {
    notify(errorMessage(e, t), 'error');
  } finally {
    testing.value = null;
  }
}

const toDelete = ref<NotificationChannel | null>(null);
const confirmOpen = ref(false);
const deleting = ref(false);

async function remove() {
  if (!toDelete.value) return;
  deleting.value = true;
  try {
    await client.deleteNotification(toDelete.value.id);
    confirmOpen.value = false;
    await load();
  } catch (e) {
    notify(errorMessage(e, t), 'error');
  } finally {
    deleting.value = false;
  }
}

function destination(channel: NotificationChannel): string {
  if (channel.unreadable) return t('notifications.unreadable');
  const tg = channel.target;
  if (tg.kind === 'webhook') return tg.url;
  if (tg.kind === 'ntfy') return `${tg.server}/…`;
  return tg.to.join(', ');
}

function scope(channel: NotificationChannel): string {
  const what = channel.includePrereleases ? t('notifications.withPrereleases') : t('notifications.releasesOnly');
  if (channel.sourceIds.length === 0) return `${t('notifications.allSources')} · ${what}`;
  const names = channel.sourceIds.map((id) => {
    const s = sources.value.find((x) => x.id === id);
    return s ? `${s.owner}/${s.repo}` : id.slice(0, 8);
  });
  return `${names.join(', ')} · ${what}`;
}

const sourceItems = computed(() => sources.value.map((s) => ({ value: s.id, title: `${s.owner}/${s.repo}` })));
</script>

<template>
  <div class="d-flex align-center flex-wrap ga-2 mb-2">
    <h1 class="text-h4">{{ t('notifications.title') }}</h1>
    <v-spacer />
    <v-btn color="accent" prepend-icon="mdi-plus" data-test="create-channel" @click="openCreate">
      {{ t('notifications.create') }}
    </v-btn>
  </div>
  <p class="text-medium-emphasis mb-6">{{ t('notifications.intro') }}</p>

  <v-alert v-if="loadError" type="error" variant="tonal" class="mb-4">{{ loadError }}</v-alert>
  <v-progress-linear v-if="loading" indeterminate color="accent" class="mb-4" />

  <v-card
    v-if="!loading && !loadError && channels.length === 0"
    variant="outlined"
    class="pa-6 text-center text-medium-emphasis"
    data-test="no-channels"
  >
    {{ t('notifications.empty') }}
  </v-card>
  <v-card v-else-if="!loading && !loadError" variant="outlined">
    <v-table data-test="channels">
      <thead>
        <tr>
          <th>{{ t('notifications.name') }}</th>
          <th>{{ t('notifications.scope') }}</th>
          <th>{{ t('notifications.lastDelivery') }}</th>
          <th />
        </tr>
      </thead>
      <tbody>
        <tr v-for="c in channels" :key="c.id" :data-test="`channel-${c.name}`">
          <td>
            <div class="d-flex align-center ga-2">
              <v-icon :icon="ICONS[c.target.kind]" size="small" />
              <span class="font-weight-medium">{{ c.name }}</span>
              <v-chip v-if="!c.enabled" size="x-small" variant="tonal">{{ t('notifications.disabled') }}</v-chip>
            </div>
            <div
              class="text-caption text-break"
              :class="c.unreadable ? 'text-error' : 'text-medium-emphasis'"
              :title="c.unreadable ?? undefined"
              data-test="destination"
            >
              {{ destination(c) }}
            </div>
          </td>
          <td class="text-body-2">{{ scope(c) }}</td>
          <td class="text-body-2" data-test="last-delivery">
            <span v-if="!c.lastSentAt" class="text-medium-emphasis">{{ t('notifications.never') }}</span>
            <span v-else-if="c.lastError" class="text-error">{{ c.lastError }}</span>
            <span v-else class="text-success">{{ t('notifications.sentAt', { when: relativeTime(c.lastSentAt, locale) }) }}</span>
          </td>
          <td class="text-end text-no-wrap">
            <v-btn
              icon="mdi-send"
              size="small"
              variant="text"
              :loading="testing === c.id"
              :aria-label="t('notifications.test')"
              data-test="test-channel"
              @click="sendTest(c)"
            />
            <v-btn icon="mdi-pencil" size="small" variant="text" :aria-label="t('notifications.edit')" data-test="edit-channel" @click="openEdit(c)" />
            <v-btn
              icon="mdi-delete"
              size="small"
              variant="text"
              color="error"
              :aria-label="t('common.delete')"
              data-test="delete-channel"
              @click="(toDelete = c), (confirmOpen = true)"
            />
          </td>
        </tr>
      </tbody>
    </v-table>
  </v-card>

  <v-dialog v-model="dialogOpen" max-width="600" scrollable>
    <v-card :title="editing ? t('notifications.edit') : t('notifications.create')">
      <v-card-text class="pt-4">
        <v-form id="channel-form" @submit.prevent="valid ? save() : undefined">
          <v-alert v-if="formError" type="error" variant="tonal" class="mb-4" data-test="channel-error">{{ formError }}</v-alert>
          <v-alert v-if="unreadable" type="warning" variant="tonal" class="mb-4" data-test="channel-unreadable">
            {{ t('notifications.unreadableEdit') }}
          </v-alert>
          <v-text-field v-model="form.name" :label="t('notifications.name')" maxlength="100" autofocus data-test="channel-name" class="mb-2" />
          <v-btn-toggle v-model="form.kind" mandatory variant="outlined" density="compact" divided class="mb-4" :aria-label="t('notifications.kind')">
            <v-btn v-for="k in KINDS" :key="k" :value="k" :prepend-icon="ICONS[k]" :data-test="`kind-${k}`">{{ t(`notifications.kinds.${k}`) }}</v-btn>
          </v-btn-toggle>

          <template v-if="form.kind === 'webhook'">
            <v-text-field
              v-model="form.url"
              label="URL"
              :placeholder="urlPlaceholder"
              :hint="keepsUrl ? t('notifications.urlKept') : undefined"
              :persistent-hint="keepsUrl"
              persistent-placeholder
              data-test="channel-url"
              class="mb-2"
            />
            <v-text-field
              v-model="form.secret"
              type="password"
              autocomplete="new-password"
              :label="t('notifications.secret')"
              :hint="secretHint('notifications.secretHint')"
              :error="secretRequired && !form.secret.trim()"
              persistent-hint
              :disabled="form.clearSecret"
              data-test="channel-secret"
            />
          </template>
          <template v-else-if="form.kind === 'ntfy'">
            <v-row dense>
              <v-col cols="12" sm="7"><v-text-field v-model="form.server" :label="t('notifications.server')" data-test="channel-server" /></v-col>
              <v-col cols="12" sm="5"><v-text-field
                  v-model="form.topic"
                  :label="t('notifications.topic')"
                  :placeholder="keepsTopic ? '…' : undefined"
                  :hint="keepsTopic ? t('notifications.topicKept') : serverChanged ? t('notifications.topicAgain') : undefined"
                  :persistent-hint="keepsTopic || serverChanged"
                  :error="serverChanged && !form.topic.trim()"
                  persistent-placeholder
                  data-test="channel-topic"
                /></v-col>
            </v-row>
            <v-text-field
              v-model="form.secret"
              type="password"
              autocomplete="new-password"
              :label="t('notifications.token')"
              :hint="secretHint('notifications.tokenHint')"
              :error="secretRequired && !form.secret.trim()"
              persistent-hint
              :disabled="form.clearSecret"
              data-test="channel-token"
            />
          </template>
          <template v-else>
            <v-alert v-if="!emailConfigured" type="warning" variant="tonal" density="compact" class="mb-3" data-test="email-off">
              {{ t('notifications.emailOff') }}
            </v-alert>
            <v-text-field
              v-model="form.to"
              :label="t('notifications.recipients')"
              :hint="t('notifications.recipientsHint')"
              persistent-hint
              data-test="channel-to"
            />
          </template>
          <v-checkbox
            v-if="hasStoredSecret"
            v-model="form.clearSecret"
            :label="t('notifications.clearSecret')"
            density="compact"
            hide-details
            class="mt-2"
          />

          <v-autocomplete
            v-model="form.sourceIds"
            :items="sourceItems"
            :label="t('notifications.sources')"
            :hint="t('notifications.sourcesHint')"
            persistent-hint
            multiple
            chips
            closable-chips
            class="mt-4"
          />
          <v-switch v-model="form.includePrereleases" :label="t('notifications.includePrereleases')" color="accent" inset hide-details />
          <v-switch v-model="form.enabled" :label="t('notifications.enabled')" color="accent" inset hide-details />
        </v-form>
      </v-card-text>
      <v-card-actions>
        <v-spacer />
        <v-btn variant="text" @click="dialogOpen = false">{{ t('common.cancel') }}</v-btn>
        <v-btn type="submit" form="channel-form" color="accent" variant="flat" :disabled="!valid" :loading="saving" data-test="save-channel">
          {{ t('common.save') }}
        </v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <ConfirmDialog
    v-model="confirmOpen"
    :title="t('notifications.deleteTitle')"
    :message="t('notifications.deleteMessage', { name: toDelete?.name ?? '' })"
    :confirm-label="t('common.delete')"
    :loading="deleting"
    @confirm="remove"
  />

  <v-snackbar v-model="snackbar.show" :color="snackbar.color" timeout="4000" data-test="snackbar">{{ snackbar.text }}</v-snackbar>
</template>
