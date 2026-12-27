<script setup lang="ts">
import type { ForgeInfo, IndexStatus, Release, Shelf, Source, SourceInput } from '@forgeshelf/client';
import { computed, onMounted, onUnmounted, reactive, ref } from 'vue';
import { useI18n } from 'vue-i18n';

import RecipeCard from '@/components/RecipeCard.vue';
import SourceDialog from '@/components/SourceDialog.vue';
import HintText from '@/components/HintText.vue';
import { client } from '@/services/client';
import { copyText } from '@/services/clipboard';
import { errorMessage } from '@/services/errors';
import { FORMAT_COLORS } from '@/services/formats';
import { forgeIcon, formatBytes, intervalLabel, relativeTime, safeHref } from '@/services/format';
import { useAuth } from '@/store';

const props = defineProps<{ id: string }>();
const { t, locale } = useI18n();
const auth = useAuth();

const source = ref<Source | null>(null);
const forges = ref<ForgeInfo[]>([]);
/** The forge of the source, for its link. */
const forge = computed(() => forges.value.find((f) => f.id === source.value?.forgeId) ?? null);
const forgeName = computed(() => forge.value?.name ?? 'GitHub');
onMounted(async () => {
  forges.value = await client.listForges().catch(() => []);
});
const releases = ref<Release[]>([]);
const loading = ref(true);
const loadError = ref<string | null>(null);

const dialog = ref(false);
const saving = ref(false);
const saveError = ref<string | null>(null);
const snackbar = ref({ show: false, text: '', color: 'success' });


/** APKs whose icon failed to load: no broken image. */
const missingIcons = reactive(new Set<string>());

const packageCount = computed(() => releases.value.reduce((n, r) => n + r.assets.length, 0));

/** Packages per indexing status. */
const indexCounts = computed(() => {
  const counts = { indexed: 0, pending: 0, failed: 0, unsupported: 0 };
  for (const r of releases.value) for (const a of r.assets) counts[a.index.status] += 1;
  return counts;
});

const INDEX_COLORS: Record<IndexStatus['status'], string | undefined> = {
  indexed: 'success',
  pending: undefined,
  failed: 'error',
  unsupported: undefined,
};

/** What the chip of a package says on hover. */
function indexTitle(index: IndexStatus): string {
  switch (index.status) {
    case 'indexed':
      return `${index.package} ${index.version} (${index.arch})`;
    case 'failed':
      return index.retryAt
        ? t('detail.indexRetry', { error: index.error, when: relativeTime(index.retryAt, locale.value) })
        : t('detail.indexFinal', { error: index.error });
    case 'pending':
      return t('detail.indexPendingHint', { name: forgeName.value });
    case 'unsupported':
      return t('detail.indexUnsupportedHint');
  }
}

/** While headers are pending, refresh the list every few seconds. */
const REFRESH_MS = 5000;
let refresh: ReturnType<typeof setTimeout> | undefined;
// Set once the page is left: a request still in flight must neither update the
// page nor start a new refresh loop.
let unmounted = false;
function scheduleRefresh() {
  clearTimeout(refresh);
  if (unmounted || indexCounts.value.pending === 0) return;
  refresh = setTimeout(async () => {
    try {
      const fresh = await client.listReleases(props.id);
      if (unmounted) return;
      releases.value = fresh;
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

function notify(text: string, color = 'success') {
  snackbar.value = { show: true, text, color };
}

async function load() {
  loading.value = true;
  loadError.value = null;
  try {
    [source.value, releases.value] = await Promise.all([
      client.getSource(props.id),
      client.listReleases(props.id),
    ]);
  } catch (e) {
    loadError.value = errorMessage(e, t);
  } finally {
    loading.value = false;
  }
  scheduleRefresh();
  // Its own repositories, when the server manages them.
  client.listShelves().then(
    (list) => (ownShelves.value = list.filter((x) => x.sourceId === props.id)),
    () => undefined
  );
}
onMounted(load);

const ownShelves = ref<Shelf[]>([]);
/** Where clients point for this source's own repository. */
const apiOrigin = (import.meta.env.VITE_API_BASE_URL || window.location.origin).replace(/\/$/, '');
function ownAddress(shelf: Shelf): string {
  const root = `${apiOrigin}/gh/${source.value?.owner}/${source.value?.repo}/${shelf.format}`;
  if (shelf.format === 'rpm') return `${root}/stable`;
  if (shelf.format === 'fdroid') return `${root}/repo`;
  return root;
}

/** After "Check now", watch for the poll to land (its date changes), then
 *  show its result: new releases, or the error. */
const POLL_WATCH_MS = 2000;
const POLL_WATCH_MAX = 30;
async function watchPoll(before: string | null, tries = 0) {
  if (unmounted || tries >= POLL_WATCH_MAX) return;
  await new Promise((resolve) => setTimeout(resolve, POLL_WATCH_MS));
  if (unmounted) return;
  try {
    const fresh = await client.getSource(props.id);
    if (unmounted) return;
    if (fresh.lastPolledAt === before) return watchPoll(before, tries + 1);
    source.value = fresh;
    releases.value = await client.listReleases(props.id);
    scheduleRefresh();
  } catch {
    // The next visit shows it.
  }
}

async function poll() {
  if (!source.value) return;
  try {
    await client.pollSource(source.value.id);
    notify(t('sources.pollQueued', { name: `${source.value.owner}/${source.value.repo}` }));
    void watchPoll(source.value.lastPolledAt);
  } catch (e) {
    notify(errorMessage(e, t), 'error');
  }
}

async function save(input: SourceInput) {
  if (!source.value) return;
  saving.value = true;
  saveError.value = null;
  try {
    source.value = await client.updateSource(source.value.id, input);
    dialog.value = false;
    notify(t('sources.saved', { name: `${input.owner}/${input.repo}` }));
  } catch (e) {
    saveError.value = errorMessage(e, t);
  } finally {
    saving.value = false;
  }
}

async function copy(text: string) {
  if (await copyText(text)) notify(t('detail.copied'));
  else notify(t('common.copyFailed'), 'warning');
}

function rules(s: Source): { label: string; value: string }[] {
  return [
    { label: t('sources.architectures'), value: s.architectures.join(', ') || t('detail.all') },
    { label: t('sources.includePattern'), value: s.includePattern ?? '—' },
    { label: t('sources.excludePattern'), value: s.excludePattern ?? '—' },
    {
      label: t('sources.keepReleases'),
      value: s.keepReleases === null ? t('detail.upTo1000') : String(s.keepReleases),
    },
    {
      label: t('sources.includePrereleases'),
      value: s.includePrereleases ? t('detail.yes') : t('detail.no'),
    },
    { label: t('sources.pollInterval'), value: intervalLabel(s.pollIntervalSecs, t) },
  ];
}
</script>

<template>
  <v-btn variant="text" prepend-icon="mdi-arrow-left" :to="{ name: 'sources' }" class="mb-4 ms-n3">
    {{ t('detail.back') }}
  </v-btn>

  <v-alert v-if="loadError" type="error" variant="tonal" class="mb-4">{{ loadError }}</v-alert>
  <v-skeleton-loader v-if="loading && !source" type="heading, paragraph" />

  <template v-if="source">
    <div class="d-flex align-center flex-wrap ga-2 mb-6">
      <h1 class="text-h4 me-2" data-test="source-title">{{ source.owner }}/{{ source.repo }}</h1>
      <v-btn
        :icon="forgeIcon(forge?.kind)"
        variant="text"
        size="small"
        :href="safeHref(`${forge?.webUrl ?? 'https://github.com'}/${source.owner}/${source.repo}`)"
        target="_blank"
        rel="noopener noreferrer"
        :aria-label="t('detail.openOnForge', { name: forgeName })"
        data-test="forge-link"
      />
      <v-chip v-for="f in source.formats" :key="f" size="small" variant="tonal" :color="FORMAT_COLORS[f]">
        {{ f }}
      </v-chip>
      <v-chip v-if="!source.enabled" size="small">{{ t('sources.disabled') }}</v-chip>
      <v-chip v-if="source.private" size="small" prepend-icon="mdi-lock" data-test="source-private">
        {{ t('sources.privateBadge') }}
      </v-chip>
      <v-spacer />
      <template v-if="auth.canMaintainSource(source.id)">
      <v-btn variant="outlined" prepend-icon="mdi-sync" :disabled="!source.enabled" data-test="poll-source" @click="poll">
        {{ t('sources.pollNow') }}
      </v-btn>
      <v-btn color="accent" variant="flat" prepend-icon="mdi-pencil" data-test="edit-source" @click="dialog = true">
        {{ t('sources.edit') }}
      </v-btn>
      </template>
    </div>

    <v-alert
      v-if="source.lastError"
      type="error"
      variant="tonal"
      class="mb-4"
      :title="t('detail.lastError')"
      :text="source.lastError"
      data-test="last-error"
    />

    <v-row class="mb-2">
      <v-col cols="12" md="4">
        <v-card variant="outlined" height="100%">
          <v-card-item :title="t('detail.status')" />
          <v-card-text>
            <div class="text-body-2 mb-2">
              {{ t('detail.lastCheck') }}
              <strong v-if="source.lastPolledAt">
                <HintText
                  :text="relativeTime(source.lastPolledAt, locale)"
                  :hint="new Date(source.lastPolledAt).toLocaleString(locale)"
                />
              </strong>
              <strong v-else>{{ t('sources.never') }}</strong>
            </div>
            <div class="text-body-2">
              {{ t('detail.storedReleases', releases.length) }}, {{ t('detail.storedPackages', packageCount) }}
            </div>
            <div v-if="packageCount" class="d-flex flex-wrap ga-1 mt-2" data-test="index-summary">
              <v-chip size="x-small" variant="tonal" color="success">
                {{ t('detail.indexedCount', indexCounts.indexed) }}
              </v-chip>
              <v-chip v-if="indexCounts.pending" size="x-small" variant="tonal">
                {{ t('detail.pendingCount', indexCounts.pending) }}
              </v-chip>
              <v-chip v-if="indexCounts.failed" size="x-small" variant="tonal" color="error">
                {{ t('detail.failedCount', indexCounts.failed) }}
              </v-chip>
            </div>
          </v-card-text>
        </v-card>
      </v-col>
      <v-col cols="12" md="8">
        <v-card variant="outlined" height="100%">
          <v-card-item :title="t('detail.rules')" />
          <v-card-text>
            <v-row dense>
              <v-col v-for="r in rules(source)" :key="r.label" cols="12" sm="6" class="text-body-2">
                <span class="text-medium-emphasis">{{ r.label }}</span>
                <div class="font-weight-medium text-truncate">{{ r.value }}</div>
              </v-col>
            </v-row>
          </v-card-text>
        </v-card>
      </v-col>
    </v-row>

    <RecipeCard :source-id="source.id" :repository="`${source.owner}/${source.repo}`" :forge-kind="forge?.kind" @notify="notify" />

    <template v-if="ownShelves.length">
      <h2 class="text-h6 mt-6 mb-1">{{ t('shelves.ownRepositories') }}</h2>
      <p class="text-body-2 text-medium-emphasis mb-3">{{ t('shelves.ownRepositoriesHint') }}</p>
      <v-card variant="outlined" data-test="own-shelves">
        <v-table density="compact">
          <tbody>
            <tr v-for="shelf in ownShelves" :key="shelf.id" :data-test="`own-${shelf.format}`">
              <td class="text-uppercase font-weight-medium">{{ shelf.format }}</td>
              <td><code class="text-body-2">{{ ownAddress(shelf) }}</code></td>
              <td>
                <v-chip size="small" variant="tonal" :color="shelf.visibility === 'public' ? 'success' : 'warning'">
                  {{ t(`repositories.visibility.${shelf.visibility}`) }}
                </v-chip>
              </td>
              <td class="text-end">
                <v-btn icon="mdi-content-copy" size="small" variant="text" :aria-label="t('repositories.copyUrl')" @click="copy(ownAddress(shelf))" />
              </td>
            </tr>
          </tbody>
        </v-table>
      </v-card>
    </template>

    <h2 class="text-h6 mt-6 mb-3">{{ t('detail.releases') }}</h2>
    <v-card v-if="releases.length === 0" variant="outlined" class="pa-6 text-center text-medium-emphasis" data-test="no-releases">
      {{ source.lastPolledAt ? t('detail.noReleases') : t('detail.notPolledYet') }}
    </v-card>
    <v-expansion-panels v-else variant="accordion" multiple data-test="releases">
      <v-expansion-panel v-for="r in releases" :key="r.id">
        <v-expansion-panel-title>
          <div class="d-flex align-center flex-wrap ga-2 w-100">
            <strong>{{ r.tag }}</strong>
            <span v-if="r.name && r.name !== r.tag" class="text-medium-emphasis">{{ r.name }}</span>
            <v-chip v-if="r.prerelease" size="x-small" color="warning">{{ t('detail.prerelease') }}</v-chip>
            <v-spacer />
            <span class="text-body-2 text-medium-emphasis me-4">
              <HintText :text="relativeTime(r.publishedAt, locale)" :hint="new Date(r.publishedAt).toLocaleString(locale)" />
            </span>
            <v-chip size="small" variant="tonal" :color="r.assets.length ? 'accent-text' : undefined">
              {{ t('detail.packages', r.assets.length) }}
            </v-chip>
          </div>
        </v-expansion-panel-title>
        <v-expansion-panel-text>
          <div v-if="r.assets.length === 0" class="text-body-2 text-medium-emphasis">
            {{ t('detail.noPackages') }}
          </div>
          <v-table v-else density="compact">
            <thead>
              <tr>
                <th>{{ t('detail.file') }}</th>
                <th>{{ t('detail.format') }}</th>
                <th class="text-end">{{ t('detail.size') }}</th>
                <th>{{ t('detail.header') }}</th>
                <th>SHA-256</th>
                <th />
              </tr>
            </thead>
            <tbody>
              <tr v-for="a in r.assets" :key="a.id">
                <td class="text-body-2">
                  <div class="d-flex align-center ga-2">
                    <img
                      v-if="a.format === 'apk' && a.index.status === 'indexed' && !missingIcons.has(a.sha256)"
                      :src="client.iconUrl(a.sha256)"
                      :alt="t('detail.icon')"
                      width="24"
                      height="24"
                      loading="lazy"
                      data-test="apk-icon"
                      @error="missingIcons.add(a.sha256)"
                    />
                    {{ a.name }}
                  </div>
                </td>
                <td>
                  <v-chip
                    size="x-small"
                    variant="tonal"
                    :color="a.format === 'raw' ? undefined : FORMAT_COLORS[a.format]"
                    :title="a.format === 'raw' ? t('detail.raw') : undefined"
                    >{{ a.format }}</v-chip
                  >
                  <v-chip
                    v-if="a.built"
                    size="x-small"
                    variant="outlined"
                    class="ms-1"
                    prepend-icon="mdi-package-variant-closed"
                    :title="t('detail.built')"
                    data-test="built"
                    >{{ t('detail.builtShort') }}</v-chip
                  >
                </td>
                <td class="text-end text-body-2">{{ formatBytes(a.size, locale) }}</td>
                <td data-test="index-status">
                  <v-tooltip :text="indexTitle(a.index)" location="top">
                    <template #activator="{ props: tip }">
                      <v-chip
                        v-bind="tip"
                        size="x-small"
                        variant="tonal"
                        tabindex="0"
                        :color="INDEX_COLORS[a.index.status]"
                        :prepend-icon="a.index.status === 'pending' ? 'mdi-timer-sand' : undefined"
                      >
                        {{ t(`detail.index.${a.index.status}`) }}
                      </v-chip>
                    </template>
                  </v-tooltip>
                  <span v-if="a.index.status === 'indexed'" class="text-caption text-medium-emphasis ms-1">
                    {{ a.index.version }} · {{ a.index.arch }}
                  </span>
                  <div v-else-if="a.index.status === 'failed'" class="text-caption text-error">
                    {{ a.index.error }}
                  </div>
                </td>
                <td>
                  <code class="text-caption">{{ a.sha256.slice(0, 12) }}…</code>
                  <v-btn
                    icon="mdi-content-copy"
                    size="x-small"
                    variant="text"
                    :aria-label="t('detail.copySha')"
                    @click="copy(a.sha256)"
                  />
                </td>
                <td class="text-end">
                  <v-btn
                    v-if="!a.built && safeHref(a.downloadUrl)"
                    icon="mdi-download"
                    size="small"
                    variant="text"
                    :href="safeHref(a.downloadUrl)"
                    data-test="download"
                    target="_blank"
                    rel="noopener noreferrer"
                    :aria-label="t('detail.download', { name: forgeName })"
                  />
                </td>
              </tr>
            </tbody>
          </v-table>
        </v-expansion-panel-text>
      </v-expansion-panel>
    </v-expansion-panels>

    <SourceDialog
      v-model="dialog"
      :source="source"
      :error="saveError"
      :saving="saving"
      :lock-repository="!auth.canMaintainInstance"
      @submit="save"
    />
  </template>

  <v-snackbar v-model="snackbar.show" :color="snackbar.color" timeout="4000" data-test="snackbar">
    {{ snackbar.text }}
  </v-snackbar>
</template>
