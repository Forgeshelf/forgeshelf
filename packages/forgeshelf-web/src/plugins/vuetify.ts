import 'vuetify/styles';
import '@mdi/font/css/materialdesignicons.css';
import { useI18n } from 'vue-i18n';
import { createVuetify } from 'vuetify';
import { aliases, mdi } from 'vuetify/iconsets/mdi';
import { createVueI18nAdapter } from 'vuetify/locale/adapters/vue-i18n';

import i18n from '@/plugins/i18n';

import { forgeshelfDark, forgeshelfLight } from '@/plugins/theme';

export default createVuetify({
  locale: { adapter: createVueI18nAdapter({ i18n, useI18n }) },
  icons: {
    defaultSet: 'mdi',
    aliases,
    sets: { mdi },
  },
  theme: {
    defaultTheme: 'forgeshelfLight',
    themes: { forgeshelfLight, forgeshelfDark },
  },
});
