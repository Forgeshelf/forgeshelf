import { describe, expect, it } from 'vitest';

import { resolveTheme } from './ConfigStore';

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
