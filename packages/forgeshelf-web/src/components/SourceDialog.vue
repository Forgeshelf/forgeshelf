<script setup lang="ts">
import type { PackageFormat, Source, SourceInput } from '@forgeshelf/client';
import { computed, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';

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
            class="mb-4"
            data-test="repository"
          />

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
