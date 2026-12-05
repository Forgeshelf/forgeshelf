import 'vuetify/styles';
import '@mdi/font/css/materialdesignicons.css';
import { useI18n } from 'vue-i18n';
import { createVuetify, type ThemeDefinition } from 'vuetify';
import { aliases, mdi } from 'vuetify/iconsets/mdi';
import { createVueI18nAdapter } from 'vuetify/locale/adapters/vue-i18n';

import i18n from '@/plugins/i18n';

// Steel greys with a sky-blue accent.
const forgeshelfLight: ThemeDefinition = {
  dark: false,
  colors: {
    background: '#F5F7FA',
    surface: '#FFFFFF',
    primary: '#1F2933',
    secondary: '#52606D',
    accent: '#38BDF8',
    'on-accent': '#0B1015', // white on sky blue is ~2:1, too low
    // The accent as text or icon colour (active navigation, selected chips): sky
    // blue on white is ~2:1, sky-700 reaches 5.9:1.
    'accent-text': '#0369A1',
    info: '#4F46E5',
    success: '#16A34A',
    warning: '#D97706',
    error: '#DC2626',
    // App bar and code snippets (install instructions use `snippet`).
    toolbar: '#1F2933',
    snippet: '#1F2933',
    'on-snippet': '#E4E7EB',
  },
};

const forgeshelfDark: ThemeDefinition = {
  dark: true,
  colors: {
    background: '#12181F',
    surface: '#1F2933',
    primary: '#F5F7FA',
    secondary: '#9AA5B1',
    accent: '#38BDF8',
    'on-accent': '#0B1015', // white on sky blue is ~2:1, too low
    'accent-text': '#38BDF8', // 8:1 on the dark surface
    info: '#818CF8',
    success: '#22C55E',
    warning: '#F7C948',
    error: '#EF4444',
    toolbar: '#1F2933',
    snippet: '#0B1015',
    'on-snippet': '#E4E7EB',
  },
};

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
