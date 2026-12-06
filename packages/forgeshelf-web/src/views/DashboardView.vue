<script setup lang="ts">
import type { ActivityEvent, Source } from '@forgeshelf/client';
import { computed, onMounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';

import { client } from '@/services/client';
import { errorMessage } from '@/services/errors';
import { relativeTime } from '@/services/format';

const { t, locale } = useI18n();

type ApiState =
  | { kind: 'checking' }
  | { kind: 'up' | 'degraded'; version: string }
  | { kind: 'down' };
const api = ref<ApiState>({ kind: 'checking' });
const sources = ref<Source[]>([]);
const events = ref<ActivityEvent[]>([]);
const loading = ref(true);
const loadError = ref<string | null>(null);

/** New releases over the last week, counted by the server (the feed only
 *  holds the latest events). */
const weekReleases = ref<number | null>(null);

const failing = computed(() => sources.value.filter((s) => s.enabled && s.lastError));
const kpis = computed(() => [
  {
    key: 'sources',
    icon: 'mdi-source-repository',
    color: 'primary',
    label: t('dashboard.sources'),
    value: String(sources.value.length),
    hint: t('dashboard.enabled', { n: sources.value.filter((s) => s.enabled).length }),
  },
  {
    key: 'failing',
    icon: 'mdi-alert-circle',
    color: failing.value.length ? 'error' : 'success',
    label: t('dashboard.failing'),
    value: String(failing.value.length),
    hint: failing.value.length ? t('dashboard.seeBelow') : t('dashboard.allGood'),
  },
  {
    key: 'releases',
    icon: 'mdi-tag-arrow-up',
    color: 'accent',
    label: t('dashboard.newReleases'),
    value: weekReleases.value === null ? '…' : String(weekReleases.value),
    hint: t('dashboard.last7days'),
  },
]);

onMounted(async () => {
  const [health, list, feed, summary] = await Promise.allSettled([
    client.health(),
    client.listSources(),
    client.listEvents(20),
    client.eventsSummary(7),
  ]);
  if (summary.status === 'fulfilled') weekReleases.value = summary.value.releasesPublished;
  // A degraded backend (database down) still answers: tell it from an
  // unreachable one.
  api.value =
    health.status === 'fulfilled'
      ? { kind: health.value.status === 'ok' ? 'up' : 'degraded', version: health.value.version }
      : { kind: 'down' };
  if (list.status === 'fulfilled') sources.value = list.value;
  if (feed.status === 'fulfilled') events.value = feed.value;
  const failed = [list, feed].find((r) => r.status === 'rejected');
  if (failed?.status === 'rejected') loadError.value = errorMessage(failed.reason, t);
  loading.value = false;
});
</script>

<template>
  <div class="d-flex align-center flex-wrap ga-2 mb-6">
    <h1 class="text-h4">{{ t('dashboard.title') }}</h1>
    <v-spacer />
    <v-chip v-if="api.kind === 'up'" color="success" prepend-icon="mdi-check-circle" data-test="api-status">
      {{ t('home.apiUp', { version: api.version }) }}
    </v-chip>
    <v-chip v-else-if="api.kind === 'degraded'" color="warning" prepend-icon="mdi-database-alert" data-test="api-status">
      {{ t('home.apiDegraded', { version: api.version }) }}
    </v-chip>
    <v-chip v-else-if="api.kind === 'down'" color="error" prepend-icon="mdi-alert-circle" data-test="api-status">
      {{ t('home.apiDown') }}
    </v-chip>
    <v-chip v-else prepend-icon="mdi-timer-sand" data-test="api-status">{{ t('home.apiChecking') }}</v-chip>
  </div>

  <v-alert v-if="loadError" type="error" variant="tonal" class="mb-4">{{ loadError }}</v-alert>

  <v-row class="mb-2">
    <v-col v-for="k in kpis" :key="k.key" cols="12" sm="4">
      <v-card variant="outlined" :data-test="`kpi-${k.key}`">
        <v-card-item>
          <template #prepend>
            <v-avatar :color="k.color" variant="tonal"><v-icon :icon="k.icon" /></v-avatar>
          </template>
          <v-card-subtitle>{{ k.label }}</v-card-subtitle>
          <v-card-title class="text-h4">{{ loading ? '…' : k.value }}</v-card-title>
          <div class="text-caption text-medium-emphasis">{{ k.hint }}</div>
        </v-card-item>
      </v-card>
    </v-col>
  </v-row>

  <v-row>
    <v-col cols="12" md="7">
      <v-card variant="outlined" height="100%">
        <v-card-item :title="t('dashboard.activity')" />
        <v-card-text v-if="!loading && events.length === 0" class="text-medium-emphasis" data-test="no-activity">
          {{ t('dashboard.noActivity') }}
        </v-card-text>
        <v-list v-else lines="two" density="comfortable" data-test="activity">
          <v-list-item
            v-for="e in events"
            :key="e.id"
            :to="e.sourceId ? { name: 'source', params: { id: e.sourceId } } : undefined"
            prepend-icon="mdi-tag-outline"
          >
            <v-list-item-title>
              <strong>{{ e.owner }}/{{ e.repo }}</strong> {{ e.tag }}
              <v-chip v-if="e.prerelease" size="x-small" color="warning" class="ms-1">
                {{ t('detail.prerelease') }}
              </v-chip>
            </v-list-item-title>
            <v-list-item-subtitle>
              {{ t('dashboard.published', { when: relativeTime(e.publishedAt, locale) }) }}
              · {{ t('detail.packages', e.packages) }}
            </v-list-item-subtitle>
          </v-list-item>
        </v-list>
      </v-card>
    </v-col>
    <v-col cols="12" md="5">
      <v-card variant="outlined" height="100%">
        <v-card-item :title="t('dashboard.attention')" />
        <v-card-text v-if="!loading && failing.length === 0" class="text-medium-emphasis" data-test="no-failing">
          {{ sources.length ? t('dashboard.noFailing') : t('dashboard.noSources') }}
        </v-card-text>
        <v-list v-else lines="two" density="comfortable" data-test="failing">
          <v-list-item
            v-for="s in failing"
            :key="s.id"
            :to="{ name: 'source', params: { id: s.id } }"
            prepend-icon="mdi-alert-circle"
            base-color="error"
            :title="`${s.owner}/${s.repo}`"
            :subtitle="s.lastError ?? ''"
          />
        </v-list>
        <v-card-actions v-if="!loading && sources.length === 0">
          <v-btn color="accent" variant="flat" prepend-icon="mdi-plus" :to="{ name: 'sources' }">
            {{ t('sources.add') }}
          </v-btn>
        </v-card-actions>
      </v-card>
    </v-col>
  </v-row>
</template>
