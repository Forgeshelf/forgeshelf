<script setup lang="ts">
import type { ForgeInfo, Recipe, RecipeFormat, RecipePreviewResult, RecipeService, RecipeVerify } from '@forgeshelf/client';
import { computed, reactive, ref, toRaw, watch } from 'vue';
import { useI18n } from 'vue-i18n';

import RecipeYamlDialog from '@/components/RecipeYamlDialog.vue';
import { client } from '@/services/client';
import { errorMessage } from '@/services/errors';
import { warningText } from '@/services/recipe';
import { RECIPE_FORMATS } from '@/services/recipeYaml';

const props = defineProps<{
  sourceId: string;
  /** Recipe being edited; null to create one. */
  recipe: Recipe | null;
  /** Error returned by the server for the last submission. */
  error: string | null;
  saving: boolean;
  /** The source's `owner/repo`, when known: the default of an attestation's repository. */
  repository?: string | null;
  /** The source's forge, when known: attestations are only for GitHub. */
  forgeKind?: ForgeInfo['kind'] | null;
}>();
const open = defineModel<boolean>({ required: true });
const emit = defineEmits<{ submit: [recipe: Recipe] }>();
const { t, locale } = useI18n();

const RESTARTS: NonNullable<RecipeService['restart']>[] = ['no', 'on-failure', 'always'];

/** The relations of each package format, in the order of the form. */
const RELATIONS = [
  { format: 'deb', keys: ['depends', 'conflicts'] },
  { format: 'rpm', keys: ['rpmRequires', 'rpmConflicts'] },
  { format: 'arch', keys: ['archDepends', 'archConflicts'] },
  { format: 'alpine', keys: ['alpineDepends', 'alpineConflicts'] },
] as const;
type RelationKey = (typeof RELATIONS)[number]['keys'][number];
const RELATION_KEYS: RelationKey[] = RELATIONS.flatMap((r) => r.keys);

interface AssetRow {
  pattern: string;
  architecture: string;
  /** Empty: every format without a scoped pattern for the architecture. */
  formats: RecipeFormat[];
}
interface DirectoryRow {
  path: string;
  mode: string;
}
interface FileRow {
  source: string;
  destination: string;
  mode: string;
  config: boolean;
}

const form = reactive({
  packageName: '',
  description: '',
  license: '',
  homepage: '',
  maintainer: '',
  binaryName: '',
  binaryPath: '',
  assets: [] as AssetRow[],
  depends: '',
  conflicts: '',
  rpmRequires: '',
  rpmConflicts: '',
  archDepends: '',
  archConflicts: '',
  alpineDepends: '',
  alpineConflicts: '',
  checksums: '',
  minisignKey: '',
  minisignTag: false,
  cosignKey: '',
  withAttestation: false,
  attestationRepository: '',
  attestationWorkflow: '',
  attestationRef: '',
  sigstoreBundle: '',
  sigstoreIdentity: '',
  sigstoreIssuer: '',
  withUser: false,
  userName: '',
  userHome: '',
  withService: false,
  arguments: '',
  environmentFile: '',
  workingDirectory: '',
  restart: 'on-failure' as NonNullable<RecipeService['restart']>,
  enable: false,
  restartOnUpgrade: true,
  directories: [] as DirectoryRow[],
  files: [] as FileRow[],
});

const tab = ref<'edit' | 'preview'>('edit');
/** Only the latest preview request may show its answer. */
let previewRequest = 0;
/** Rows the user edited: only theirs show errors, not a new row's default. */
const touched = reactive(new Set<object>());
function touch(row: object) {
  touched.add(toRaw(row));
}
const preview = ref<RecipePreviewResult | null>(null);
/** The YAML export or import dialog. */
const yamlOpen = ref(false);
const yamlMode = ref<'export' | 'import'>('export');
const yamlRecipe = ref<Recipe | null>(null);
const previewing = ref(false);
const previewError = ref<string | null>(null);

/** Fills the form with `r`, or empties it for a new recipe. */
function fill(r: Recipe | null) {
  Object.assign(form, {
    packageName: r?.packageName ?? '',
    description: r?.description ?? '',
    license: r?.license ?? '',
    homepage: r?.homepage ?? '',
    maintainer: r?.maintainer ?? '',
    binaryName: r?.binaryName ?? '',
    binaryPath: r?.binaryPath ?? '',
    assets: r?.assets.length
      ? r.assets.map((a) => ({ pattern: a.pattern, architecture: a.architecture, formats: [...(a.formats ?? [])] }))
      : [{ pattern: '', architecture: 'amd64', formats: [] }],
    ...Object.fromEntries(RELATION_KEYS.map((key) => [key, (r?.[key] ?? []).join('\n')])),
    checksums: r?.verify?.checksums ?? '',
    minisignKey: r?.verify?.minisignKey ?? '',
    minisignTag: !!r?.verify?.minisignTag,
    cosignKey: r?.verify?.cosignKey ?? '',
    withAttestation: !!r?.verify?.attestation,
    attestationRepository: r?.verify?.attestation?.repository ?? '',
    attestationWorkflow: r?.verify?.attestation?.workflow ?? '',
    attestationRef: r?.verify?.attestation?.ref ?? '',
    sigstoreBundle: r?.verify?.sigstore?.bundle ?? '',
    sigstoreIdentity: r?.verify?.sigstore?.identity ?? '',
    sigstoreIssuer: r?.verify?.sigstore?.issuer ?? '',
    withUser: !!r?.user,
    userName: r?.user?.name ?? '',
    userHome: r?.user?.home ?? '',
    withService: !!r?.service,
    arguments: (r?.service?.arguments ?? []).join('\n'),
    environmentFile: r?.service?.environmentFile ?? '',
    workingDirectory: r?.service?.workingDirectory ?? '',
    restart: r?.service?.restart ?? 'on-failure',
    enable: r?.service?.enable ?? false,
    restartOnUpgrade: r?.service?.restartOnUpgrade ?? true,
    directories: (r?.directories ?? []).map((d) => ({ path: d.path, mode: d.mode ?? '' })),
    files: (r?.files ?? []).map((f) => ({
      source: f.source,
      destination: f.destination,
      mode: f.mode ?? '',
      config: f.config ?? false,
    })),
  });
  touched.clear();
}

watch(
  open,
  (isOpen) => {
    if (!isOpen) return;
    fill(props.recipe);
    yamlOpen.value = false;
    previewRequest += 1;
    previewing.value = false;
    tab.value = 'edit';
    preview.value = null;
    previewError.value = null;
  },
  { immediate: true }
);

/** A trimmed value, or nothing when empty. */
function text(value: string): string | undefined {
  return value.trim() || undefined;
}

/** Entries separated by commas or lines. */
function list(value: string, separator: RegExp = /[\n,]/): string[] {
  return value
    .split(separator)
    .map((x) => x.trim())
    .filter(Boolean);
}

/** A row the user left empty: ignored. */
const blank = (...values: string[]) => values.every((v) => !v.trim());

/** Fields of half-filled rows, flagged rather than dropped on save. */
const missing = computed(() => ({
  assets: form.assets.map((a) => ({
    pattern: !a.pattern.trim() && !blank(a.architecture),
    architecture: !a.architecture.trim() && !blank(a.pattern),
  })),
  directories: form.directories.map((d) => ({ path: !d.path.trim() && !blank(d.mode) })),
  files: form.files.map((f) => {
    const partial = !blank(f.source, f.destination, f.mode);
    return { source: partial && !f.source.trim(), destination: partial && !f.destination.trim() };
  }),
}));
/** Rows repeating an earlier one: an architecture has at most one unscoped
 *  pattern, and at most one pattern per format besides. */
const duplicates = computed(() => {
  const seen = new Set<string>();
  return form.assets.map((a) => {
    if (blank(a.pattern, a.architecture)) return false;
    const arch = a.architecture.trim();
    const keys = a.formats.length ? a.formats.map((f) => `${arch}/${f}`) : [`${arch}/*`];
    const repeated = keys.some((key) => seen.has(key));
    keys.forEach((key) => seen.add(key));
    return repeated;
  });
});
const formatItems = computed(() => RECIPE_FORMATS.map((f) => ({ value: f, title: t(`recipe.relationsFormat.${f}`) })));

const incomplete = computed(() =>
  [...missing.value.assets, ...missing.value.directories, ...missing.value.files].some((row) =>
    Object.values(row).some(Boolean)
  )
);
/** Error message of a field left empty in a half-filled row the user edited. */
const required = (isMissing: boolean | undefined, row: object) =>
  isMissing && touched.has(toRaw(row)) ? [t('recipe.required')] : [];

/** Whether the keyless signature is asked for: any of its fields filled. */
const withSigstore = computed(() => !blank(form.sigstoreBundle, form.sigstoreIdentity, form.sigstoreIssuer));
/** Attestations come from GitHub: offered when the forge is GitHub or not
 *  known, and kept switchable off when a recipe already has one. */
const attestationOffered = computed(() => !props.forgeKind || props.forgeKind === 'github' || form.withAttestation);

/** One `{asset}` or `{stem}`, as a file name: no path, no regex. */
function fileTemplate(value: string): boolean {
  const placeholders = (value.match(/\{asset\}|\{stem\}/g) ?? []).length;
  return (
    placeholders === 1 &&
    value !== '{asset}' &&
    value !== '{stem}' &&
    value.length <= 256 &&
    !/[/^$\\*()[\]|]/.test(value) &&
    !/\.(minisig|sig)$/.test(value) &&
    // Not an archive: that would be an input.
    !/\.(tar|tgz|txz|tzst|zip|gz|xz|zst)$/i.test(value)
  );
}
const isEmail = (value: string) => !value.includes('://') && /^[^@\s]+@[^@\s]*\.[^@\s]*$/.test(value);
const isUri = (value: string) => /^[A-Za-z0-9+.-]+:\/\/\S+$/.test(value);
/** A signer's identity: a URI or an email address, with at most one
 *  `{tag}` (the release's tag) and no other brace. */
const isIdentity = (value: string) => {
  const placeholders = value.split('{tag}').length - 1;
  const identity = value.replaceAll('{tag}', 'tag');
  return placeholders <= 1 && !/[{}]/.test(value.replaceAll('{tag}', '')) && (isEmail(identity) || isUri(identity));
};
const isHttps = (value: string) => /^https:\/\/[^/\s]\S*$/.test(value);
const isRepository = (value: string) =>
  /^[A-Za-z0-9._-]{1,100}\/[A-Za-z0-9._-]{1,100}$/.test(value) && value.split('/').every((n) => n !== '.' && n !== '..');
const isWorkflow = (value: string) =>
  /^\.github\/workflows\/[A-Za-z0-9._/-]+\.ya?ml$/.test(value) &&
  value.split('/').every((part) => part !== '' && part !== '.' && part !== '..');
const isRef = (value: string) =>
  value.startsWith('refs/') &&
  value.length > 'refs/'.length &&
  !/\s/.test(value) &&
  !value.includes('..') &&
  !/[{}@]/.test(value.replaceAll('{tag}', ''));

/** A signing workflow's identity, of the source's repository when known. */
const identityPlaceholder = computed(
  () => `https://github.com/${props.repository || 'owner/repo'}/.github/workflows/release.yml@refs/tags/v1.0.0`
);

/** Errors of the keyless and attestation fields, as the server would
 *  refuse them (it stays the authority): a message, or null. */
const verifyErrors = computed(() => {
  const bundle = form.sigstoreBundle.trim();
  const identity = form.sigstoreIdentity.trim();
  const issuer = form.sigstoreIssuer.trim();
  const sigstore = withSigstore.value;
  const attestation = form.withAttestation;
  const repository = form.attestationRepository.trim();
  const workflow = form.attestationWorkflow.trim();
  const gitRef = form.attestationRef.trim();
  const error = (failed: boolean, key: string) => (failed ? t(`recipe.verifyError.${key}`) : null);
  return {
    sigstoreBundle: error(sigstore && (!fileTemplate(bundle) || bundle === form.checksums.trim()), 'bundle'),
    sigstoreIdentity: sigstore && !identity ? t('recipe.verifyError.identityRequired') : error(sigstore && !isIdentity(identity), 'identity'),
    sigstoreIssuer: issuer
      ? error(sigstore && !isHttps(issuer), 'issuer')
      : error(sigstore && isEmail(identity.replaceAll('{tag}', 'tag')), 'issuerRequired'),
    attestationRepository: error(attestation && !!repository && !isRepository(repository), 'repository'),
    attestationWorkflow: attestation && !workflow ? t('recipe.verifyError.workflowRequired') : error(attestation && !isWorkflow(workflow), 'workflow'),
    attestationRef: error(attestation && !!gitRef && !isRef(gitRef), 'ref'),
  };
});
/** The messages of a field of `verifyErrors`. */
const verifyError = (key: keyof typeof verifyErrors.value) => {
  const message = verifyErrors.value[key];
  return message ? [message] : [];
};

const valid = computed(
  () =>
    form.packageName.trim().length > 0 &&
    !Object.values(verifyErrors.value).some(Boolean) &&
    form.assets.some((a) => !blank(a.pattern, a.architecture)) &&
    !incomplete.value &&
    !duplicates.value.some(Boolean) &&
    (!form.withUser || form.userName.trim().length > 0)
);

/** The recipe as the form describes it, without empty fields. */
function toRecipe(): Recipe {
  const recipe: Recipe = {
    packageName: form.packageName.trim(),
    description: text(form.description),
    license: text(form.license),
    homepage: text(form.homepage),
    maintainer: text(form.maintainer),
    binaryName: text(form.binaryName),
    binaryPath: text(form.binaryPath),
    assets: form.assets
      .filter((a) => !blank(a.pattern, a.architecture))
      .map((a) => ({
        pattern: a.pattern.trim(),
        architecture: a.architecture.trim(),
        ...(a.formats.length ? { formats: [...a.formats] } : {}),
      })),
  };
  for (const key of RELATION_KEYS) {
    const entries = list(form[key]);
    if (entries.length) recipe[key] = entries;
  }
  const verify: RecipeVerify = {
    checksums: text(form.checksums),
    minisignKey: text(form.minisignKey),
    cosignKey: text(form.cosignKey),
  };
  if (form.minisignTag && verify.minisignKey) verify.minisignTag = true;
  if (withSigstore.value) {
    verify.sigstore = {
      bundle: form.sigstoreBundle.trim(),
      identity: form.sigstoreIdentity.trim(),
      issuer: text(form.sigstoreIssuer),
    };
  }
  // The workflow is required (checked above); the repository defaults to
  // the source's.
  if (form.withAttestation) {
    verify.attestation = {
      repository: text(form.attestationRepository),
      workflow: form.attestationWorkflow.trim(),
      ref: text(form.attestationRef),
    };
  }
  if (Object.values(verify).some((v) => v !== undefined)) recipe.verify = verify;
  if (form.withUser) recipe.user = { name: form.userName.trim(), home: text(form.userHome) };
  if (form.withService) {
    const args = list(form.arguments, /\n/);
    recipe.service = {
      arguments: args.length ? args : undefined,
      environmentFile: text(form.environmentFile),
      workingDirectory: text(form.workingDirectory),
      restart: form.restart,
      enable: form.enable,
      restartOnUpgrade: form.restartOnUpgrade,
    };
  }
  const directories = form.directories
    .filter((d) => !blank(d.path, d.mode))
    .map((d) => ({ path: d.path.trim(), mode: text(d.mode) }));
  if (directories.length) recipe.directories = directories;
  const files = form.files
    .filter((f) => !blank(f.source, f.destination, f.mode))
    .map((f) => ({ source: f.source.trim(), destination: f.destination.trim(), mode: text(f.mode), config: f.config }));
  if (files.length) recipe.files = files;
  return recipe;
}

async function runPreview() {
  const request = ++previewRequest;
  previewing.value = true;
  previewError.value = null;
  try {
    const result = await client.previewRecipe(props.sourceId, toRecipe());
    if (request !== previewRequest) return;
    preview.value = result;
  } catch (e) {
    if (request !== previewRequest) return;
    preview.value = null;
    previewError.value = errorMessage(e, t);
  } finally {
    if (request === previewRequest) previewing.value = false;
  }
}

watch(tab, (value) => {
  if (value === 'preview') return void runPreview();
  // Back to the form: a preview still on its way is outdated, and the
  // error was about what is being changed.
  previewRequest += 1;
  previewing.value = false;
  previewError.value = null;
});
// A changed form makes the last preview error stale.
watch(
  form,
  () => {
    previewError.value = null;
  },
  { deep: true }
);

/** Files the server writes itself: unit, sysusers, tmpfiles, copyright. */
const generated = computed(() => preview.value?.preview.files.filter((f) => f.origin === 'generated' && f.content) ?? []);

const scripts = computed(() => {
  const p = preview.value?.preview;
  if (!p) return [];
  return [
    ...p.debScripts.map((s) => ({ title: `Debian · ${s.name}`, body: s.body })),
    ...p.rpmScripts.map((s) => ({ title: `RPM · ${s.name}`, body: s.body })),
  ];
});

const rpmRows = computed(() => {
  const rpm = preview.value?.preview.rpm;
  if (!rpm) return [];
  return [
    { label: t('recipe.preview.rpmName'), value: rpm.name },
    { label: t('recipe.preview.rpmVersion'), value: `${rpm.version}-${rpm.release}` },
    { label: t('recipe.preview.rpmArchitecture'), value: rpm.architecture ?? t('recipe.preview.noRpmArchitecture') },
    { label: t('recipe.license'), value: rpm.license },
    { label: t('recipe.preview.rpmSummary'), value: rpm.summary },
    { label: t('recipe.preview.rpmPackager'), value: rpm.packager },
    { label: t('recipe.rpmRequires'), value: rpm.requires.join(', ') || '—' },
    { label: t('recipe.rpmConflicts'), value: rpm.conflicts.join(', ') || '—' },
  ];
});

function openYaml(mode: 'export' | 'import') {
  yamlMode.value = mode;
  yamlRecipe.value = mode === 'export' ? toRecipe() : null;
  yamlOpen.value = true;
}

/** An imported recipe replaces the whole form. */
function importRecipe(recipe: Recipe) {
  fill(recipe);
  tab.value = 'edit';
}

function submit() {
  if (valid.value) emit('submit', toRecipe());
}
</script>

<template>
  <v-dialog v-model="open" max-width="900" scrollable>
    <v-card :title="recipe ? t('recipe.edit') : t('recipe.create')">
      <v-tabs v-model="tab" color="accent" class="px-4">
        <v-tab value="edit" data-test="recipe-tab-edit">{{ t('recipe.tabEdit') }}</v-tab>
        <v-tab value="preview" :disabled="!valid" data-test="recipe-tab-preview">{{ t('recipe.tabPreview') }}</v-tab>
      </v-tabs>
      <v-divider />
      <!-- Room for the floating label of the first field. -->
      <v-card-text class="pt-4">
        <v-alert
          v-if="error || previewError"
          type="error"
          variant="tonal"
          density="compact"
          class="mb-4"
          data-test="recipe-error"
        >
          {{ error || previewError }}
        </v-alert>

        <v-form v-show="tab === 'edit'" id="recipe-form" @submit.prevent="submit">
          <h3 class="text-subtitle-1 font-weight-medium mb-2">{{ t('recipe.package') }}</h3>
          <v-row dense>
            <v-col cols="12" sm="6">
              <v-text-field
                v-model="form.packageName"
                :label="t('recipe.packageName')"
                :hint="t('recipe.packageNameHint')"
                persistent-hint
                variant="outlined"
                density="comfortable"
                autofocus
                data-test="recipe-package-name"
              />
            </v-col>
            <v-col cols="12" sm="6">
              <v-text-field v-model="form.license" :label="t('recipe.license')" placeholder="MIT" variant="outlined" density="comfortable" data-test="recipe-license" />
            </v-col>
            <v-col cols="12">
              <v-textarea
                v-model="form.description"
                :label="t('recipe.description')"
                :hint="t('recipe.descriptionHint')"
                persistent-hint
                rows="2"
                auto-grow
                variant="outlined"
                density="comfortable"
                data-test="recipe-description"
              />
            </v-col>
            <v-col cols="12" sm="6">
              <v-text-field v-model="form.homepage" :label="t('recipe.homepage')" variant="outlined" density="comfortable" data-test="recipe-homepage" />
            </v-col>
            <v-col cols="12" sm="6">
              <v-text-field
                v-model="form.maintainer"
                :label="t('recipe.maintainer')"
                :hint="t('recipe.maintainerHint')"
                persistent-hint
                variant="outlined"
                density="comfortable"
                data-test="recipe-maintainer"
              />
            </v-col>
          </v-row>

          <h3 class="text-subtitle-1 font-weight-medium mt-4 mb-2">{{ t('recipe.binary') }}</h3>
          <v-row dense>
            <v-col cols="12" sm="6">
              <v-text-field
                v-model="form.binaryName"
                :label="t('recipe.binaryName')"
                :hint="t('recipe.binaryNameHint')"
                persistent-hint
                variant="outlined"
                density="comfortable"
                data-test="recipe-binary-name"
              />
            </v-col>
            <v-col cols="12" sm="6">
              <v-text-field
                v-model="form.binaryPath"
                :label="t('recipe.binaryPath')"
                :hint="t('recipe.binaryPathHint')"
                persistent-hint
                placeholder="tool-*/tool"
                variant="outlined"
                density="comfortable"
                data-test="recipe-binary-path"
              />
            </v-col>
          </v-row>

          <h3 class="text-subtitle-1 font-weight-medium mt-4">{{ t('recipe.assets') }}</h3>
          <p class="text-body-2 text-medium-emphasis mb-1">{{ t('recipe.assetsHint') }}</p>
          <p class="text-body-2 text-medium-emphasis mb-2" data-test="recipe-asset-formats-hint">{{ t('recipe.assetFormatsHint') }}</p>
          <v-row v-for="(a, i) in form.assets" :key="i" dense align="center">
            <v-col cols="12" sm="5">
              <v-text-field
                v-model="a.pattern"
                @update:model-value="touch(a)"
                :label="t('recipe.pattern')"
                placeholder="linux_amd64\.tar\.gz$"
                variant="outlined"
                density="comfortable"
                hide-details="auto"
                :error-messages="required(missing.assets[i]?.pattern, a)"
                :data-test="`recipe-asset-pattern-${i}`"
              />
            </v-col>
            <v-col cols="12" sm="2">
              <v-text-field
                v-model="a.architecture"
                @update:model-value="touch(a)"
                :label="t('recipe.architecture')"
                placeholder="amd64"
                variant="outlined"
                density="comfortable"
                hide-details="auto"
                :error-messages="required(missing.assets[i]?.architecture, a)"
                :data-test="`recipe-asset-arch-${i}`"
              />
            </v-col>
            <v-col cols="10" sm="4">
              <v-select
                v-model="a.formats"
                :items="formatItems"
                :label="t('recipe.assetFormats')"
                :placeholder="t('recipe.allFormats')"
                persistent-placeholder
                multiple
                chips
                closable-chips
                variant="outlined"
                density="comfortable"
                hide-details="auto"
                :error-messages="duplicates[i] ? [t('recipe.duplicateAsset')] : []"
                :data-test="`recipe-asset-formats-${i}`"
              />
            </v-col>
            <v-col cols="2" sm="1" class="text-end">
              <v-btn
                icon="mdi-close"
                size="small"
                variant="text"
                :disabled="form.assets.length === 1"
                :aria-label="t('recipe.removeRow')"
                :data-test="`remove-asset-${i}`"
                @click="form.assets.splice(i, 1)"
              />
            </v-col>
          </v-row>
          <v-btn
            variant="text"
            size="small"
            prepend-icon="mdi-plus"
            class="mt-1"
            data-test="add-asset"
            @click="form.assets.push({ pattern: '', architecture: '', formats: [] })"
          >
            {{ t('recipe.addAsset') }}
          </v-btn>

          <h3 class="text-subtitle-1 font-weight-medium mt-4">{{ t('recipe.relations') }}</h3>
          <p class="text-body-2 text-medium-emphasis mb-2">{{ t('recipe.relationsHint') }}</p>
          <template v-for="group in RELATIONS" :key="group.format">
            <div class="text-body-2 font-weight-medium mt-2 mb-1">{{ t(`recipe.relationsFormat.${group.format}`) }}</div>
            <p v-if="group.format === 'alpine'" class="text-body-2 text-medium-emphasis mb-2" data-test="recipe-alpine-musl">
              {{ t('recipe.alpineMusl') }}
            </p>
            <v-row dense>
              <v-col v-for="key in group.keys" :key="key" cols="12" sm="6">
                <v-textarea
                  v-model="form[key]"
                  :label="t(`recipe.${key}`)"
                  rows="1"
                  auto-grow
                  variant="outlined"
                  density="comfortable"
                  hide-details
                  :data-test="`recipe-${key}`"
                />
              </v-col>
            </v-row>
          </template>

          <h3 class="text-subtitle-1 font-weight-medium mt-4">{{ t('recipe.verify') }}</h3>
          <p class="text-body-2 text-medium-emphasis mb-2">{{ t('recipe.verifyHint') }}</p>
          <v-row dense>
            <v-col cols="12" sm="6">
              <v-text-field
                v-model="form.checksums"
                :label="t('recipe.checksums')"
                :hint="t('recipe.checksumsHint')"
                persistent-hint
                placeholder="^SHA256SUMS$"
                variant="outlined"
                density="comfortable"
                data-test="recipe-checksums"
              />
            </v-col>
            <v-col cols="12" sm="6">
              <v-text-field
                v-model="form.minisignKey"
                :label="t('recipe.minisignKey')"
                :hint="t('recipe.minisignKeyHint')"
                persistent-hint
                placeholder="RWQ…"
                variant="outlined"
                density="comfortable"
                spellcheck="false"
                data-test="recipe-minisign-key"
              />
              <v-checkbox
                v-model="form.minisignTag"
                :label="t('recipe.minisignTag')"
                :disabled="!form.minisignKey.trim()"
                color="accent"
                density="compact"
                hide-details
                data-test="recipe-minisign-tag"
              />
            </v-col>
            <v-col cols="12">
              <v-textarea
                v-model="form.cosignKey"
                :label="t('recipe.cosignKey')"
                :hint="t('recipe.cosignKeyHint')"
                persistent-hint
                :placeholder="'-----BEGIN PUBLIC KEY-----\n…\n-----END PUBLIC KEY-----'"
                rows="3"
                auto-grow
                variant="outlined"
                density="comfortable"
                spellcheck="false"
                class="recipe-key"
                data-test="recipe-cosign-key"
              />
            </v-col>
          </v-row>

          <h4 class="text-subtitle-2 font-weight-medium mt-3">{{ t('recipe.sigstore') }}</h4>
          <p class="text-body-2 text-medium-emphasis mb-2" data-test="recipe-sigstore-hint">{{ t('recipe.sigstoreHint') }}</p>
          <v-row dense>
            <v-col cols="12" sm="6">
              <v-text-field
                v-model="form.sigstoreBundle"
                :label="t('recipe.sigstoreBundle')"
                :hint="t('recipe.sigstoreBundleHint')"
                persistent-hint
                placeholder="{asset}.sigstore.json"
                :error-messages="verifyError('sigstoreBundle')"
                variant="outlined"
                density="comfortable"
                spellcheck="false"
                data-test="recipe-sigstore-bundle"
              />
            </v-col>
            <v-col cols="12" sm="6">
              <v-text-field
                v-model="form.sigstoreIssuer"
                :label="t('recipe.sigstoreIssuer')"
                :hint="t('recipe.sigstoreIssuerHint')"
                persistent-hint
                placeholder="https://token.actions.githubusercontent.com"
                :error-messages="verifyError('sigstoreIssuer')"
                variant="outlined"
                density="comfortable"
                spellcheck="false"
                data-test="recipe-sigstore-issuer"
              />
            </v-col>
            <v-col cols="12">
              <v-text-field
                v-model="form.sigstoreIdentity"
                :label="t('recipe.sigstoreIdentity')"
                :hint="t('recipe.sigstoreIdentityHint')"
                persistent-hint
                :placeholder="identityPlaceholder"
                :error-messages="verifyError('sigstoreIdentity')"
                variant="outlined"
                density="comfortable"
                spellcheck="false"
                data-test="recipe-sigstore-identity"
              />
            </v-col>
          </v-row>

          <h4 class="text-subtitle-2 font-weight-medium mt-3">{{ t('recipe.attestation') }}</h4>
          <p class="text-body-2 text-medium-emphasis" data-test="recipe-attestation-hint">{{ t('recipe.attestationHint') }}</p>
          <v-switch
            v-model="form.withAttestation"
            :label="t('recipe.withAttestation')"
            :disabled="!attestationOffered"
            :messages="attestationOffered ? [] : [t('recipe.attestationGithubOnly')]"
            :hide-details="attestationOffered"
            color="accent"
            inset
            data-test="recipe-attestation"
          />
          <v-row v-if="form.withAttestation" dense>
            <v-col cols="12" sm="6">
              <v-text-field
                v-model="form.attestationRepository"
                :label="t('recipe.attestationRepository')"
                :hint="t('recipe.attestationRepositoryHint')"
                persistent-hint
                :placeholder="repository || 'owner/repo'"
                :error-messages="verifyError('attestationRepository')"
                variant="outlined"
                density="comfortable"
                spellcheck="false"
                data-test="recipe-attestation-repository"
              />
            </v-col>
            <v-col cols="12" sm="6">
              <v-text-field
                v-model="form.attestationWorkflow"
                :label="t('recipe.attestationWorkflow')"
                :hint="t('recipe.attestationWorkflowHint')"
                persistent-hint
                placeholder=".github/workflows/release.yml"
                :error-messages="verifyError('attestationWorkflow')"
                variant="outlined"
                density="comfortable"
                spellcheck="false"
                data-test="recipe-attestation-workflow"
              />
            </v-col>
            <v-col cols="12">
              <v-text-field
                v-model="form.attestationRef"
                :label="t('recipe.attestationRef')"
                :hint="t('recipe.attestationRefHint')"
                persistent-hint
                placeholder="refs/tags/{tag}"
                :error-messages="verifyError('attestationRef')"
                variant="outlined"
                density="comfortable"
                spellcheck="false"
                data-test="recipe-attestation-ref"
              />
            </v-col>
          </v-row>

          <h3 class="text-subtitle-1 font-weight-medium mt-4">{{ t('recipe.user') }}</h3>
          <v-switch v-model="form.withUser" :label="t('recipe.withUser')" color="accent" inset hide-details data-test="recipe-user" />
          <v-row v-if="form.withUser" dense>
            <v-col cols="12" sm="6">
              <v-text-field v-model="form.userName" :label="t('recipe.userName')" variant="outlined" density="comfortable" data-test="recipe-user-name" />
            </v-col>
            <v-col cols="12" sm="6">
              <v-text-field
                v-model="form.userHome"
                :label="t('recipe.userHome')"
                :hint="t('recipe.userHomeHint')"
                persistent-hint
                variant="outlined"
                density="comfortable"
                data-test="recipe-user-home"
              />
            </v-col>
          </v-row>

          <h3 class="text-subtitle-1 font-weight-medium mt-4">{{ t('recipe.service') }}</h3>
          <v-switch v-model="form.withService" :label="t('recipe.withService')" color="accent" inset hide-details data-test="recipe-service" />
          <template v-if="form.withService">
            <p v-if="!form.withUser" class="text-body-2 text-warning mb-2">{{ t('recipe.serviceNeedsUser') }}</p>
            <v-row dense>
              <v-col cols="12">
                <v-textarea
                  v-model="form.arguments"
                  :label="t('recipe.arguments')"
                  :hint="t('recipe.argumentsHint')"
                  persistent-hint
                  rows="2"
                  auto-grow
                  variant="outlined"
                  density="comfortable"
                  data-test="recipe-arguments"
                />
              </v-col>
              <v-col cols="12" sm="6">
                <v-text-field
                  v-model="form.environmentFile"
                  :label="t('recipe.environmentFile')"
                  placeholder="/etc/default/tool"
                  variant="outlined"
                  density="comfortable"
                  data-test="recipe-environment-file"
                />
              </v-col>
              <v-col cols="12" sm="6">
                <v-text-field
                  v-model="form.workingDirectory"
                  :label="t('recipe.workingDirectory')"
                  variant="outlined"
                  density="comfortable"
                  data-test="recipe-working-directory"
                />
              </v-col>
              <v-col cols="12" sm="4">
                <v-select
                  v-model="form.restart"
                  :items="RESTARTS.map((r) => ({ value: r, title: t(`recipe.restartValue.${r}`) }))"
                  :label="t('recipe.restart')"
                  variant="outlined"
                  density="comfortable"
                  data-test="recipe-restart"
                />
              </v-col>
              <v-col cols="12" sm="4">
                <v-checkbox v-model="form.enable" :label="t('recipe.enable')" color="accent" hide-details data-test="recipe-enable" />
              </v-col>
              <v-col cols="12" sm="4">
                <v-checkbox
                  v-model="form.restartOnUpgrade"
                  :label="t('recipe.restartOnUpgrade')"
                  color="accent"
                  hide-details
                  data-test="recipe-restart-on-upgrade"
                />
              </v-col>
            </v-row>
          </template>

          <h3 class="text-subtitle-1 font-weight-medium mt-4">{{ t('recipe.directories') }}</h3>
          <p class="text-body-2 text-medium-emphasis mb-2">{{ t('recipe.directoriesHint') }}</p>
          <v-row v-for="(d, i) in form.directories" :key="i" dense align="center">
            <v-col cols="12" sm="8">
              <v-text-field
                v-model="d.path"
                @update:model-value="touch(d)"
                :label="t('recipe.path')"
                placeholder="/var/lib/tool"
                variant="outlined"
                density="comfortable"
                hide-details="auto"
                :error-messages="required(missing.directories[i]?.path, d)"
                :data-test="`recipe-directory-path-${i}`"
              />
            </v-col>
            <v-col cols="10" sm="3">
              <v-text-field v-model="d.mode"
                @update:model-value="touch(d)" :label="t('recipe.mode')" placeholder="0750" variant="outlined" density="comfortable" hide-details />
            </v-col>
            <v-col cols="2" sm="1" class="text-end">
              <v-btn icon="mdi-close" size="small" variant="text" :aria-label="t('recipe.removeRow')" @click="form.directories.splice(i, 1)" />
            </v-col>
          </v-row>
          <v-btn
            variant="text"
            size="small"
            prepend-icon="mdi-plus"
            data-test="add-directory"
            @click="form.directories.push({ path: '', mode: '' })"
          >
            {{ t('recipe.addDirectory') }}
          </v-btn>

          <h3 class="text-subtitle-1 font-weight-medium mt-4">{{ t('recipe.files') }}</h3>
          <p class="text-body-2 text-medium-emphasis mb-2">{{ t('recipe.filesHint') }}</p>
          <v-row v-for="(f, i) in form.files" :key="i" dense align="center">
            <v-col cols="12" sm="4">
              <v-text-field
                v-model="f.source"
                @update:model-value="touch(f)"
                :label="t('recipe.fileSource')"
                placeholder="tool-*/LICENSE"
                variant="outlined"
                density="comfortable"
                hide-details="auto"
                :error-messages="required(missing.files[i]?.source, f)"
                :data-test="`recipe-file-source-${i}`"
              />
            </v-col>
            <v-col cols="12" sm="4">
              <v-text-field
                v-model="f.destination"
                @update:model-value="touch(f)"
                :label="t('recipe.fileDestination')"
                variant="outlined"
                density="comfortable"
                hide-details="auto"
                :error-messages="required(missing.files[i]?.destination, f)"
                :data-test="`recipe-file-destination-${i}`"
              />
            </v-col>
            <v-col cols="5" sm="2">
              <v-text-field v-model="f.mode"
                @update:model-value="touch(f)" :label="t('recipe.mode')" placeholder="0644" variant="outlined" density="comfortable" hide-details />
            </v-col>
            <v-col cols="5" sm="1">
              <v-checkbox v-model="f.config" :label="t('recipe.config')" color="accent" density="compact" hide-details />
            </v-col>
            <v-col cols="2" sm="1" class="text-end">
              <v-btn icon="mdi-close" size="small" variant="text" :aria-label="t('recipe.removeRow')" @click="form.files.splice(i, 1)" />
            </v-col>
          </v-row>
          <v-btn
            variant="text"
            size="small"
            prepend-icon="mdi-plus"
            data-test="add-file"
            @click="form.files.push({ source: '', destination: '', mode: '', config: false })"
          >
            {{ t('recipe.addFile') }}
          </v-btn>
        </v-form>

        <div v-if="tab === 'preview'" data-test="recipe-preview">
          <v-progress-linear v-if="previewing" indeterminate color="accent" class="mb-4" />
          <template v-if="preview">
            <p class="text-body-2 text-medium-emphasis mb-4">
              {{
                preview.tag
                  ? t('recipe.preview.fromTag', { tag: preview.tag, arch: preview.preview.architecture })
                  : t('recipe.preview.noTag', { arch: preview.preview.architecture })
              }}
            </p>
            <v-alert v-if="preview.warnings.length" type="warning" variant="tonal" density="compact" class="mb-4" data-test="preview-warnings">
              <div v-for="(w, i) in preview.warnings" :key="i">{{ warningText(w, t, locale) }}</div>
            </v-alert>

            <h3 class="text-subtitle-1 font-weight-medium mb-2">{{ t('recipe.preview.files') }}</h3>
            <v-table density="compact" class="mb-4" data-test="preview-files">
              <thead>
                <tr>
                  <th>{{ t('recipe.path') }}</th>
                  <th>{{ t('recipe.mode') }}</th>
                  <th>{{ t('recipe.preview.origin') }}</th>
                  <th>{{ t('recipe.config') }}</th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="f in preview.preview.files" :key="f.path">
                  <td><code class="text-body-2">{{ f.path }}</code></td>
                  <td><code class="text-body-2">{{ f.mode }}</code></td>
                  <td class="text-body-2">
                    {{ t(`recipe.origin.${f.origin}`) }}
                    <span v-if="f.source" class="text-medium-emphasis">({{ f.source }})</span>
                  </td>
                  <td>
                    <v-icon v-if="f.config" icon="mdi-check" size="small" :aria-label="t('detail.yes')" />
                  </td>
                </tr>
              </tbody>
            </v-table>

            <template v-if="generated.length">
              <h3 class="text-subtitle-1 font-weight-medium mb-2">{{ t('recipe.preview.generated') }}</h3>
              <div v-for="f in generated" :key="f.path" class="mb-4" data-test="preview-generated">
                <div class="text-body-2 font-weight-medium mb-1"><code>{{ f.path }}</code></div>
                <pre class="recipe-code">{{ f.content }}</pre>
              </div>
            </template>

            <h3 class="text-subtitle-1 font-weight-medium mb-2">{{ t('recipe.preview.debControl') }}</h3>
            <pre class="recipe-code mb-4" data-test="preview-control">{{ preview.preview.debControl }}</pre>

            <h3 class="text-subtitle-1 font-weight-medium mb-2">{{ t('recipe.preview.rpm') }}</h3>
            <v-table density="compact" class="mb-4" data-test="preview-rpm">
              <tbody>
                <tr v-for="row in rpmRows" :key="row.label">
                  <td class="text-medium-emphasis text-body-2">{{ row.label }}</td>
                  <td class="text-body-2">{{ row.value }}</td>
                </tr>
              </tbody>
            </v-table>

            <h3 class="text-subtitle-1 font-weight-medium mb-2">{{ t('recipe.preview.scripts') }}</h3>
            <p v-if="scripts.length === 0" class="text-body-2 text-medium-emphasis">{{ t('recipe.preview.noScripts') }}</p>
            <v-expansion-panels v-else variant="accordion" multiple data-test="preview-scripts">
              <v-expansion-panel v-for="s in scripts" :key="s.title" :title="s.title">
                <v-expansion-panel-text>
                  <pre class="recipe-code">{{ s.body }}</pre>
                </v-expansion-panel-text>
              </v-expansion-panel>
            </v-expansion-panels>
          </template>
        </div>
      </v-card-text>
      <v-card-actions>
        <v-btn variant="text" prepend-icon="mdi-file-import-outline" data-test="recipe-import-yaml" @click="openYaml('import')">
          {{ t('recipe.yaml.import') }}
        </v-btn>
        <v-btn variant="text" prepend-icon="mdi-file-export-outline" data-test="recipe-export-yaml" @click="openYaml('export')">
          {{ t('recipe.yaml.export') }}
        </v-btn>
        <v-spacer />
        <v-btn variant="text" @click="open = false">{{ t('common.cancel') }}</v-btn>
        <v-btn variant="outlined" :disabled="!valid" :loading="previewing" data-test="preview-recipe" @click="tab === 'preview' ? runPreview() : (tab = 'preview')">
          {{ t('recipe.tabPreview') }}
        </v-btn>
        <v-btn
          color="accent"
          variant="flat"
          :disabled="!valid"
          :loading="saving"
          data-test="save-recipe"
          @click="submit"
        >
          {{ t('common.save') }}
        </v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>
  <RecipeYamlDialog v-model="yamlOpen" :mode="yamlMode" :recipe="yamlRecipe" @apply="importRecipe" />
</template>

<style scoped>
.recipe-key :deep(textarea) {
  font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  font-size: 0.8125rem;
}
.recipe-code {
  font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  font-size: 0.8125rem;
  white-space: pre-wrap;
  word-break: break-all;
  padding: 8px 12px;
  border-radius: 4px;
  background: rgba(var(--v-theme-on-surface), 0.05);
}
</style>
