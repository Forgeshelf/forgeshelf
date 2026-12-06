import { describe, expect, it } from 'vitest';

import { fdroidAddUrl, fdroidRepoUrl, qrSvg } from '@/services/fdroid';

describe('F-Droid addresses', () => {
  it('follow the shelf and the channel', () => {
    expect(fdroidRepoUrl('https://pkg.example', 'default', 'stable')).toBe('https://pkg.example/fdroid/repo');
    expect(fdroidRepoUrl('https://pkg.example', 'default', 'prerelease')).toBe(
      'https://pkg.example/fdroid/prerelease/repo'
    );
    expect(fdroidRepoUrl('https://pkg.example', 'team', 'stable')).toBe('https://pkg.example/s/team/fdroid/repo');
  });

  it('carry the fingerprint, and the token as credentials', () => {
    const repo = 'https://pkg.example/fdroid/repo';
    expect(fdroidAddUrl(repo, 'ab12')).toBe('https://pkg.example/fdroid/repo?fingerprint=AB12');
    expect(fdroidAddUrl(repo, 'ab12', '<TOKEN>')).toBe(
      'https://token:<TOKEN>@pkg.example/fdroid/repo?fingerprint=AB12'
    );
  });

  it('render a QR code as SVG', () => {
    expect(qrSvg('https://pkg.example/fdroid/repo')).toMatch(/^<svg[\s\S]*<\/svg>$/);
  });
});
