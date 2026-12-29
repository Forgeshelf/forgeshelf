import { describe, expect, it } from 'vitest';

import i18n from '@/plugins/i18n';
import { warningText } from '@/services/recipe';

function text(warning: Parameters<typeof warningText>[0], locale: 'en' | 'fr' = 'en'): string {
  i18n.global.locale.value = locale;
  try {
    return warningText(warning, i18n.global.t, locale);
  } finally {
    i18n.global.locale.value = 'en';
  }
}

describe('warningText', () => {
  it('explains a package name the distributions ship', () => {
    expect(text({ code: 'distributionPackage', name: 'curl' })).toBe(
      'Debian, Ubuntu or Fedora ship a package named curl: installing this one replaces theirs, and an upgrade of theirs may replace it back.'
    );
    expect(text({ code: 'distributionPackage', name: 'curl' }, 'fr')).toContain('un paquet nommé curl');
  });

  it('explains checks not bound to the tag', () => {
    expect(text({ code: 'checksNotBoundToTag' })).toContain("do not tie the files to the release's tag");
    expect(text({ code: 'checksNotBoundToTag' }, 'fr')).toContain('refs/tags/{tag}');
  });

  it.each([
    [['acme/a'], 0, 'acme/a also publishes a package named tool'],
    [['acme/a', 'acme/b'], 0, 'acme/a and acme/b also publish a package named tool'],
    [['acme/a'], 1, 'acme/a and another source also publish a package named tool'],
    [['acme/a'], 2, 'acme/a and 2 other sources also publish a package named tool'],
    [[], 1, 'Another source also publishes a package named tool'],
    [[], 2, '2 other sources also publish a package named tool'],
  ])('names the other sources %j and counts %i hidden ones', (sources, hidden, expected) => {
    const message = text({ code: 'otherSources', name: 'tool', sources, hidden });
    expect(message).toBe(`${expected}: clients get whichever has the higher version.`);
  });

  it.each([
    [['acme/a'], 0, 'acme/a publie aussi un paquet nommé tool'],
    [['acme/a', 'acme/b'], 0, 'acme/a et acme/b publient aussi un paquet nommé tool'],
    [['acme/a'], 1, 'acme/a et une autre source publient aussi un paquet nommé tool'],
    [['acme/a'], 3, 'acme/a et 3 autres sources publient aussi un paquet nommé tool'],
    [[], 1, 'Une autre source publie aussi un paquet nommé tool'],
    [[], 2, '2 autres sources publient aussi un paquet nommé tool'],
  ])('says it in French for %j and %i hidden', (sources, hidden, expected) => {
    expect(text({ code: 'otherSources', name: 'tool', sources, hidden }, 'fr')).toContain(expected);
  });
});
