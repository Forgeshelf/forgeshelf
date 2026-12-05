import { createI18n } from 'vue-i18n';
import { en as vuetifyEn, fr as vuetifyFr } from 'vuetify/locale';

import en from '@/locales/en.json';
import fr from '@/locales/fr.json';

export const LOCALES = ['en', 'fr'] as const;
export type Locale = (typeof LOCALES)[number];

// Singleton composer. main.ts applies the persisted locale once pinia is installed.
export default createI18n({
  legacy: false,
  locale: 'en',
  fallbackLocale: 'en',
  // Vuetify's own strings (tables, pagination, inputs) follow the app language
  // through its vue-i18n adapter (plugins/vuetify.ts).
  messages: {
    en: { ...en, $vuetify: vuetifyEn },
    fr: { ...fr, $vuetify: vuetifyFr },
  },
});

/** Announce the language to the browser and screen readers. */
export function applyDocumentLocale(locale: Locale) {
  document.documentElement.lang = locale;
}
