<script setup lang="ts">
import type {
  ForgeInfo,
  PackageFormat,
  Recipe,
  ReleasePreview,
  RepoSearchResult,
  Source,
  SourceInput,
} from '@forgeshelf/client';
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';

import { CATALOG, type CatalogEntry } from '@/services/catalog';
import { client } from '@/services/client';
import { forgeHost, forgeIcon, intervalLabel, parseRepository } from '@/services/format';

const props = defineProps<{
  /** Source being edited; null to create one. */
  source: Source | null;
  /** Error returned by the server for the last submission. */
  error: string | null;
  saving: boolean;
  /** Offer the recipe catalog when creating: the caller may write recipes. */
  catalog?: boolean;
  /** The entries offered; the bundled catalog by default. */
  entries?: CatalogEntry[];
  /** Editing: the caller may not change the repository of the source, nor whether it is private. */
  lockRepository?: boolean;
}>();
const open = defineModel<boolean>({ required: true });
/** The source to create or save, and the catalog recipe to set on it once created. */
const emit = defineEmits<{ submit: [input: SourceInput, recipe: Recipe | null] }>();
const { t } = useI18n();

/** Pause after the last keystroke before asking the forge. */
const DEBOUNCE_MS = 350;

const FORMATS: { value: PackageFormat; label: string }[] = [
  { value: 'deb', label: '.deb (apt)' },
  { value: 'rpm', label: '.rpm (dnf)' },
  { value: 'apk', label: '.apk (F-Droid)' },
  { value: 'alpine', label: '.apk (Alpine)' },
  { value: 'arch', label: '.pkg.tar.zst (pacman)' },
  { value: 'appimage', label: '.AppImage' },
];
const INTERVALS = [900, 3600, 6 * 3600, 24 * 3600];

const forges = ref<ForgeInfo[]>([]);
/** Name of the forge the source lives on; empty: the default one. */
const forgeName = ref('');
onMounted(async () => {
  try {
    forges.value = await client.listForges();
  } catch {
    // GitHub only.
  }
  // The form keeps what was typed meanwhile: only the forge is set (a
  // catalog entry picked meanwhile has set GitHub).
  if (chosenId.value) {
    const github = forges.value.find((f) => f.kind === 'github');
    if (github) forgeName.value = github.name;
  } else if (!forgeName.value) {
    const s = props.source;
    forgeName.value = (s ? forges.value.find((f) => f.id === s.forgeId)?.name : forges.value[0]?.name) ?? '';
  }
});
const currentForge = computed(
  () => forges.value.find((f) => f.name === forgeName.value) ?? forges.value[0] ?? null
);
/** Host of the chosen forge, shown in the repository field. */
const forgeHostName = computed(() => (currentForge.value && forgeHost(currentForge.value.webUrl)) || 'github.com');
/** The forge to name in requests: none for the default one. */
const forgeParam = computed(() =>
  currentForge.value && currentForge.value !== forges.value[0] ? currentForge.value.name : undefined
);

const repository = ref('');
const formats = ref<PackageFormat[]>([]);
const architectures = ref<string[]>([]);
const includePattern = ref('');
const excludePattern = ref('');
const keepReleases = ref<number | null>(10);
const includePrereleases = ref(false);
const pollIntervalSecs = ref(3600);
const enabled = ref(true);
const isPrivate = ref(true);
/** Set by hand: what the forge says no longer changes it. */
const privateTouched = ref(false);

// --- recipe catalog ---------------------------------------------------

const catalogEntries = computed(() => props.entries ?? CATALOG);
/** The catalog lists GitHub projects: offered when GitHub is a forge of
 *  the instance (or before the forges are known, GitHub being the
 *  default). */
const showCatalog = computed(
  () =>
    !props.source &&
    !!props.catalog &&
    catalogEntries.value.length > 0 &&
    (forges.value.length === 0 || forges.value.some((f) => f.kind === 'github'))
);
const catalogItems = computed(() =>
  catalogEntries.value.map((e) => ({ value: e.id, title: e.id, props: { subtitle: e.summary } }))
);
/** `owner/repo` of the catalog entry picked; null: none. */
const chosenId = ref<string | null>(null);
const chosen = computed(() =>
  showCatalog.value ? (catalogEntries.value.find((e) => e.id === chosenId.value) ?? null) : null
);

/** Fill the form from the entry picked: its repository on GitHub and the
 *  settings of its source. */
function choose(id: string | null) {
  chosenId.value = id;
  const entry = chosen.value;
  if (!entry) return;
  const github = forges.value.find((f) => f.kind === 'github');
  if (github) forgeName.value = github.name;
  picked.value = entry.id;
  repository.value = entry.id;
  formats.value = [...entry.source.formats];
  architectures.value = [...entry.source.architectures];
  keepReleases.value = entry.source.keepReleases;
  // What was typed before could filter out the assets the recipe needs.
  includePattern.value = '';
  excludePattern.value = '';
  includePrereleases.value = false;
}

/** The `updatedAt` of the source the form was filled from: the server
 *  refuses the save once the source changed since. */
const editedVersion = ref<string | null>(null);

function reset() {
  const s = props.source;
  editedVersion.value = s?.updatedAt ?? null;
  forgeName.value = (s ? forges.value.find((f) => f.id === s.forgeId)?.name : forges.value[0]?.name) ?? '';
  repository.value = s ? `${s.owner}/${s.repo}` : '';
  formats.value = s ? [...s.formats] : ['deb'];
  architectures.value = s ? [...s.architectures] : [];
  includePattern.value = s?.includePattern ?? '';
  excludePattern.value = s?.excludePattern ?? '';
  keepReleases.value = s ? s.keepReleases : 10;
  includePrereleases.value = s?.includePrereleases ?? false;
  pollIntervalSecs.value = s?.pollIntervalSecs ?? 3600;
  enabled.value = s?.enabled ?? true;
  isPrivate.value = s?.private ?? true;
  privateTouched.value = false;
  chosenId.value = null;
}
watch(open, (isOpen) => isOpen && reset(), { immediate: true });

const repositoryLocked = computed(() => !!props.source && !!props.lockRepository);

const parsedInput = computed(() => parseRepository(repository.value));
/** A pasted URL picks its forge; a host no forge serves is refused. */
// Also once the forges are loaded, if the URL was pasted before.
watch([parsedInput, forges], ([p]) => {
  if (props.source || !p?.host) return;
  const forge = forges.value.find((f) => forgeHost(f.webUrl) === p.host);
  if (forge) forgeName.value = forge.name;
});
const unknownHost = computed(() => {
  const host = parsedInput.value?.host;
  if (!host || forges.value.length === 0) return false;
  return !forges.value.some((f) => forgeHost(f.webUrl) === host);
});
const parsed = computed(() =>
  parsedInput.value && !unknownHost.value ? { owner: parsedInput.value.owner, repo: parsedInput.value.repo } : null
);
// The recipe is for this GitHub repository only: another one drops it.
watch([parsed, currentForge], ([p, forge]) => {
  if (!chosenId.value) return;
  if (!p || `${p.owner}/${p.repo}` !== chosenId.value || (forge && forge.kind !== 'github')) chosenId.value = null;
});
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
      const found = await client.searchRepositories(text.trim(), forgeParam.value);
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
  [parsed, forgeParam],
  ([target]) => {
    clearTimeout(previewTimer);
    const key = target ? `${forgeParam.value ?? ''}:${target.owner}/${target.repo}` : '';
    if (key === previewFor) return;
    previewFor = key;
    preview.value = null;
    previewState.value = 'idle';
    const s = props.source;
    // Moved, a public source follows the forge's answer, as the server does.
    // Forges match names whatever their case: a new case is no move.
    const moved =
      !!s &&
      !!target &&
      (target.owner.toLowerCase() !== s.owner.toLowerCase() || target.repo.toLowerCase() !== s.repo.toLowerCase());
    if (s && !privateTouched.value) isPrivate.value = s.private || moved;
    // A new source stays private until the forge reports its repository public.
    if (!s) {
      // A repository made public by hand does not make the next one public.
      if (privateTouched.value && !isPrivate.value) privateTouched.value = false;
      if (!privateTouched.value) isPrivate.value = true;
    }
    if (!target) return;
    previewTimer = setTimeout(async () => {
      previewState.value = 'loading';
      try {
        const found = await client.previewRelease(target.owner, target.repo, forgeParam.value);
        if (previewFor !== key) return;
        preview.value = found;
        previewState.value = 'idle';
        if (!privateTouched.value && found.private != null) {
          if (!s) isPrivate.value = found.private;
          else if (moved) isPrivate.value = s.private || found.private;
        }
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
    ...(props.source || !forgeParam.value ? {} : { forge: forgeParam.value }),
    ...parsed.value,
    enabled: enabled.value,
    // Left out on edit, the server keeps it, or asks the forge again for another repository.
    ...(props.source && !privateTouched.value ? {} : { private: isPrivate.value }),
    formats: formats.value,
    architectures: architectures.value,
    includePattern: includePattern.value.trim() || null,
    excludePattern: excludePattern.value.trim() || null,
    keepReleases:
      keepReleases.value === null || (keepReleases.value as unknown) === '' ? null : Number(keepReleases.value),
    includePrereleases: includePrereleases.value,
    pollIntervalSecs: pollIntervalSecs.value,
    ...(props.source && editedVersion.value ? { updatedAt: editedVersion.value } : {}),
  }, chosen.value?.recipe ?? null);
}
</script>

<template>
  <v-dialog v-model="open" max-width="620" scrollable>
    <v-card :title="source ? t('sources.edit') : t('sources.add')">
      <!-- Room for the floating label of the first field. -->
      <v-card-text class="pt-4">
        <v-form id="source-form" @submit.prevent="submit">
          <v-autocomplete
            v-if="showCatalog"
            :model-value="chosenId"
            :items="catalogItems"
            :label="t('sources.catalog')"
            :hint="t('sources.catalogHint')"
            persistent-hint
            prepend-inner-icon="mdi-book-open-variant"
            clearable
            variant="outlined"
            density="comfortable"
            class="mb-4"
            data-test="catalog"
            @update:model-value="choose"
          />
          <v-select
            v-if="forges.length > 1"
            v-model="forgeName"
            :items="forges.map((f) => ({ value: f.name, title: f.name, props: { prependIcon: forgeIcon(f.kind) } }))"
            :label="t('sources.forge')"
            :disabled="!!source"
            variant="outlined"
            density="comfortable"
            class="mb-2"
            data-test="forge"
          />
          <v-text-field
            v-model="repository"
            :label="t('sources.repository', { host: forgeHostName })"
            :hint="repositoryLocked ? t('sources.repositoryLocked') : t('sources.repositoryHint', { host: forgeHostName })"
            persistent-hint
            :disabled="repositoryLocked"
            placeholder="owner/repo"
            :prepend-inner-icon="forgeIcon(currentForge?.kind)"
            variant="outlined"
            density="comfortable"
            :error-messages="
              unknownHost ? [t('sources.forgeUnknown')] : repository && !parsed ? [t('sources.repositoryInvalid', { host: forgeHostName })] : []
            "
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

          <div v-if="chosen" class="mb-4" data-test="catalog-recipe">
            <v-alert type="warning" variant="tonal" density="compact" class="mb-2" data-test="catalog-review">
              {{ t('sources.catalogReview', { pkg: chosen.recipe.packageName }) }}
            </v-alert>
            <v-textarea
              :model-value="chosen.yaml"
              readonly
              :label="t('sources.catalogRecipe')"
              rows="10"
              variant="outlined"
              hide-details
              spellcheck="false"
              class="recipe-yaml"
              data-test="catalog-yaml"
            />
            <div class="d-flex justify-end">
              <v-btn
                size="small"
                variant="text"
                prepend-icon="mdi-close"
                class="mt-1"
                data-test="catalog-clear"
                @click="choose(null)"
              >
                {{ t('sources.catalogClear') }}
              </v-btn>
            </div>
          </div>

          <div class="mb-4 text-body-2" aria-live="polite" data-test="preview">
            <span v-if="previewState === 'loading'" class="text-medium-emphasis">{{ t('sources.previewLoading') }}</span>
            <span v-else-if="previewState === 'none'" class="text-medium-emphasis">{{ t('sources.previewNone') }}</span>
            <span v-else-if="previewState === 'error'" class="text-medium-emphasis">{{ t('sources.previewError') }}</span>
            <template v-else-if="preview">
              <div class="mb-1">{{ t('sources.previewRelease', { tag: preview.tag }) }}</div>
              <div v-if="detected.length === 0" class="text-medium-emphasis">
                {{ chosen ? t('sources.previewRecipe') : t('sources.previewNoPackage') }}
              </div>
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
          <v-switch
            v-model="isPrivate"
            :label="t('sources.privateSource')"
            :hint="t('sources.privateSourceHint')"
            persistent-hint
            :disabled="repositoryLocked"
            color="accent"
            inset
            data-test="source-private-switch"
            @update:model-value="privateTouched = true"
          />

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

<style scoped>
.recipe-yaml :deep(textarea) {
  font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  font-size: 0.8125rem;
}
</style>
