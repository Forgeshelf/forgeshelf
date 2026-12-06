<script setup lang="ts">
import { computed, ref } from 'vue';
import { useI18n } from 'vue-i18n';
import { useRouter } from 'vue-router';
import { useDisplay } from 'vuetify';

import AppLogo from '@/components/AppLogo.vue';
import { applyDocumentLocale, LOCALES, type Locale } from '@/plugins/i18n';
import { useAuth, useConfig } from '@/store';
import type { ThemePreference } from '@/store/ConfigStore';

const { t, locale } = useI18n();
const auth = useAuth();
const config = useConfig();
const router = useRouter();
const { mdAndUp } = useDisplay();
const drawer = ref(mdAndUp.value);

/** Navigation. Each feature adds its entry with its page; `visible` hides
 *  pages the user has no use for. */
const allNav = [
  { to: { name: 'home' }, icon: 'mdi-view-dashboard', label: 'nav.home', exact: true },
  // Not exact: stays highlighted on the detail pages below /sources.
  { to: { name: 'sources' }, icon: 'mdi-source-repository', label: 'nav.sources', exact: false },
  { to: { name: 'repositories' }, icon: 'mdi-bookshelf', label: 'nav.repositories', exact: true },
  {
    to: { name: 'tokens' },
    icon: 'mdi-key-chain-variant',
    label: 'nav.tokens',
    exact: true,
    visible: () => auth.canMaintainInstance,
  },
];
const nav = computed(() => allNav.filter((item) => !('visible' in item) || item.visible?.()));

const themes: { value: ThemePreference; icon: string; label: string }[] = [
  { value: 'light', icon: 'mdi-white-balance-sunny', label: 'settings.themeLight' },
  { value: 'dark', icon: 'mdi-weather-night', label: 'settings.themeDark' },
  { value: 'system', icon: 'mdi-theme-light-dark', label: 'settings.themeSystem' },
];

function setLocale(value: Locale) {
  config.locale = value;
  locale.value = value;
  applyDocumentLocale(value);
}

async function logout() {
  await auth.logout();
  await router.push({ name: 'login' });
}
</script>

<template>
  <v-app-bar color="toolbar" density="comfortable" flat>
    <v-app-bar-nav-icon :aria-label="t('nav.menu')" @click="drawer = !drawer" />
    <v-app-bar-title>
      <div class="d-flex align-center">
        <AppLogo :size="30" outlined class="me-3" />
        {{ t('app.name') }}
      </div>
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

    <v-menu>
      <template #activator="{ props }">
        <v-btn v-bind="props" icon="mdi-account-circle" :aria-label="t('user.menu')" data-test="user-menu" />
      </template>
      <v-list density="compact" min-width="220">
        <v-list-item
          :title="auth.user?.displayName"
          :subtitle="auth.isAdmin ? t('user.roleAdmin') : t('user.roleUser')"
          prepend-icon="mdi-account"
          data-test="user-name"
        />
        <v-divider />
        <v-list-item prepend-icon="mdi-logout" :title="t('user.logout')" @click="logout" />
      </v-list>
    </v-menu>
  </v-app-bar>

  <v-navigation-drawer v-model="drawer">
    <v-list nav density="comfortable">
      <v-list-item
        v-for="item in nav"
        :key="item.label"
        :to="item.to"
        :prepend-icon="item.icon"
        :title="t(item.label)"
        color="accent-text"
        :exact="item.exact"
      />
    </v-list>
  </v-navigation-drawer>

  <v-main>
    <v-container class="py-8" max-width="1200">
      <router-view />
    </v-container>
  </v-main>
</template>
