import { defineStore } from 'pinia';

import type { Locale } from '@/plugins/i18n';

export type ThemePreference = 'light' | 'dark' | 'system';

/** Map the user preference to a Vuetify theme name. */
export function resolveTheme(pref: ThemePreference, prefersDark: boolean): string {
  const dark = pref === 'dark' || (pref === 'system' && prefersDark);
  return dark ? 'forgeshelfDark' : 'forgeshelfLight';
}

/** UI preferences, persisted in localStorage. */
export default defineStore('config', {
  state: () => ({
    locale: 'en' as Locale,
    theme: 'system' as ThemePreference,
  }),
  persist: true,
});
