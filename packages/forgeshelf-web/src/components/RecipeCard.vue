<script setup lang="ts">
import { type ForgeInfo, HttpError, type Recipe, type RecipeVerify, type RecipeView } from '@forgeshelf/client';
import { computed, onMounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';

import ConfirmDialog from '@/components/ConfirmDialog.vue';
import HintText from '@/components/HintText.vue';
import RecipeBuilds from '@/components/RecipeBuilds.vue';
import RecipeDialog from '@/components/RecipeDialog.vue';
import RecipeYamlDialog from '@/components/RecipeYamlDialog.vue';
import { client } from '@/services/client';
import { errorMessage } from '@/services/errors';
import { relativeTime } from '@/services/format';
import { warningText } from '@/services/recipe';

const props = defineProps<{
  sourceId: string;
  /** The source's `owner/repo`, when known. */
  repository?: string | null;
  /** The source's forge, when known. */
  forgeKind?: ForgeInfo['kind'] | null;
}>();
const emit = defineEmits<{ notify: [text: string, color?: string] }>();
const { t, locale } = useI18n();

const recipe = ref<RecipeView | null>(null);
/** Whether the caller may write the recipe (from the recipe, or asked before there is one). */
const editable = ref(false);
const loaded = ref(false);

const dialog = ref(false);
const saving = ref(false);
const saveError = ref<string | null>(null);
const exporting = ref(false);
const confirmRemove = ref(false);
const removing = ref(false);

async function load() {
  try {
    recipe.value = await client.getRecipe(props.sourceId);
    editable.value = recipe.value.editable;
  } catch (e) {
    recipe.value = null;
    // No recipe yet: may the caller write one? Any other error: no section.
    editable.value =
      e instanceof HttpError && e.status === 404
        ? await client.getRecipeAccess(props.sourceId).then(
            (a) => a.editable,
            () => false
          )
        : false;
  } finally {
    loaded.value = true;
  }
}
onMounted(load);

/** An attestation check in short: who built the file, with what, from where. */
function attestationSummary(check: RecipeVerify['attestation']): string | null {
  if (!check) return null;
  const details = [check.repository || props.repository, check.workflow?.split('/').pop(), check.ref].filter(Boolean);
  return details.length ? `attestation (${details.join(', ')})` : 'attestation';
}

/** The summary rows of a stored recipe. */
const summary = computed(() => {
  const r = recipe.value;
  if (!r) return [];
  const rows = [
    { label: t('recipe.packageName'), value: r.packageName },
    { label: t('recipe.installedAs'), value: `/usr/bin/${r.binaryName || r.packageName}` },
  ];
  if (r.user) rows.push({ label: t('recipe.user'), value: r.user.home ? `${r.user.name} (${r.user.home})` : r.user.name });
  if (r.service) {
    const enabled = r.service.enable ? t('recipe.serviceEnabled') : t('recipe.serviceDisabled');
    rows.push({ label: t('recipe.service'), value: `${r.packageName}.service, ${enabled}` });
  }
  if (r.verify) {
    const checks = [
      r.verify.checksums ? t('recipe.verifyChecksums', { pattern: r.verify.checksums }) : null,
      r.verify.minisignKey ? (r.verify.minisignTag ? t('recipe.minisignWithTag') : 'minisign') : null,
      r.verify.cosignKey ? 'cosign' : null,
      attestationSummary(r.verify.attestation),
      r.verify.sigstore ? `sigstore (${r.verify.sigstore.identity})` : null,
    ].filter((c): c is string => !!c);
    if (checks.length) rows.push({ label: t('recipe.verification'), value: checks.join(' + ') });
  }
  return rows;
});

function openEditor() {
  saveError.value = null;
  dialog.value = true;
}

async function save(input: Recipe) {
  saving.value = true;
  saveError.value = null;
  try {
    recipe.value = await client.putRecipe(props.sourceId, input);
    editable.value = recipe.value.editable;
    dialog.value = false;
    emit('notify', t('recipe.saved', { revision: recipe.value.revision }));
  } catch (e) {
    saveError.value = errorMessage(e, t);
  } finally {
    saving.value = false;
  }
}

async function remove() {
  removing.value = true;
  try {
    await client.deleteRecipe(props.sourceId);
    recipe.value = null;
    confirmRemove.value = false;
    emit('notify', t('recipe.removed'));
  } catch (e) {
    confirmRemove.value = false;
    emit('notify', errorMessage(e, t), 'error');
  } finally {
    removing.value = false;
  }
}
</script>

<template>
  <template v-if="loaded && (recipe || editable)">
    <v-card variant="outlined" class="mt-4" data-test="recipe-card">
      <v-card-item :title="t('recipe.title')">
        <template #append>
          <v-btn
            v-if="recipe"
            variant="text"
            prepend-icon="mdi-file-export-outline"
            class="me-2"
            data-test="export-recipe"
            @click="exporting = true"
          >
            {{ t('recipe.yaml.export') }}
          </v-btn>
          <template v-if="editable && recipe">
            <v-btn variant="text" color="error" prepend-icon="mdi-delete" data-test="remove-recipe" @click="confirmRemove = true">
              {{ t('recipe.remove') }}
            </v-btn>
            <v-btn variant="outlined" prepend-icon="mdi-pencil" class="ms-2" data-test="edit-recipe" @click="openEditor">
              {{ t('recipe.edit') }}
            </v-btn>
          </template>
          <v-btn
            v-else-if="editable"
            color="accent"
            variant="flat"
            prepend-icon="mdi-package-variant-plus"
            data-test="create-recipe"
            @click="openEditor"
          >
            {{ t('recipe.create') }}
          </v-btn>
        </template>
      </v-card-item>
      <v-card-text>
        <p v-if="!recipe" class="text-body-2 text-medium-emphasis" data-test="no-recipe">{{ t('recipe.none') }}</p>
        <template v-else>
          <v-alert v-if="recipe.warnings.length" type="warning" variant="tonal" density="compact" class="mb-4" data-test="recipe-warnings">
            <div v-for="(w, i) in recipe.warnings" :key="i">{{ warningText(w, t, locale) }}</div>
          </v-alert>
          <v-row dense data-test="recipe-summary">
            <v-col v-for="row in summary" :key="row.label" cols="12" sm="6" md="3" class="text-body-2">
              <span class="text-medium-emphasis">{{ row.label }}</span>
              <div class="font-weight-medium text-truncate">{{ row.value }}</div>
            </v-col>
            <v-col cols="12" sm="6" md="3" class="text-body-2">
              <span class="text-medium-emphasis">{{ t('recipe.revision') }}</span>
              <div class="font-weight-medium">
                {{ recipe.revision }} ·
                <HintText :text="relativeTime(recipe.updatedAt, locale)" :hint="new Date(recipe.updatedAt).toLocaleString(locale)" />
              </div>
            </v-col>
          </v-row>
          <div class="text-body-2 text-medium-emphasis mt-3 mb-1">{{ t('recipe.assets') }}</div>
          <v-table density="compact" data-test="recipe-assets">
            <tbody>
              <tr v-for="a in recipe.assets" :key="`${a.architecture} ${a.formats?.join(',') ?? ''} ${a.pattern}`" data-test="recipe-asset">
                <td class="font-weight-medium text-no-wrap" style="width: 12rem">
                  {{ a.architecture }}<span v-if="a.formats?.length" class="text-medium-emphasis"> ({{ a.formats.join(', ') }})</span>
                </td>
                <td><code class="text-body-2">{{ a.pattern }}</code></td>
              </tr>
            </tbody>
          </v-table>
        </template>
      </v-card-text>
    </v-card>

    <RecipeBuilds v-if="recipe" :key="recipe.revision" :source-id="sourceId" @notify="(text, color) => emit('notify', text, color)" />

    <RecipeDialog
      v-if="editable"
      v-model="dialog"
      :source-id="sourceId"
      :recipe="recipe"
      :error="saveError"
      :saving="saving"
      :repository="repository"
      :forge-kind="forgeKind"
      @submit="save"
    />
    <RecipeYamlDialog v-if="recipe" v-model="exporting" mode="export" :recipe="recipe" />
    <ConfirmDialog
      v-model="confirmRemove"
      :title="t('recipe.removeTitle')"
      :message="t('recipe.removeMessage')"
      :confirm-label="t('recipe.remove')"
      :loading="removing"
      @confirm="remove"
    />
  </template>
</template>
