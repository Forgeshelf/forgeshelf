import { describe, expect, it } from 'vitest';

import { browserLocale, resolveLocale, resolveTheme } from './ConfigStore';

describe('resolveTheme', () => {
  it('honours an explicit preference', () => {
    expect(resolveTheme('light', true)).toBe('forgeshelfLight');
    expect(resolveTheme('dark', false)).toBe('forgeshelfDark');
  });

  it('follows the OS for "system"', () => {
    expect(resolveTheme('system', true)).toBe('forgeshelfDark');
    expect(resolveTheme('system', false)).toBe('forgeshelfLight');
  });
});

describe('resolveLocale', () => {
  it('follows the browser by default, with region variants and a fallback', () => {
    expect(browserLocale(['fr-CA', 'en-US'])).toBe('fr');
    expect(browserLocale(['de-DE', 'en-GB'])).toBe('en');
    expect(browserLocale(['de-DE', 'ja'])).toBe('en');
    expect(browserLocale([])).toBe('en');
  });

  it('honours an explicit choice', () => {
    expect(resolveLocale('en', ['fr-FR'])).toBe('en');
    expect(resolveLocale('auto', ['fr-FR'])).toBe('fr');
  });
});
