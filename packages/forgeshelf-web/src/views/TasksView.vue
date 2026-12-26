<script setup lang="ts">
import { isForbiddenError, type Source, type Task, type TaskLog, type TaskLogEvent } from '@forgeshelf/client';
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';

import { client } from '@/services/client';
import { errorMessage } from '@/services/errors';
import { relativeTime } from '@/services/format';
import { useAuth } from '@/store';

const { t, locale } = useI18n();
const auth = useAuth();

const running = ref<Task[]>([]);
const recent = ref<Task[]>([]);
const sources = ref<Source[]>([]);
const loading = ref(true);
const loadError = ref<string | null>(null);
/** Whether the live stream is connected. */
const live = ref(false);

const selected = ref<Task | null>(null);
const logsOpen = ref(false);
const logsBox = ref<HTMLElement | null>(null);

const HISTORY = 50;
/** The tasks are refused: no stream either. */
let forbidden = false;

async function load() {
  loadError.value = null;
  try {
    const [tasks, list] = await Promise.all([client.listTasks(), client.listSources().catch(() => [])]);
    running.value = tasks.running;
    recent.value = tasks.recent;
    sources.value = list;
  } catch (e) {
    forbidden = isForbiddenError(e);
    loadError.value = errorMessage(e, t);
  } finally {
    loading.value = false;
  }
}

let stream: EventSource | null = null;
let unmounted = false;

function onTask(task: Task) {
  running.value = running.value.filter((r) => r.id !== task.id);
  if (task.status === 'running') {
    running.value = [...running.value, task];
  } else if (task.summary || task.error) {
    recent.value = [task, ...recent.value.filter((r) => r.id !== task.id)].slice(0, HISTORY);
  }
  if (selected.value?.id === task.id) {
    selected.value = { ...task, logs: selected.value.logs };
  }
}

async function onLog(event: TaskLogEvent) {
  if (selected.value?.id !== event.taskId) return;
  const line: TaskLog = { at: event.at, level: event.level, message: event.message };
  selected.value = { ...selected.value, logs: [...(selected.value.logs ?? []), line] };
  // Follow the end while new lines arrive.
  await nextTick();
  logsBox.value?.scrollTo({ top: logsBox.value.scrollHeight });
}

/** EventSource.CLOSED, which test environments may lack. */
const CLOSED = 2;
const RETRY_MS = 5000;
const MAX_RETRY_MS = 60_000;
/** Refusals in a row, the session still valid, before giving up. */
const MAX_REFUSALS = 3;
let refusals = 0;
let retry: ReturnType<typeof setTimeout> | undefined;
let retryMs = RETRY_MS;
/** The stream dropped since the tasks were loaded. */
let missed = false;

function connect() {
  const current = client.taskEvents();
  stream = current;
  current.onopen = () => {
    live.value = true;
    retryMs = RETRY_MS;
    refusals = 0;
    if (missed) void load();
    missed = false;
  };
  current.onerror = () => {
    live.value = false;
    missed = true;
    // The browser retries network errors by itself, but gives up on an
    // HTTP error: a 401 there reaches no request handler, so ask the API
    // (a 401 signs out), then open a new stream, unless the server keeps
    // refusing it to a valid session (no read on the instance any more).
    if (current.readyState !== CLOSED) return;
    current.close();
    void client.me().then(
      () => {
        if (++refusals < MAX_REFUSALS) reconnectLater();
      },
      () => reconnectLater()
    );
  };
  current.addEventListener('task', (e) => onTask(JSON.parse((e as MessageEvent).data)));
  current.addEventListener('log', (e) => onLog(JSON.parse((e as MessageEvent).data)));
  current.addEventListener('lagged', () => load());
}

function reconnectLater() {
  if (unmounted) return;
  clearTimeout(retry);
  retry = setTimeout(() => {
    if (!unmounted) connect();
  }, retryMs);
  retryMs = Math.min(retryMs * 2, MAX_RETRY_MS);
}

onMounted(async () => {
  await load();
  // Left during the first load: a stream opened now would never be closed.
  if (!unmounted && !forbidden && auth.canReadInstance) connect();
});
onBeforeUnmount(() => {
  unmounted = true;
  clearTimeout(retry);
  stream?.close();
});

async function open(task: Task) {
  selected.value = task;
  logsOpen.value = true;
  try {
    selected.value = await client.getTask(task.id);
  } catch (e) {
    selected.value = { ...task, error: errorMessage(e, t) };
  }
}

function sourceName(id: string | null): string | null {
  if (!id) return null;
  const s = sources.value.find((x) => x.id === id);
  return s ? `${s.owner}/${s.repo}` : null;
}

function duration(task: Task): string {
  if (!task.finishedAt) return '';
  const secs = Math.max(0, Math.round((Date.parse(task.finishedAt) - Date.parse(task.startedAt)) / 1000));
  return secs < 60 ? t('tasks.seconds', { n: secs }) : t('tasks.minutes', { n: Math.round(secs / 60) });
}

const STATUS_COLORS: Record<Task['status'], string> = {
  queued: 'grey',
  running: 'info',
  succeeded: 'success',
  failed: 'error',
};
const LEVEL_COLORS: Record<TaskLog['level'], string> = { info: '', warn: 'text-warning', error: 'text-error' };

const empty = computed(() => running.value.length === 0 && recent.value.length === 0);
</script>

<template>
  <div class="d-flex align-center flex-wrap ga-2 mb-2">
    <h1 class="text-h4">{{ t('tasks.title') }}</h1>
    <v-spacer />
    <v-chip
      size="small"
      variant="tonal"
      :color="live ? 'success' : undefined"
      :prepend-icon="live ? 'mdi-access-point' : 'mdi-access-point-off'"
      data-test="live"
    >
      {{ live ? t('tasks.live') : t('tasks.offline') }}
    </v-chip>
  </div>
  <p class="text-medium-emphasis mb-6">{{ t('tasks.intro') }}</p>

  <v-alert v-if="loadError" type="error" variant="tonal" class="mb-4">{{ loadError }}</v-alert>
  <v-progress-linear v-if="loading" indeterminate color="accent" class="mb-4" />

  <v-card v-if="!loading && !loadError && empty" variant="outlined" class="pa-6 text-center text-medium-emphasis" data-test="no-tasks">
    {{ t('tasks.empty') }}
  </v-card>
  <v-card v-else-if="!loading && !loadError" variant="outlined">
    <v-table data-test="tasks">
      <thead>
        <tr>
          <th>{{ t('tasks.kind') }}</th>
          <th>{{ t('tasks.status') }}</th>
          <th>{{ t('tasks.result') }}</th>
          <th>{{ t('tasks.started') }}</th>
          <th>{{ t('tasks.duration') }}</th>
        </tr>
      </thead>
      <tbody>
        <tr
          v-for="task in [...running, ...recent]"
          :key="task.id"
          class="cursor-pointer"
          tabindex="0"
          :data-test="`task-${task.id}`"
          @click="open(task)"
          @keydown.enter="open(task)"
        >
          <td>
            <div class="font-weight-medium">{{ t(`tasks.kinds.${task.kind}`) }}</div>
            <div v-if="sourceName(task.sourceId)" class="text-caption text-medium-emphasis">{{ sourceName(task.sourceId) }}</div>
          </td>
          <td>
            <v-chip size="small" variant="tonal" :color="STATUS_COLORS[task.status]" data-test="task-status">
              <v-progress-circular v-if="task.status === 'running'" indeterminate size="12" width="2" class="me-1" />
              {{ t(`tasks.statuses.${task.status}`) }}
            </v-chip>
          </td>
          <td class="text-body-2" :class="{ 'text-error': task.error }" data-test="task-result">{{ task.error ?? task.summary ?? '' }}</td>
          <td class="text-body-2 text-no-wrap">{{ relativeTime(task.startedAt, locale) }}</td>
          <td class="text-body-2 text-no-wrap">{{ duration(task) }}</td>
        </tr>
      </tbody>
    </v-table>
  </v-card>

  <v-dialog v-model="logsOpen" max-width="860" scrollable>
    <v-card v-if="selected" :title="t(`tasks.kinds.${selected.kind}`)" :subtitle="new Date(selected.startedAt).toLocaleString(locale)">
      <v-card-text>
        <div class="mb-2 d-flex align-center ga-2">
          <v-chip size="small" variant="tonal" :color="STATUS_COLORS[selected.status]">{{ t(`tasks.statuses.${selected.status}`) }}</v-chip>
          <span class="text-body-2" :class="{ 'text-error': selected.error }">{{ selected.error ?? selected.summary ?? '' }}</span>
        </div>
        <div ref="logsBox" class="logs pa-3 rounded" data-test="task-logs">
          <div v-if="!selected.logs?.length" class="text-medium-emphasis">{{ t('tasks.noLogs') }}</div>
          <div v-for="(line, i) in selected.logs ?? []" :key="i" :class="LEVEL_COLORS[line.level]">
            <span class="text-medium-emphasis">{{ new Date(line.at).toLocaleTimeString(locale) }}</span>
            {{ line.message }}
          </div>
        </div>
      </v-card-text>
      <v-card-actions>
        <v-spacer />
        <v-btn variant="text" @click="logsOpen = false">{{ t('tasks.close') }}</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>
</template>

<style scoped>
.logs {
  background: rgba(var(--v-theme-on-surface), 0.06);
  font-family: ui-monospace, monospace;
  font-size: 0.8125rem;
  max-height: 24rem;
  overflow-y: auto;
  white-space: pre-wrap;
}
.cursor-pointer {
  cursor: pointer;
}
</style>
