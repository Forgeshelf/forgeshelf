<script setup lang="ts">
import { computed } from 'vue';
import { useI18n } from 'vue-i18n';

import { useConfig } from '@/store';
import { browserLocale, type LocalePreference, type ThemePreference } from '@/store/ConfigStore';

const { t } = useI18n();
const config = useConfig();

/** Each language in its own name: findable whatever the current one. */
const LANGUAGE_NAMES = { en: 'English', fr: 'Français' } as const;

const detected = computed(() => LANGUAGE_NAMES[browserLocale(navigator.languages ?? [navigator.language])]);

const languages = computed<{ value: LocalePreference; label: string }[]>(() => [
  { value: 'auto', label: t('settings.languageAuto', { language: detected.value }) },
  { value: 'fr', label: LANGUAGE_NAMES.fr },
  { value: 'en', label: LANGUAGE_NAMES.en },
]);

const themes: { value: ThemePreference; icon: string; label: string }[] = [
  { value: 'system', icon: 'mdi-theme-light-dark', label: 'settings.themeSystem' },
  { value: 'light', icon: 'mdi-white-balance-sunny', label: 'settings.themeLight' },
  { value: 'dark', icon: 'mdi-weather-night', label: 'settings.themeDark' },
];
</script>

<template>
  <h1 class="text-h4 mb-2">{{ t('settings.title') }}</h1>
  <p class="text-medium-emphasis mb-6">{{ t('settings.intro') }}</p>

  <v-row>
    <v-col cols="12" md="6">
      <v-card variant="outlined" height="100%">
        <v-card-item prepend-icon="mdi-translate" :title="t('settings.language')" />
        <v-card-text>
          <v-radio-group v-model="config.locale" :aria-label="t('settings.language')" hide-details data-test="language">
            <v-radio
              v-for="l in languages"
              :key="l.value"
              :value="l.value"
              :label="l.label"
              :lang="l.value === 'auto' ? undefined : l.value"
              color="accent-text"
              :data-test="`language-${l.value}`"
            />
          </v-radio-group>
        </v-card-text>
      </v-card>
    </v-col>
    <v-col cols="12" md="6">
      <v-card variant="outlined" height="100%">
        <v-card-item prepend-icon="mdi-palette" :title="t('settings.theme')" />
        <v-card-text>
          <v-radio-group v-model="config.theme" :aria-label="t('settings.theme')" hide-details data-test="theme">
            <v-radio
              v-for="item in themes"
              :key="item.value"
              :value="item.value"
              color="accent-text"
              :data-test="`theme-${item.value}`"
            >
              <template #label>
                <v-icon :icon="item.icon" size="small" class="me-2" />{{ t(item.label) }}
              </template>
            </v-radio>
          </v-radio-group>
        </v-card-text>
      </v-card>
    </v-col>
  </v-row>
</template>
