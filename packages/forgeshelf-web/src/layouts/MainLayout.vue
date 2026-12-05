<script setup lang="ts">
import { useI18n } from 'vue-i18n';

import { LOCALES, type Locale } from '@/plugins/i18n';
import { useConfig } from '@/store';
import type { ThemePreference } from '@/store/ConfigStore';

const { t, locale } = useI18n();
const config = useConfig();

const themes: { value: ThemePreference; icon: string; label: string }[] = [
  { value: 'light', icon: 'mdi-white-balance-sunny', label: 'settings.themeLight' },
  { value: 'dark', icon: 'mdi-weather-night', label: 'settings.themeDark' },
  { value: 'system', icon: 'mdi-theme-light-dark', label: 'settings.themeSystem' },
];

function setLocale(value: Locale) {
  config.locale = value;
  locale.value = value;
}
</script>

<template>
  <v-app-bar color="toolbar" density="comfortable" flat>
    <v-app-bar-title>
      <v-icon icon="mdi-bookshelf" class="me-2" />
      {{ t('app.name') }}
    </v-app-bar-title>

    <v-menu>
      <template #activator="{ props }">
        <v-btn v-bind="props" icon="mdi-translate" :aria-label="t('settings.language')" />
      </template>
      <v-list density="compact">
        <v-list-item
          v-for="code in LOCALES"
          :key="code"
          :active="config.locale === code"
          :title="code.toUpperCase()"
          @click="setLocale(code)"
        />
      </v-list>
    </v-menu>

    <v-menu>
      <template #activator="{ props }">
        <v-btn v-bind="props" icon="mdi-palette" :aria-label="t('settings.theme')" />
      </template>
      <v-list density="compact">
        <v-list-item
          v-for="item in themes"
          :key="item.value"
          :active="config.theme === item.value"
          :prepend-icon="item.icon"
          :title="t(item.label)"
          @click="config.theme = item.value"
        />
      </v-list>
    </v-menu>
  </v-app-bar>

  <v-main>
    <v-container class="py-8" max-width="1100">
      <router-view />
    </v-container>
  </v-main>
</template>
