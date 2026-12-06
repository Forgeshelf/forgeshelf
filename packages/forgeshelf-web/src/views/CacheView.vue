<script setup lang="ts">
import type { CacheStats } from '@forgeshelf/client';
import { computed, onMounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';

import { client } from '@/services/client';
import { errorMessage } from '@/services/errors';
import { formatBytes, relativeTime } from '@/services/format';

const { t, locale } = useI18n();

const stats = ref<CacheStats | null>(null);
const loading = ref(true);
const loadError = ref<string | null>(null);

async function load() {
  loadError.value = null;
  try {
    stats.value = await client.getCacheStats();
  } catch (e) {
    loadError.value = errorMessage(e, t);
  } finally {
    loading.value = false;
  }
}
onMounted(load);

/** Share of the size limit in use, 0 to 100. */
const usage = computed(() => {
  const s = stats.value;
  return s?.maxBytes ? Math.min(100, (100 * s.bytes) / s.maxBytes) : null;
});

const hitRate = computed(() => {
  const rate = stats.value?.sinceStart.hitRate;
  return rate == null ? '—' : new Intl.NumberFormat(locale.value, { style: 'percent', maximumFractionDigits: 1 }).format(rate);
});

const requests = computed(() => {
  const c = stats.value?.sinceStart;
  return c ? c.hits + c.downloads + c.joined : 0;
});
</script>

<template>
  <div class="d-flex align-center flex-wrap ga-2 mb-2">
    <h1 class="text-h4">{{ t('cache.title') }}</h1>
    <v-spacer />
    <v-btn variant="text" prepend-icon="mdi-refresh" :loading="loading" data-test="refresh" @click="load">
      {{ t('cache.refresh') }}
    </v-btn>
  </div>
  <p class="text-medium-emphasis mb-6">{{ t('cache.intro') }}</p>

  <v-alert v-if="loadError" type="error" variant="tonal" class="mb-4">{{ loadError }}</v-alert>
  <v-progress-linear v-if="loading && !stats" indeterminate color="accent" class="mb-4" />

  <template v-if="stats">
    <v-row class="mb-2">
      <v-col cols="12" md="4">
        <v-card variant="outlined" height="100%" data-test="usage">
          <v-card-text>
            <div class="text-overline">{{ t('cache.size') }}</div>
            <div class="text-h5">{{ formatBytes(stats.bytes, locale) }}</div>
            <div class="text-body-2 text-medium-emphasis mb-2">
              {{ t('cache.files', stats.files) }} ·
              {{ stats.maxBytes ? t('cache.limit', { size: formatBytes(stats.maxBytes, locale) }) : t('cache.noLimit') }}
            </div>
            <v-progress-linear
              v-if="usage !== null"
              :model-value="usage"
              :color="usage > 90 ? 'warning' : 'accent'"
              height="6"
              rounded
              :aria-label="t('cache.size')"
            />
            <div class="text-caption text-medium-emphasis mt-2">
              {{ stats.maxIdleDays ? t('cache.idle', { n: stats.maxIdleDays }) : t('cache.noIdle') }}
            </div>
          </v-card-text>
        </v-card>
      </v-col>
      <v-col cols="12" md="4">
        <v-card variant="outlined" height="100%" data-test="hit-rate">
          <v-card-text>
            <div class="text-overline">{{ t('cache.hitRate') }}</div>
            <div class="text-h5">{{ hitRate }}</div>
            <div class="text-body-2 text-medium-emphasis">{{ t('cache.requests', requests) }}</div>
            <div class="text-caption text-medium-emphasis mt-2">{{ t('cache.sinceStart') }}</div>
          </v-card-text>
        </v-card>
      </v-col>
      <v-col cols="12" md="4">
        <v-card variant="outlined" height="100%" data-test="downloads">
          <v-card-text>
            <div class="text-overline">{{ t('cache.fromForge') }}</div>
            <div class="text-h5">{{ stats.sinceStart.downloads }}</div>
            <div class="text-body-2 text-medium-emphasis">
              {{ t('cache.joined', stats.sinceStart.joined) }} · {{ t('cache.inFlight', { n: stats.downloadsInFlight }) }}
            </div>
            <div class="text-caption text-medium-emphasis mt-2">{{ t('cache.sinceStart') }}</div>
          </v-card-text>
        </v-card>
      </v-col>
    </v-row>

    <v-card v-if="stats.packages.length === 0" variant="outlined" class="pa-6 text-center text-medium-emphasis" data-test="no-packages">
      {{ t('cache.empty') }}
    </v-card>
    <v-card v-else variant="outlined">
      <v-table data-test="packages">
        <thead>
          <tr>
            <th>{{ t('cache.package') }}</th>
            <th class="text-end">{{ t('cache.hits') }}</th>
            <th class="text-end">{{ t('cache.fileSize') }}</th>
            <th>{{ t('cache.lastAccess') }}</th>
            <th>{{ t('cache.cachedAt') }}</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="p in stats.packages" :key="p.sha256" :data-test="`package-${p.sha256.slice(0, 12)}`">
            <td>
              <div class="font-weight-medium">{{ p.name ?? t('cache.unknown') }}</div>
              <div class="text-caption text-medium-emphasis">
                <router-link v-if="p.source" :to="{ name: 'source', params: { id: p.source.id } }">
                  {{ p.source.owner }}/{{ p.source.repo }}
                </router-link>
                <code v-else>{{ p.sha256.slice(0, 12) }}</code>
              </div>
            </td>
            <td class="text-end">{{ p.hits }}</td>
            <td class="text-end text-no-wrap">{{ formatBytes(p.size, locale) }}</td>
            <td class="text-body-2 text-no-wrap">{{ relativeTime(p.lastAccessAt, locale) }}</td>
            <td class="text-body-2 text-no-wrap">{{ relativeTime(p.cachedAt, locale) }}</td>
          </tr>
        </tbody>
      </v-table>
    </v-card>
  </template>
</template>
