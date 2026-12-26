<script setup lang="ts">
import type { BuildSkipReason, BuildState } from '@forgeshelf/client';
import { computed, onMounted, onUnmounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';

import HintText from '@/components/HintText.vue';
import { client } from '@/services/client';
import { errorMessage } from '@/services/errors';
import { FORMAT_COLORS } from '@/services/formats';
import { relativeTime } from '@/services/format';
import { useAuth } from '@/store';

const props = defineProps<{ sourceId: string }>();
const emit = defineEmits<{ notify: [text: string, color?: string] }>();
const { t, locale } = useI18n();
const auth = useAuth();

/** Null when the server builds nothing (503) or the list cannot be read: no table. */
const builds = ref<BuildState[] | null>(null);
const retrying = ref(false);

/** Same colours as the index status chips of the packages. */
const BUILD_COLORS: Record<BuildState['status'], string | undefined> = {
  built: 'success',
  pending: undefined,
  failed: 'error',
  skipped: undefined,
};

/** Why a package is not built, in the user's language. */
function skipText(reason: BuildSkipReason): string {
  switch (reason.code) {
    case 'versionAgain':
      return t('recipe.builds.skip.versionAgain', { version: reason.version, newer: reason.newer });
    case 'versionPublished':
      return t('recipe.builds.skip.versionPublished', { version: reason.version, by: reason.by });
    case 'versionKept':
      return t('recipe.builds.skip.versionKept', { version: reason.version, from: reason.from });
    case 'severalAssets':
      return t('recipe.builds.skip.severalAssets', { assets: reason.assets.join(', ') });
    case 'invalidRecipe':
      return t('recipe.builds.skip.invalidRecipe', { error: reason.error });
    default:
      return t(`recipe.builds.skip.${reason.code}`);
  }
}

const pending = computed(() => builds.value?.some((b) => b.status === 'pending') ?? false);
const failed = computed(() => builds.value?.some((b) => b.status === 'failed') ?? false);

/** While builds are pending, refresh the list every few seconds. */
const REFRESH_MS = 5000;
let refresh: ReturnType<typeof setTimeout> | undefined;
// Set once the page is left: a request still in flight must neither update the
// list nor start a new refresh loop.
let unmounted = false;
function scheduleRefresh() {
  clearTimeout(refresh);
  if (unmounted || !pending.value) return;
  refresh = setTimeout(async () => {
    try {
      const fresh = await client.listBuilds(props.sourceId);
      if (unmounted) return;
      builds.value = fresh;
    } catch {
      // Keep the current list; the next load or refresh tries again.
    }
    scheduleRefresh();
  }, REFRESH_MS);
}
onUnmounted(() => {
  unmounted = true;
  clearTimeout(refresh);
});

async function load() {
  try {
    const fresh = await client.listBuilds(props.sourceId);
    if (unmounted) return;
    builds.value = fresh;
  } catch {
    // 503: this server builds nothing; any other error hides the table too.
    builds.value = null;
  }
  scheduleRefresh();
}
onMounted(load);

async function retry() {
  retrying.value = true;
  try {
    const { retried } = await client.retryBuilds(props.sourceId);
    emit('notify', t('recipe.builds.retried', retried));
    await load();
  } catch (e) {
    emit('notify', errorMessage(e, t), 'error');
  } finally {
    retrying.value = false;
  }
}
</script>

<template>
  <template v-if="builds">
    <div class="d-flex align-center mt-6 mb-3">
      <h2 class="text-h6">{{ t('recipe.builds.title') }}</h2>
      <v-spacer />
      <v-btn
        v-if="auth.canMaintainSource(sourceId)"
        variant="outlined"
        prepend-icon="mdi-hammer-wrench"
        :disabled="!failed"
        :loading="retrying"
        data-test="retry-builds"
        @click="retry"
      >
        {{ t('recipe.builds.retry') }}
      </v-btn>
    </div>
    <v-card v-if="builds.length === 0" variant="outlined" class="pa-6 text-center text-medium-emphasis" data-test="no-builds">
      {{ t('recipe.builds.none') }}
    </v-card>
    <v-card v-else variant="outlined" data-test="builds">
      <v-table density="compact">
        <thead>
          <tr>
            <th>{{ t('recipe.builds.tag') }}</th>
            <th>{{ t('recipe.architecture') }}</th>
            <th>{{ t('detail.format') }}</th>
            <th>{{ t('recipe.builds.input') }}</th>
            <th>{{ t('recipe.builds.status') }}</th>
          </tr>
        </thead>
        <tbody>
          <tr
            v-for="(b, i) in builds"
            :key="`${b.releaseId}-${b.architecture}-${b.format}-${i}`"
            :data-test="`build-${b.status}`"
          >
            <td class="font-weight-medium">{{ b.tag }}</td>
            <td class="text-body-2">{{ b.architecture || t('recipe.builds.wholeRelease') }}</td>
            <td>
              <v-chip v-if="b.format" size="x-small" variant="tonal" :color="FORMAT_COLORS[b.format]">{{ b.format }}</v-chip>
              <span v-else class="text-medium-emphasis">—</span>
            </td>
            <td class="text-body-2">{{ b.input ?? '—' }}</td>
            <td class="py-1">
              <v-chip
                size="x-small"
                variant="tonal"
                :color="BUILD_COLORS[b.status]"
                :prepend-icon="b.status === 'pending' ? 'mdi-timer-sand' : undefined"
              >
                {{ t(`recipe.builds.state.${b.status}`) }}
              </v-chip>
              <span v-if="b.status === 'built'" class="text-caption text-medium-emphasis ms-1">{{ b.name }}</span>
              <div v-else-if="b.status === 'failed'" class="text-caption text-error">
                {{ b.error }} ·
                <HintText
                  :text="t('recipe.builds.retryAt', { when: relativeTime(b.retryAt, locale) })"
                  :hint="new Date(b.retryAt).toLocaleString(locale)"
                />
              </div>
              <div v-else-if="b.status === 'skipped'" class="text-caption text-medium-emphasis">{{ skipText(b.reason) }}</div>
            </td>
          </tr>
        </tbody>
      </v-table>
    </v-card>
  </template>
</template>
