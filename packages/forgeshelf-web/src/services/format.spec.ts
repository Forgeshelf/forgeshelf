import { describe, expect, it } from 'vitest';

import { forgeIcon, formatBytes, parseRepository, relativeTime, safeHref } from '@/services/format';

describe('parseRepository', () => {
  it.each([
    [' https://github.com/sharkdp/bat/ ', 'sharkdp', 'bat', 'github.com'],
    ['https://www.github.com/neovim/neovim.git', 'neovim', 'neovim', 'github.com'],
    ['git@github.com:cli/cli.git', 'cli', 'cli', 'github.com'],
    ['https://codeberg.org/forgejo/forgejo', 'forgejo', 'forgejo', 'codeberg.org'],
    ['https://gitlab.com/group/sub/tool/-/releases', 'group/sub', 'tool', 'gitlab.com'],
    ['codeberg.org/forgejo/forgejo', 'forgejo', 'forgejo', 'codeberg.org'],
    ['git.example.org:3000/acme/tool', 'acme', 'tool', 'git.example.org:3000'],
  ])('reads %j', (input, owner, repo, host) => {
    expect(parseRepository(input)).toEqual({ owner, repo, host });
  });

  it('reads owner/repo without a host', () => {
    expect(parseRepository('sharkdp/bat')).toEqual({ owner: 'sharkdp', repo: 'bat' });
  });

  it.each(['bat', 'a//b', 'https://gitlab.com/a', '../etc/passwd', 'a/../b', ''])('rejects %j', (input) => {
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

describe('formatBytes', () => {
  it('uses binary units and the locale separator', () => {
    expect(formatBytes(512, 'en')).toBe('512 B');
    expect(formatBytes(1536, 'en')).toBe('1.5 KiB');
    expect(formatBytes(5_000_000_000, 'en')).toBe('4.7 GiB');
    expect(formatBytes(1536, 'fr')).toBe('1,5 KiB');
    expect(formatBytes(150 * 1024 * 1024, 'en')).toBe('150 MiB');
  });
});

describe('safeHref', () => {
  it('keeps http(s) addresses only', () => {
    expect(safeHref('https://github.com/o/r/releases/download/v1/a.deb')).toBe(
      'https://github.com/o/r/releases/download/v1/a.deb'
    );
    expect(safeHref('http://forge.lan/a.rpm')).toBe('http://forge.lan/a.rpm');
    for (const bad of ['javascript:alert(1)', 'JavaScript:alert(1)', 'data:text/html,x', '/relative', '', null, undefined]) {
      expect(safeHref(bad)).toBeUndefined();
    }
  });
});

describe('forgeIcon', () => {
  it.each([
    ['github', 'mdi-github'],
    ['gitlab', 'mdi-gitlab'],
    ['forgejo', 'mdi-git'],
    [undefined, 'mdi-github'],
  ])('shows %j as %s', (kind, icon) => {
    expect(forgeIcon(kind)).toBe(icon);
  });
});
