import type { ThemeDefinition } from 'vuetify';

// Steel greys with a sky-blue accent.
export const forgeshelfLight: ThemeDefinition = {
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
    // Status colours are also used as text on their own 12% tint (tonal
    // chips): each stays above 4.5:1 there, on white and on the background.
    info: '#4F46E5',
    success: '#166534',
    warning: '#92400E',
    error: '#B91C1C',
    // App bar and code snippets (install instructions use `snippet`).
    toolbar: '#1F2933',
    snippet: '#1F2933',
    'on-snippet': '#E4E7EB',
  },
};

export const forgeshelfDark: ThemeDefinition = {
  dark: true,
  colors: {
    background: '#12181F',
    surface: '#1F2933',
    primary: '#F5F7FA',
    secondary: '#9AA5B1',
    accent: '#38BDF8',
    'on-accent': '#0B1015', // white on sky blue is ~2:1, too low
    'accent-text': '#38BDF8', // 8:1 on the dark surface
    // Same rule on the dark surface: lighter red and indigo than the
    // light theme's, which would fall under 4.5:1.
    info: '#A5B4FC',
    success: '#22C55E',
    warning: '#F7C948',
    error: '#FCA5A5',
    toolbar: '#1F2933',
    snippet: '#0B1015',
    'on-snippet': '#E4E7EB',
  },
};
