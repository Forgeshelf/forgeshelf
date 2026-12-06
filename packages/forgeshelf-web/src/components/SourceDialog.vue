<script setup lang="ts">
import type { PackageFormat, ReleasePreview, RepoSearchResult, Source, SourceInput } from '@forgeshelf/client';
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';

import { client } from '@/services/client';
import { intervalLabel, parseRepository } from '@/services/format';

const props = defineProps<{
  /** Source being edited; null to create one. */
  source: Source | null;
  /** Error returned by the server for the last submission. */
  error: string | null;
  saving: boolean;
}>();
const open = defineModel<boolean>({ required: true });
const emit = defineEmits<{ submit: [input: SourceInput] }>();
const { t } = useI18n();

/** Pause after the last keystroke before asking the forge. */
const DEBOUNCE_MS = 350;

const FORMATS: { value: PackageFormat; label: string }[] = [
  { value: 'deb', label: '.deb (apt)' },
  { value: 'rpm', label: '.rpm (dnf)' },
  { value: 'apk', label: '.apk (F-Droid)' },
];
const INTERVALS = [900, 3600, 6 * 3600, 24 * 3600];

const repository = ref('');
const formats = ref<PackageFormat[]>([]);
const architectures = ref<string[]>([]);
const includePattern = ref('');
const excludePattern = ref('');
const keepReleases = ref<number | null>(10);
const includePrereleases = ref(false);
const pollIntervalSecs = ref(3600);
const enabled = ref(true);

function reset() {
  const s = props.source;
  repository.value = s ? `${s.owner}/${s.repo}` : '';
  formats.value = s ? [...s.formats] : ['deb'];
  architectures.value = s ? [...s.architectures] : [];
  includePattern.value = s?.includePattern ?? '';
  excludePattern.value = s?.excludePattern ?? '';
  keepReleases.value = s ? s.keepReleases : 10;
  includePrereleases.value = s?.includePrereleases ?? false;
  pollIntervalSecs.value = s?.pollIntervalSecs ?? 3600;
  enabled.value = s?.enabled ?? true;
}
watch(open, (isOpen) => isOpen && reset(), { immediate: true });

const parsed = computed(() => parseRepository(repository.value));
const intervals = computed(() =>
  [...new Set([...INTERVALS, pollIntervalSecs.value])]
    .sort((a, b) => a - b)
    .map((value) => ({ value, title: intervalLabel(value, t) }))
);

/** Empty means "up to 1000"; anything else must be a whole number in range
 *  (0 used to silently mean "no limit"). */
const keepRule = (v: number | string | null) =>
  v === null || v === '' || (Number.isInteger(Number(v)) && Number(v) >= 1 && Number(v) <= 1000)
    ? true
    : t('sources.keepReleasesRange');
const valid = computed(
  () => parsed.value !== null && formats.value.length > 0 && keepRule(keepReleases.value) === true
);

// --- repository search and release preview ---------------------------

const suggestions = ref<RepoSearchResult[]>([]);
const picked = ref<string | null>(null);
const preview = ref<ReleasePreview | null>(null);
const previewState = ref<'idle' | 'loading' | 'none' | 'error'>('idle');
let searchTimer: ReturnType<typeof setTimeout> | undefined;
let previewTimer: ReturnType<typeof setTimeout> | undefined;
let previewFor = '';

watch(repository, (text) => {
  clearTimeout(searchTimer);
  suggestions.value = [];
  // Only while creating, and not once a suggestion was picked.
  if (props.source || text === picked.value || text.trim().length < 2) return;
  searchTimer = setTimeout(async () => {
    try {
      const found = await client.searchRepositories(text.trim());
      if (repository.value === text) suggestions.value = found.slice(0, 5);
    } catch {
      // No suggestions: typing owner/repo still works.
    }
  }, DEBOUNCE_MS);
});

function pick(found: RepoSearchResult) {
  picked.value = `${found.owner}/${found.repo}`;
  repository.value = picked.value;
  suggestions.value = [];
}

watch(
  parsed,
  (target) => {
    clearTimeout(previewTimer);
    const key = target ? `${target.owner}/${target.repo}` : '';
    if (key === previewFor) return;
    previewFor = key;
    preview.value = null;
    previewState.value = 'idle';
    if (!target) return;
    previewTimer = setTimeout(async () => {
      previewState.value = 'loading';
      try {
        const found = await client.previewRelease(target.owner, target.repo);
        if (previewFor !== key) return;
        preview.value = found;
        previewState.value = 'idle';
      } catch (e) {
        if (previewFor !== key) return;
        const status = (e as { status?: number }).status;
        previewState.value = status === 404 ? 'none' : 'error';
      }
    }, DEBOUNCE_MS);
  },
  { immediate: true }
);
onBeforeUnmount(() => {
  clearTimeout(searchTimer);
  clearTimeout(previewTimer);
});

/** Package assets of the previewed release, by format. */
const detected = computed(() => {
  const counts = new Map<PackageFormat, { served: number; ignored: number }>();
  for (const asset of preview.value?.assets ?? []) {
    if (!asset.format) continue;
    const c = counts.get(asset.format) ?? { served: 0, ignored: 0 };
    if (asset.verifiable) c.served++;
    else c.ignored++;
    counts.set(asset.format, c);
  }
  return FORMATS.filter((f) => counts.has(f.value)).map((f) => ({ ...f, ...counts.get(f.value)! }));
});
function detectedLabel(d: { label: string; served: number; ignored: number }): string {
  const parts = [d.label, t('sources.previewServed', { n: d.served })];
  if (d.ignored) parts.push(t('sources.previewIgnored', { n: d.ignored }));
  return parts.join(' · ');
}
const servedFormats = computed(() => detected.value.filter((d) => d.served > 0).map((d) => d.value));
const formatsMatch = computed(
  () => servedFormats.value.length > 0 && [...formats.value].sort().join() === [...servedFormats.value].sort().join()
);

function submit() {
  if (!parsed.value) return;
  emit('submit', {
    ...parsed.value,
    enabled: enabled.value,
    formats: formats.value,
    architectures: architectures.value,
    includePattern: includePattern.value.trim() || null,
    excludePattern: excludePattern.value.trim() || null,
    keepReleases:
      keepReleases.value === null || (keepReleases.value as unknown) === '' ? null : Number(keepReleases.value),
    includePrereleases: includePrereleases.value,
    pollIntervalSecs: pollIntervalSecs.value,
  });
}
</script>

<template>
  <v-dialog v-model="open" max-width="620" scrollable>
    <v-card :title="source ? t('sources.edit') : t('sources.add')">
      <!-- Room for the floating label of the first field. -->
      <v-card-text class="pt-4">
        <v-form id="source-form" @submit.prevent="submit">
          <v-text-field
            v-model="repository"
            :label="t('sources.repository')"
            :hint="t('sources.repositoryHint')"
            persistent-hint
            placeholder="sharkdp/bat"
            prepend-inner-icon="mdi-github"
            variant="outlined"
            density="comfortable"
            :error-messages="repository && !parsed ? [t('sources.repositoryInvalid')] : []"
            autofocus
            class="mb-2"
            data-test="repository"
          />
          <v-list
            v-if="suggestions.length"
            density="compact"
            border
            rounded
            class="mb-4 py-0"
            :aria-label="t('sources.suggestions')"
            data-test="suggestions"
          >
            <v-list-item
              v-for="found in suggestions"
              :key="`${found.owner}/${found.repo}`"
              :title="`${found.owner}/${found.repo}`"
              :subtitle="found.description ?? undefined"
              :data-test="`suggestion-${found.owner}-${found.repo}`"
              @click="pick(found)"
            >
              <template #append>
                <v-icon v-if="found.private" icon="mdi-lock" size="small" class="me-2" :aria-label="t('sources.private')" />
                <span class="text-caption text-medium-emphasis text-no-wrap">★ {{ found.stars }}</span>
              </template>
            </v-list-item>
          </v-list>

          <div class="mb-4 text-body-2" aria-live="polite" data-test="preview">
            <span v-if="previewState === 'loading'" class="text-medium-emphasis">{{ t('sources.previewLoading') }}</span>
            <span v-else-if="previewState === 'none'" class="text-medium-emphasis">{{ t('sources.previewNone') }}</span>
            <span v-else-if="previewState === 'error'" class="text-medium-emphasis">{{ t('sources.previewError') }}</span>
            <template v-else-if="preview">
              <div class="mb-1">{{ t('sources.previewRelease', { tag: preview.tag }) }}</div>
              <div v-if="detected.length === 0" class="text-medium-emphasis">{{ t('sources.previewNoPackage') }}</div>
              <div class="d-flex flex-wrap align-center ga-2">
                <v-chip
                  v-for="d in detected"
                  :key="d.value"
                  size="small"
                  variant="tonal"
                  :color="d.served ? 'success' : 'warning'"
                  :data-test="`detected-${d.value}`"
                >
                  {{ detectedLabel(d) }}
                </v-chip>
                <v-btn
                  v-if="servedFormats.length && !formatsMatch"
                  size="small"
                  variant="text"
                  color="accent-text"
                  data-test="use-detected"
                  @click="formats = [...servedFormats]"
                >
                  {{ t('sources.useDetected') }}
                </v-btn>
              </div>
            </template>
          </div>

          <div id="source-formats-label" class="text-subtitle-2 mb-1">{{ t('sources.formats') }}</div>
          <v-chip-group
            v-model="formats"
            multiple
            column
            selected-class="text-accent-text"
            class="mb-2"
            role="group"
            aria-labelledby="source-formats-label"
          >
            <v-chip
              v-for="f in FORMATS"
              :key="f.value"
              :value="f.value"
              filter
              variant="outlined"
              :data-test="`format-${f.value}`"
            >
              {{ f.label }}
            </v-chip>
          </v-chip-group>

          <v-combobox
            v-model="architectures"
            :label="t('sources.architectures')"
            :hint="t('sources.architecturesHint')"
            persistent-hint
            :items="['amd64', 'arm64', 'armhf', 'i386', 'x86_64', 'aarch64']"
            multiple
            chips
            closable-chips
            variant="outlined"
            density="comfortable"
            class="mb-4"
          />

          <v-row dense>
            <v-col cols="12" sm="6">
              <v-text-field
                v-model="includePattern"
                :label="t('sources.includePattern')"
                placeholder="linux"
                variant="outlined"
                density="comfortable"
              />
            </v-col>
            <v-col cols="12" sm="6">
              <v-text-field
                v-model="excludePattern"
                :label="t('sources.excludePattern')"
                placeholder="musl|debug"
                variant="outlined"
                density="comfortable"
              />
            </v-col>
            <v-col cols="12" sm="6">
              <v-text-field
                v-model.number="keepReleases"
                :rules="[keepRule]"
                data-test="keep-releases"
                :label="t('sources.keepReleases')"
                :hint="t('sources.keepReleasesHint')"
                persistent-hint
                type="number"
                min="1"
                max="1000"
                variant="outlined"
                density="comfortable"
              />
            </v-col>
            <v-col cols="12" sm="6">
              <v-select
                v-model="pollIntervalSecs"
                :label="t('sources.pollInterval')"
                :items="intervals"
                variant="outlined"
                density="comfortable"
              />
            </v-col>
          </v-row>

          <v-switch
            v-model="includePrereleases"
            :label="t('sources.includePrereleases')"
            color="accent"
            inset
            hide-details
          />
          <v-switch v-model="enabled" :label="t('sources.enabled')" color="accent" inset hide-details />

          <v-alert v-if="error" type="error" variant="tonal" density="compact" class="mt-4" data-test="source-error">
            {{ error }}
          </v-alert>
        </v-form>
      </v-card-text>
      <v-card-actions>
        <v-spacer />
        <v-btn variant="text" @click="open = false">{{ t('common.cancel') }}</v-btn>
        <v-btn
          type="submit"
          form="source-form"
          color="accent"
          variant="flat"
          :disabled="!valid"
          :loading="saving"
          data-test="save-source"
        >
          {{ source ? t('common.save') : t('sources.add') }}
        </v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>
</template>
