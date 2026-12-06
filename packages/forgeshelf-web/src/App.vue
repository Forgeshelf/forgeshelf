<script setup lang="ts">
import { onBeforeUnmount, ref, watchEffect } from 'vue';
import { useI18n } from 'vue-i18n';
import { useTheme } from 'vuetify';

import { applyDocumentLocale } from '@/plugins/i18n';
import { useConfig } from '@/store';
import { resolveLocale, resolveTheme } from '@/store/ConfigStore';

const config = useConfig();
const theme = useTheme();
const { locale } = useI18n({ useScope: 'global' });

// Language: the chosen one, or the browser's (followed when it changes).
const browserLanguages = ref<readonly string[]>(navigator.languages ?? [navigator.language]);
function syncLanguages() {
  browserLanguages.value = navigator.languages ?? [navigator.language];
}
window.addEventListener('languagechange', syncLanguages);
onBeforeUnmount(() => window.removeEventListener('languagechange', syncLanguages));
watchEffect(() => {
  const resolved = resolveLocale(config.locale, browserLanguages.value);
  locale.value = resolved;
  applyDocumentLocale(resolved);
});

// Follow the OS colour scheme while the preference is "system".
const prefersDark = ref(false);
let mediaQuery: MediaQueryList | null = null;
function syncPrefersDark(e: MediaQueryListEvent | MediaQueryList) {
  prefersDark.value = e.matches;
}
if (typeof window !== 'undefined' && typeof window.matchMedia === 'function') {
  mediaQuery = window.matchMedia('(prefers-color-scheme: dark)');
  prefersDark.value = mediaQuery.matches;
  mediaQuery.addEventListener('change', syncPrefersDark);
}
onBeforeUnmount(() => mediaQuery?.removeEventListener('change', syncPrefersDark));

watchEffect(() => {
  theme.change(resolveTheme(config.theme, prefersDark.value));
});
</script>

<template>
  <v-app>
    <router-view />
  </v-app>
</template>
