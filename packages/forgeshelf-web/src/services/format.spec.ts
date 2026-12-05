import { describe, expect, it } from 'vitest';

import { parseRepository, relativeTime } from '@/services/format';

describe('parseRepository', () => {
  it.each([
    ['sharkdp/bat', 'sharkdp', 'bat'],
    [' https://github.com/sharkdp/bat/ ', 'sharkdp', 'bat'],
    ['https://github.com/neovim/neovim.git', 'neovim', 'neovim'],
    ['git@github.com:cli/cli.git', 'cli', 'cli'],
  ])('reads %j', (input, owner, repo) => {
    expect(parseRepository(input)).toEqual({ owner, repo });
  });

  it.each(['bat', 'a/b/c', 'https://gitlab.com/a/b', '../etc/passwd', ''])('rejects %j', (input) => {
    expect(parseRepository(input)).toBeNull();
  });
});

describe('relativeTime', () => {
  const now = new Date('2026-12-08T20:00:00Z');
  it('picks the largest fitting unit', () => {
    expect(relativeTime('2026-12-08T19:57:00Z', 'en', now)).toBe('3 minutes ago');
    expect(relativeTime('2026-12-07T20:00:00Z', 'en', now)).toBe('yesterday');
    expect(relativeTime('2026-12-08T19:59:50Z', 'fr', now)).toBe('il y a 10 secondes');
  });
});
