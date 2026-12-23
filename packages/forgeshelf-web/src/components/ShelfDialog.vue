<script setup lang="ts">
import type { Shelf, ShelfInput, Source } from '@forgeshelf/client';
import { computed, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';

import { SHELF_PACKAGE_FORMAT } from '@/services/formats';

const props = defineProps<{
  /** Repository being edited; null to create one. */
  shelf: Shelf | null;
  sources: Source[];
  error: string | null;
  saving: boolean;
}>();
const open = defineModel<boolean>({ required: true });
const emit = defineEmits<{ submit: [input: ShelfInput] }>();
const { t } = useI18n();

const FORMATS: Shelf['format'][] = ['apt', 'rpm', 'fdroid', 'alpine', 'arch', 'appimage'];
// `gh-` is kept for the repositories of the sources.
const SLUG = /^(?!gh-)[a-z][a-z0-9-]{0,31}$/;

const format = ref<Shelf['format']>('apt');
const slug = ref('');
const name = ref('');
const visibility = ref<Shelf['visibility']>('public');
const autoInclude = ref(true);
const sourceIds = ref<string[]>([]);

watch(
  open,
  (isOpen) => {
    if (!isOpen) return;
    const s = props.shelf;
    format.value = s?.format ?? 'apt';
    slug.value = s?.slug ?? '';
    name.value = s?.name ?? '';
    visibility.value = s?.visibility ?? 'public';
    autoInclude.value = s?.autoInclude ?? false;
    sourceIds.value = s && !s.autoInclude ? s.sources.map((x) => x.id) : [];
  },
  { immediate: true }
);

/** Sources that publish the repository's package format. */
const candidates = computed(() =>
  props.sources
    .filter((s) => s.formats.includes(SHELF_PACKAGE_FORMAT[format.value]))
    .map((s) => ({ value: s.id, title: `${s.owner}/${s.repo}` }))
);

const valid = computed(
  () =>
    name.value.trim().length > 0 &&
    (props.shelf !== null || SLUG.test(slug.value.trim())) &&
    (autoInclude.value || sourceIds.value.length > 0)
);

function submit() {
  const input: ShelfInput = {
    name: name.value.trim(),
    visibility: visibility.value,
    autoInclude: autoInclude.value,
    sourceIds: autoInclude.value ? [] : sourceIds.value,
  };
  if (!props.shelf) {
    input.format = format.value;
    input.slug = slug.value.trim();
  }
  emit('submit', input);
}
</script>

<template>
  <v-dialog v-model="open" max-width="560" scrollable>
    <v-card :title="shelf ? t('shelves.edit', { name: shelf.name }) : t('shelves.create')">
      <v-card-text class="pt-4">
        <v-form id="shelf-form" @submit.prevent="valid ? submit() : undefined">
          <v-alert v-if="error" type="error" variant="tonal" class="mb-4" data-test="shelf-error">{{ error }}</v-alert>
          <template v-if="!shelf">
            <v-btn-toggle v-model="format" mandatory variant="outlined" density="compact" divided class="mb-4" :aria-label="t('shelves.format')">
              <v-btn v-for="f in FORMATS" :key="f" :value="f" :data-test="`shelf-format-${f}`">{{ f }}</v-btn>
            </v-btn-toggle>
            <v-text-field
              v-model="slug"
              :label="t('shelves.slug')"
              :hint="t('shelves.slugHint', { slug: slug || 'team' })"
              persistent-hint
              maxlength="32"
              autofocus
              data-test="shelf-slug"
              class="mb-4"
            />
          </template>
          <v-text-field v-model="name" :label="t('shelves.name')" maxlength="100" data-test="shelf-name" class="mb-2" />
          <v-select
            v-model="visibility"
            :items="[
              { value: 'public', title: t('repositories.visibility.public') },
              { value: 'private', title: t('repositories.visibility.private') },
            ]"
            :label="t('shelves.visibility')"
            class="mb-2"
          />
          <v-switch v-model="autoInclude" :label="t('shelves.autoInclude')" color="accent" inset hide-details data-test="shelf-auto" />
          <v-autocomplete
            v-if="!autoInclude"
            v-model="sourceIds"
            :items="candidates"
            :label="t('shelves.sources')"
            :hint="t('shelves.sourcesHint')"
            persistent-hint
            multiple
            chips
            closable-chips
            class="mt-2"
            data-test="shelf-sources"
          />
        </v-form>
      </v-card-text>
      <v-card-actions>
        <v-spacer />
        <v-btn variant="text" @click="open = false">{{ t('common.cancel') }}</v-btn>
        <v-btn type="submit" form="shelf-form" color="accent" variant="flat" :disabled="!valid" :loading="saving" data-test="save-shelf">
          {{ shelf ? t('common.save') : t('shelves.create') }}
        </v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>
</template>
