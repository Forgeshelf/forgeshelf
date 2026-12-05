<script setup lang="ts">
import { onBeforeUnmount, ref, watchEffect } from 'vue';
import { useTheme } from 'vuetify';

import { useConfig } from '@/store';
import { resolveTheme } from '@/store/ConfigStore';

const config = useConfig();
const theme = useTheme();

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
  theme.global.name.value = resolveTheme(config.theme, prefersDark.value);
});
</script>

<template>
  <v-app>
    <router-view />
  </v-app>
</template>
