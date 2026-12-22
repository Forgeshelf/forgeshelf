<script setup lang="ts">
import type { ForgeInfo, Recipe, Source, SourceInput } from '@forgeshelf/client';
import { onMounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';

import ConfirmDialog from '@/components/ConfirmDialog.vue';
import HintText from '@/components/HintText.vue';
import SourceDialog from '@/components/SourceDialog.vue';
import { client } from '@/services/client';
import { errorMessage } from '@/services/errors';
import { FORMAT_COLORS } from '@/services/formats';
import { forgeIcon, relativeTime } from '@/services/format';
import { useAuth } from '@/store';

const { t, locale } = useI18n();
const auth = useAuth();

const sources = ref<Source[]>([]);
/** For each source's icon; GitHub's without them. */
const forges = ref<ForgeInfo[]>([]);
const sourceIcon = (s: Source) => forgeIcon(forges.value.find((f) => f.id === s.forgeId)?.kind);
const loading = ref(true);
const loadError = ref<string | null>(null);

const dialog = ref(false);
const editing = ref<Source | null>(null);
const saving = ref(false);
const saveError = ref<string | null>(null);

const toDelete = ref<Source | null>(null);
const confirmOpen = ref(false);
const deleting = ref(false);

const snackbar = ref({ show: false, text: '', color: 'success' });
/** A source created without the recipe picked from the catalog. */
const recipeFailure = ref<{ source: Source; error: string } | null>(null);

function message(e: unknown): string {
  return errorMessage(e, t);
}

function notify(text: string, color = 'success') {
  snackbar.value = { show: true, text, color };
}

async function load() {
  loading.value = true;
  loadError.value = null;
  try {
    sources.value = await client.listSources();
  } catch (e) {
    loadError.value = message(e);
  } finally {
    loading.value = false;
  }
}
onMounted(load);
onMounted(async () => {
  forges.value = await client.listForges().catch(() => []);
});

function openCreate() {
  editing.value = null;
  saveError.value = null;
  dialog.value = true;
}

function openEdit(source: Source) {
  editing.value = source;
  saveError.value = null;
  dialog.value = true;
}

/** Create or save the source; a new one then gets the recipe picked from
 *  the catalog. The source stays when its recipe is refused: say so, and
 *  where to write it. */
async function save(input: SourceInput, recipe: Recipe | null = null) {
  saving.value = true;
  saveError.value = null;
  recipeFailure.value = null;
  const name = `${input.owner}/${input.repo}`;
  try {
    if (editing.value) {
      await client.updateSource(editing.value.id, input);
      notify(t('sources.saved', { name }));
    } else {
      const created = await client.createSource(input);
      if (recipe) {
        try {
          await client.putRecipe(created.id, recipe);
          notify(t('sources.createdWithRecipe', { name, pkg: recipe.packageName }));
        } catch (e) {
          recipeFailure.value = { source: created, error: message(e) };
        }
      } else {
        notify(t('sources.created', { name }));
      }
    }
    dialog.value = false;
    await load();
  } catch (e) {
    saveError.value = message(e);
  } finally {
    saving.value = false;
  }
}

function askDelete(source: Source) {
  toDelete.value = source;
  confirmOpen.value = true;
}

async function confirmDelete() {
  if (!toDelete.value) return;
  deleting.value = true;
  try {
    await client.deleteSource(toDelete.value.id);
    notify(t('sources.deleted', { name: `${toDelete.value.owner}/${toDelete.value.repo}` }));
    confirmOpen.value = false;
    await load();
  } catch (e) {
    notify(message(e), 'error');
  } finally {
    deleting.value = false;
  }
}

async function poll(source: Source) {
  try {
    await client.pollSource(source.id);
    notify(t('sources.pollQueued', { name: `${source.owner}/${source.repo}` }));
  } catch (e) {
    notify(message(e), 'error');
  }
}

const headers = [
  { key: 'repo', title: 'sources.repository' },
  { key: 'formats', title: 'sources.formats' },
  { key: 'lastPolledAt', title: 'sources.lastPoll' },
  { key: 'status', title: 'sources.status' },
  { key: 'actions', title: '', align: 'end' as const, sortable: false },
];
</script>

<template>
  <div class="d-flex align-center mb-6">
    <h1 class="text-h4">{{ t('sources.title') }}</h1>
    <v-spacer />
    <v-btn
      v-if="auth.canMaintainInstance"
      color="accent"
      variant="flat"
      prepend-icon="mdi-plus"
      data-test="add-source"
      @click="openCreate"
    >
      {{ t('sources.add') }}
    </v-btn>
  </div>

  <v-alert v-if="loadError" type="error" variant="tonal" class="mb-4">{{ loadError }}</v-alert>
  <v-alert
    v-if="recipeFailure"
    type="warning"
    variant="tonal"
    closable
    class="mb-4"
    data-test="recipe-failure"
    @click:close="recipeFailure = null"
  >
    {{
      t('sources.recipeFailed', {
        name: `${recipeFailure.source.owner}/${recipeFailure.source.repo}`,
        error: recipeFailure.error,
      })
    }}
    <router-link
      :to="{ name: 'source', params: { id: recipeFailure.source.id } }"
      class="text-accent-text"
      data-test="recipe-failure-open"
    >
      {{ t('sources.recipeFailedOpen') }}
    </router-link>
  </v-alert>

  <v-card variant="outlined">
    <v-data-table
      :headers="headers.map((h) => ({ ...h, title: h.title ? t(h.title) : '' }))"
      :items="sources"
      :loading="loading"
      item-value="id"
      :no-data-text="t('sources.empty')"
      density="comfortable"
      data-test="sources-table"
    >
      <template #[`item.repo`]="{ item }">
        <div class="d-flex align-center">
          <v-icon :icon="sourceIcon(item)" size="small" class="me-2" data-test="source-forge-icon" />
          <router-link
            :to="{ name: 'source', params: { id: item.id } }"
            class="font-weight-medium text-high-emphasis text-decoration-none"
            data-test="source-link"
          >
            {{ item.owner }}/{{ item.repo }}
          </router-link>
          <v-chip v-if="!item.enabled" size="x-small" class="ms-2">{{ t('sources.disabled') }}</v-chip>
          <v-chip v-if="item.private" size="x-small" class="ms-2" prepend-icon="mdi-lock" data-test="source-private">
            {{ t('sources.privateBadge') }}
          </v-chip>
        </div>
      </template>
      <template #[`item.formats`]="{ item }">
        <v-chip
          v-for="f in item.formats"
          :key="f"
          size="small"
          variant="tonal"
          :color="FORMAT_COLORS[f]"
          class="me-1"
        >
          {{ f }}
        </v-chip>
      </template>
      <template #[`item.lastPolledAt`]="{ item }">
        <HintText
          v-if="item.lastPolledAt"
          :text="relativeTime(item.lastPolledAt, locale)"
          :hint="new Date(item.lastPolledAt).toLocaleString(locale)"
        />
        <span v-else class="text-medium-emphasis">{{ t('sources.never') }}</span>
      </template>
      <template #[`item.status`]="{ item }">
        <v-tooltip v-if="item.lastError" :text="item.lastError" location="top">
          <template #activator="{ props }">
            <!-- Focusable: keyboard users reach the error too. -->
            <v-chip v-bind="props" size="small" color="error" prepend-icon="mdi-alert-circle" tabindex="0">
              {{ t('sources.statusError') }}
            </v-chip>
          </template>
        </v-tooltip>
        <v-chip v-else-if="item.lastPolledAt" size="small" color="success" prepend-icon="mdi-check-circle">
          {{ t('sources.statusOk') }}
        </v-chip>
        <v-chip v-else size="small" prepend-icon="mdi-timer-sand">{{ t('sources.statusPending') }}</v-chip>
      </template>
      <template #[`item.actions`]="{ item }">
        <template v-if="auth.canMaintainSource(item.id)">
        <v-btn
          icon="mdi-sync"
          size="small"
          variant="text"
          :aria-label="t('sources.pollNow')"
          :disabled="!item.enabled"
          data-test="poll-source"
          @click="poll(item)"
        />
        <v-btn
          icon="mdi-pencil"
          size="small"
          variant="text"
          :aria-label="t('sources.edit')"
          data-test="edit-source"
          @click="openEdit(item)"
        />
        <v-btn
          icon="mdi-delete"
          size="small"
          variant="text"
          color="error"
          :aria-label="t('common.delete')"
          data-test="delete-source"
          @click="askDelete(item)"
        />
        </template>
      </template>
    </v-data-table>
  </v-card>

  <SourceDialog
    v-model="dialog"
    :source="editing"
    :error="saveError"
    :saving="saving"
    :catalog="auth.canWriteRecipes"
    :lock-repository="!auth.canMaintainInstance"
    @submit="save"
  />
  <ConfirmDialog
    v-model="confirmOpen"
    :title="t('sources.deleteTitle')"
    :message="t('sources.deleteMessage', { name: toDelete ? `${toDelete.owner}/${toDelete.repo}` : '' })"
    :confirm-label="t('common.delete')"
    :loading="deleting"
    @confirm="confirmDelete"
  />
  <v-snackbar v-model="snackbar.show" :color="snackbar.color" timeout="4000" data-test="snackbar">
    {{ snackbar.text }}
  </v-snackbar>
</template>
