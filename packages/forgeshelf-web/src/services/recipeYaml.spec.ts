import type { Recipe, RecipeView } from '@forgeshelf/client';
import { describe, expect, it } from 'vitest';

import { MAX_YAML_LENGTH, RecipeYamlError, recipeFileName, recipeFromYaml, recipeToYaml } from '@/services/recipeYaml';

const PEM = '-----BEGIN PUBLIC KEY-----\nMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE\n-----END PUBLIC KEY-----';

const full: Recipe = {
  packageName: 'tool',
  description: 'A tool\n\nLonger text.',
  license: 'MIT',
  homepage: 'https://example.org',
  maintainer: 'Jane <jane@example.org>',
  binaryName: 'toolctl',
  binaryPath: 'tool-*/tool',
  assets: [
    { pattern: 'linux_amd64\\.tar\\.gz$', architecture: 'amd64' },
    { pattern: 'linux_amd64_musl\\.tar\\.gz$', architecture: 'amd64', formats: ['alpine', 'arch'] },
  ],
  depends: ['libc6'],
  conflicts: ['tool-legacy'],
  rpmRequires: ['glibc >= 2.30'],
  rpmConflicts: ['tool-legacy'],
  archDepends: ['glibc'],
  archConflicts: ['tool-git'],
  alpineDepends: ['musl >= 1.2'],
  alpineConflicts: ['tool-edge'],
  verify: { checksums: '^SHA256SUMS$', minisignKey: `RW${'Q'.repeat(54)}`, cosignKey: PEM },
  user: { name: 'tool', home: '/var/lib/tool' },
  service: { arguments: ['serve', '--yes'], restart: 'always', enable: true, restartOnUpgrade: false },
  directories: [{ path: '/var/lib/tool', mode: '0750' }],
  files: [{ source: 'LICENSE', destination: '/usr/share/licenses/tool/LICENSE', mode: '0644', config: false }],
};

/** The error `recipeFromYaml` throws for `text`. */
function failure(text: string): RecipeYamlError {
  try {
    recipeFromYaml(text);
  } catch (e) {
    if (e instanceof RecipeYamlError) return e;
    throw e;
  }
  throw new Error('no error');
}

describe('recipe YAML', () => {
  it('round-trips every field of a recipe', () => {
    expect(recipeFromYaml(recipeToYaml(full))).toEqual(full);
  });

  it('double quotes strings, keeps modes strings and writes a PEM key as a block', () => {
    const yaml = recipeToYaml(full);
    expect(yaml).toContain('packageName: "tool"');
    expect(yaml).toContain('mode: "0750"');
    expect(yaml).toContain('enable: true');
    expect(yaml).toMatch(/cosignKey: \|-?\n {4}-----BEGIN PUBLIC KEY-----\n/);
  });

  it('exports only the keys of a recipe, nothing empty', () => {
    const view: RecipeView = {
      packageName: 'tool',
      assets: [{ pattern: 'amd64', architecture: 'amd64' }],
      depends: [],
      description: null,
      revision: 3,
      updatedAt: '2026-12-14T00:00:00Z',
      editable: true,
      warnings: [{ code: 'distributionPackage', name: 'tool' }],
    };
    expect(recipeToYaml(view)).toBe('packageName: "tool"\nassets:\n  - pattern: "amd64"\n    architecture: "amd64"\n');
  });

  it('writes the formats of a scoped pattern, and no empty ones', () => {
    const yaml = recipeToYaml({
      packageName: 'tool',
      assets: [
        { pattern: 'gnu', architecture: 'amd64', formats: [] },
        { pattern: 'musl', architecture: 'amd64', formats: ['alpine'] },
      ],
    });
    expect(yaml).toBe(
      'packageName: "tool"\nassets:\n  - pattern: "gnu"\n    architecture: "amd64"\n' +
        '  - pattern: "musl"\n    architecture: "amd64"\n    formats:\n      - "alpine"\n'
    );
  });

  it('reads plain YAML and drops null fields', () => {
    const recipe = recipeFromYaml(`
packageName: tool
license: ~
assets:
  - pattern: amd64
    architecture: amd64
verify:
  checksums: ^checksums\\.txt$
`);
    expect(recipe).toEqual({
      packageName: 'tool',
      assets: [{ pattern: 'amd64', architecture: 'amd64' }],
      verify: { checksums: '^checksums\\.txt$' },
    });
  });

  it.each([
    ['packageName: [', 'invalid'],
    ['a: 1\na: 2', 'invalid'],
    ['', 'notMapping'],
    ['- tool', 'notMapping'],
    ['just text', 'notMapping'],
  ])('refuses %j as %s', (text, key) => {
    expect(failure(text).key).toBe(key);
  });

  it.each([
    ['packageName: "t"\nassets: []\nrevision: 3', 'unknownKey', { path: 'revision' }],
    // Keys of Object.prototype are no recipe keys either.
    ['packageName: "t"\nassets: []\nconstructor: "x"', 'unknownKey', { path: 'constructor' }],
    ['packageName: "t"\nassets: []\nverify:\n  toString: "x"', 'unknownKey', { path: 'verify.toString' }],
    ['packageName: "t"\nassets: []\n__proto__:\n  polluted: true', 'unknownKey', { path: '__proto__' }],
    ['packageName: "t"\nassets: []\nverify:\n  gpgKey: "x"', 'unknownKey', { path: 'verify.gpgKey' }],
    ['packageName: "t"\nassets:\n  - pattern: "a"\n    arch: "amd64"', 'unknownKey', { path: 'assets[0].arch' }],
    ['assets: []', 'required', { path: 'packageName' }],
    ['packageName: "t"', 'required', { path: 'assets' }],
    ['packageName: "t"\nassets:\n  - pattern: "a"', 'required', { path: 'assets[0].architecture' }],
    ['packageName: 12\nassets: []', 'type', { path: 'packageName', expected: 'string' }],
    ['packageName: "t"\nassets: []\ndirectories:\n  - path: "/x"\n    mode: 0750', 'type', { path: 'directories[0].mode', expected: 'string' }],
    ['packageName: "t"\nassets: []\ndepends: "libc6"', 'type', { path: 'depends', expected: 'list' }],
    ['packageName: "t"\nassets: []\nuser: "tool"', 'type', { path: 'user', expected: 'mapping' }],
    ['packageName: "t"\nassets: []\nservice:\n  enable: "yes"', 'type', { path: 'service.enable', expected: 'boolean' }],
    ['packageName: "t"\nassets: []\nservice:\n  restart: "sometimes"', 'restart', { path: 'service.restart', values: 'no, on-failure, always' }],
    [
      'packageName: "t"\nassets:\n  - pattern: "a"\n    architecture: "amd64"\n    formats: ["alpine", "apk"]',
      'format',
      { path: 'assets[0].formats[1]', values: 'deb, rpm, arch, alpine' },
    ],
    [
      'packageName: "t"\nassets:\n  - pattern: "a"\n    architecture: "amd64"\n    formats: "alpine"',
      'type',
      { path: 'assets[0].formats', expected: 'list' },
    ],
  ])('refuses %j', (text, key, params) => {
    const error = failure(text);
    expect(error.key).toBe(key);
    expect(error.params).toEqual(params);
  });

  it('refuses a document larger than any recipe', () => {
    const error = failure(`packageName: "t"\nassets: []\n#${'x'.repeat(MAX_YAML_LENGTH)}`);
    expect(error.key).toBe('tooLarge');
    expect(({} as Record<string, unknown>).polluted).toBeUndefined();
  });

  it('names the exported file after the package', () => {
    expect(recipeFileName({ packageName: 'tool' })).toBe('tool.recipe.yaml');
    expect(recipeFileName({ packageName: '' })).toBe('recipe.yaml');
  });
});
