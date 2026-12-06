import { describe, expect, it } from 'vitest';

import { forgeshelfDark, forgeshelfLight } from '@/plugins/theme';

function luminance(hex: string): number {
  const [r, g, b] = [1, 3, 5].map((i) => {
    const c = parseInt(hex.slice(i, i + 2), 16) / 255;
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(a: string, b: string): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
}

/** `fg` at `alpha` over `bg`: the background of a tonal chip. */
function tint(fg: string, bg: string, alpha: number): string {
  const channel = (hex: string, i: number) => parseInt(hex.slice(i, i + 2), 16);
  return `#${[1, 3, 5]
    .map((i) => Math.round(alpha * channel(fg, i) + (1 - alpha) * channel(bg, i)))
    .map((v) => v.toString(16).padStart(2, '0'))
    .join('')}`;
}

// Colours used as text or icons: on the page and on their own tonal tint.
const TEXT_COLOURS = ['success', 'warning', 'error', 'info', 'accent-text'];

describe.each([
  ['light', forgeshelfLight],
  ['dark', forgeshelfDark],
])('%s theme', (_, theme) => {
  const colors = theme.colors as Record<string, string>;

  it.each(TEXT_COLOURS)('%s stays readable as text (WCAG AA, 4.5:1)', (name) => {
    for (const bg of [colors.surface, colors.background]) {
      expect(contrast(colors[name], bg)).toBeGreaterThanOrEqual(4.5);
      expect(contrast(colors[name], tint(colors[name], bg, 0.12))).toBeGreaterThanOrEqual(4.5);
    }
  });
});
