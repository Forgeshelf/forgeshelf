import { defineStore } from 'pinia';

import { LOCALES, type Locale } from '@/plugins/i18n';

export type ThemePreference = 'light' | 'dark' | 'system';
/** A language, or `auto`: the browser's. */
export type LocalePreference = Locale | 'auto';

/** The browser's first language the UI speaks (`fr-CA` gives `fr`), else
 *  English. */
export function browserLocale(languages: readonly string[]): Locale {
  for (const tag of languages) {
    const primary = tag.toLowerCase().split('-')[0];
    const match = LOCALES.find((l) => l === primary);
    if (match) return match;
  }
  return 'en';
}

export function resolveLocale(pref: LocalePreference, languages: readonly string[]): Locale {
  return pref === 'auto' ? browserLocale(languages) : pref;
}

/** Map the user preference to a Vuetify theme name. */
export function resolveTheme(pref: ThemePreference, prefersDark: boolean): string {
  const dark = pref === 'dark' || (pref === 'system' && prefersDark);
  return dark ? 'forgeshelfDark' : 'forgeshelfLight';
}

/** UI preferences, persisted in localStorage. */
export default defineStore('config', {
  state: () => ({
    // The browser's language until the user picks one.
    locale: 'auto' as LocalePreference,
    theme: 'system' as ThemePreference,
  }),
  persist: true,
});
