import 'vuetify/styles';
import '@mdi/font/css/materialdesignicons.css';
import { createVuetify, type ThemeDefinition } from 'vuetify';
import { aliases, mdi } from 'vuetify/iconsets/mdi';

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
