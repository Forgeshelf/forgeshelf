<script setup lang="ts">
import type { Recipe } from '@forgeshelf/client';
import { ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';

import { copyText } from '@/services/clipboard';
import { RecipeYamlError, recipeFileName, recipeFromYaml, recipeToYaml } from '@/services/recipeYaml';

const props = defineProps<{
  /** `export` shows `recipe` as YAML; `import` reads one back. */
  mode: 'export' | 'import';
  /** The recipe to export. */
  recipe?: Recipe | null;
}>();
const open = defineModel<boolean>({ required: true });
const emit = defineEmits<{ apply: [recipe: Recipe] }>();
const { t } = useI18n();

const text = ref('');
const error = ref<string | null>(null);
const copied = ref<boolean | null>(null);

watch(
  open,
  (isOpen) => {
    if (!isOpen) return;
    text.value = props.mode === 'export' && props.recipe ? recipeToYaml(props.recipe) : '';
    error.value = null;
    copied.value = null;
  },
  { immediate: true }
);
watch(text, () => {
  error.value = null;
});

function apply() {
  try {
    const recipe = recipeFromYaml(text.value);
    emit('apply', recipe);
    open.value = false;
  } catch (e) {
    error.value =
      e instanceof RecipeYamlError
        ? t(`recipe.yaml.error.${e.key}`, {
            ...e.params,
            expected: e.params.expected ? t(`recipe.yaml.kind.${e.params.expected}`) : '',
          })
        : String(e);
  }
}

async function load(files: File | File[] | null | undefined) {
  const file = Array.isArray(files) ? files[0] : files;
  if (file) text.value = await file.text();
}

async function copy() {
  copied.value = await copyText(text.value);
}

function download() {
  const url = URL.createObjectURL(new Blob([text.value], { type: 'application/yaml' }));
  const link = document.createElement('a');
  link.href = url;
  link.download = recipeFileName(props.recipe ?? { packageName: '' });
  link.click();
  URL.revokeObjectURL(url);
}
</script>

<template>
  <v-dialog v-model="open" max-width="720" scrollable>
    <v-card :title="mode === 'export' ? t('recipe.yaml.exportTitle') : t('recipe.yaml.importTitle')" data-test="recipe-yaml">
      <v-card-text class="pt-2">
        <p class="text-body-2 text-medium-emphasis mb-4">
          {{ mode === 'export' ? t('recipe.yaml.exportHint') : t('recipe.yaml.importHint') }}
        </p>
        <v-alert v-if="error" type="error" variant="tonal" density="compact" class="mb-4" data-test="recipe-yaml-error">{{ error }}</v-alert>
        <v-alert v-if="copied === false" type="warning" variant="tonal" density="compact" class="mb-4">{{ t('common.copyFailed') }}</v-alert>
        <v-file-input
          v-if="mode === 'import'"
          :label="t('recipe.yaml.file')"
          accept=".yaml,.yml,application/yaml,text/yaml"
          prepend-icon="mdi-file-upload-outline"
          variant="outlined"
          density="comfortable"
          hide-details
          class="mb-4"
          data-test="recipe-yaml-file"
          @update:model-value="load"
        />
        <v-textarea
          v-model="text"
          :readonly="mode === 'export'"
          :label="t('recipe.yaml.document')"
          :placeholder="mode === 'import' ? 'packageName: &quot;tool&quot;' : undefined"
          rows="14"
          variant="outlined"
          hide-details
          spellcheck="false"
          class="recipe-yaml"
          data-test="recipe-yaml-text"
        />
      </v-card-text>
      <v-card-actions>
        <v-spacer />
        <v-btn variant="text" data-test="recipe-yaml-close" @click="open = false">
          {{ mode === 'export' ? t('common.close') : t('common.cancel') }}
        </v-btn>
        <template v-if="mode === 'export'">
          <v-btn variant="outlined" :prepend-icon="copied ? 'mdi-check' : 'mdi-content-copy'" data-test="recipe-yaml-copy" @click="copy">
            {{ copied ? t('recipe.yaml.copied') : t('recipe.yaml.copy') }}
          </v-btn>
          <v-btn color="accent" variant="flat" prepend-icon="mdi-download" data-test="recipe-yaml-download" @click="download">
            {{ t('recipe.yaml.download') }}
          </v-btn>
        </template>
        <v-btn
          v-else
          color="accent"
          variant="flat"
          :disabled="!text.trim()"
          data-test="recipe-yaml-apply"
          @click="apply"
        >
          {{ t('recipe.yaml.apply') }}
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
