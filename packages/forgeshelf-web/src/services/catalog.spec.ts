import { readdirSync } from 'node:fs';
import { join, relative } from 'node:path';

import { describe, expect, it, vi } from 'vitest';

import { CATALOG, CATALOG_FILES, loadCatalog, parseCatalogFile } from '@/services/catalog';
import { RecipeYamlError, recipeFromYaml } from '@/services/recipeYaml';

const VALID = `
summary: "A tool"
source:
  formats: ["deb", "rpm"]
  architectures: ["amd64"]
  keepReleases: 3
recipe:
  packageName: "tool-bin"
  binaryName: "tool"
  assets:
    - pattern: "linux_amd64\\\\.tar\\\\.gz$"
      architecture: "amd64"
`;

/** The key of the error `text` raises, with its parameters. */
function failure(text: string, path = 'recipes/acme/tool.yaml') {
  try {
    parseCatalogFile(path, text);
  } catch (e) {
    expect(e).toBeInstanceOf(RecipeYamlError);
    const error = e as RecipeYamlError;
    return { key: error.key, ...error.params };
  }
  throw new Error('no error');
}

describe('recipe catalog files', () => {
  const paths = Object.keys(CATALOG_FILES);

  it('ships at least one recipe', () => {
    expect(paths.length).toBeGreaterThan(0);
  });

  // One test per file: a broken file names itself in the report.
  it.each(paths)('%s is a valid catalog entry', (path) => {
    const entry = parseCatalogFile(path, CATALOG_FILES[path]);
    const [owner, file] = path.split('/').slice(-2);
    expect(entry.owner).toBe(owner);
    expect(entry.repo).toBe(file.replace(/\.yaml$/, ''));
    expect(entry.id).toBe(`${owner}/${entry.repo}`);
    // The YAML shown reads back as the same recipe.
    expect(recipeFromYaml(entry.yaml)).toEqual(entry.recipe);
  });

  // The source and its recipe agree, and the catalog's policy holds.
  it.each(paths)('%s builds what its source asks for', (path) => {
    const { source, recipe } = parseCatalogFile(path, CATALOG_FILES[path]);
    // Only formats a recipe builds.
    expect(source.formats.every((f) => ['deb', 'rpm', 'arch', 'alpine'].includes(f))).toBe(true);
    // An asset for every architecture the source keeps, and no other.
    const recipeArchs = [...new Set(recipe.assets.map((a) => a.architecture))].sort();
    expect(recipeArchs).toEqual([...source.architectures].sort());
    // Upstream checks, always.
    expect(recipe.verify?.checksums).toBeTruthy();
  });

  it('holds only recipes/<owner>/<repo>.yaml files', () => {
    // Vitest runs in the web package (jsdom: no file URL here).
    const root = join(process.cwd(), '..', '..', 'recipes');
    const files = readdirSync(root, { recursive: true, withFileTypes: true })
      .filter((d) => d.isFile())
      .map((d) => relative(root, join(d.parentPath, d.name)));
    expect(files.length).toBeGreaterThan(0);
    for (const file of files) expect(file).toMatch(/^[a-z0-9_.-]+\/[a-z0-9_.-]+\.yaml$/i);
    expect(files.length).toBe(paths.length);
  });

  it('loads every file, sorted by owner/repo', () => {
    const report = vi.fn();
    const entries = loadCatalog(CATALOG_FILES, report);
    expect(report).not.toHaveBeenCalled();
    expect(entries).toHaveLength(paths.length);
    expect(CATALOG).toEqual(entries);
    const ids = entries.map((e) => e.id);
    expect(ids).toEqual([...ids].sort());
  });

  it('has unique repositories and package names', () => {
    const ids = CATALOG.map((e) => e.id.toLowerCase());
    expect(new Set(ids).size).toBe(ids.length);
    const names = CATALOG.map((e) => e.recipe.packageName);
    expect(new Set(names).size).toBe(names.length);
  });
});

describe('parseCatalogFile', () => {
  it('reads the repository from the path and the rest from the document', () => {
    const entry = parseCatalogFile('../../recipes/acme/tool.yaml', VALID);
    expect(entry).toMatchObject({
      id: 'acme/tool',
      owner: 'acme',
      repo: 'tool',
      summary: 'A tool',
      source: { formats: ['deb', 'rpm'], architectures: ['amd64'], keepReleases: 3 },
      recipe: { packageName: 'tool-bin', binaryName: 'tool' },
    });
    expect(entry.yaml).toContain('packageName: "tool-bin"');
  });

  it('accepts no release limit', () => {
    const entry = parseCatalogFile('recipes/acme/tool.yaml', VALID.replace('keepReleases: 3', 'keepReleases: null'));
    expect(entry.source.keepReleases).toBeNull();
  });

  it('refuses an unknown or a missing top-level key', () => {
    expect(failure(`${VALID}extra: 1\n`)).toEqual({ key: 'unknownKey', path: 'extra' });
    expect(failure(VALID.replace('summary: "A tool"', ''))).toEqual({ key: 'required', path: 'summary' });
    expect(failure('- 1\n')).toMatchObject({ key: 'notMapping' });
  });

  it('refuses a bad source field', () => {
    expect(failure(VALID.replace('keepReleases: 3', 'keepReleases: 3\n  include: "x"'))).toEqual({
      key: 'unknownKey',
      path: 'source.include',
    });
    expect(failure(VALID.replace('["deb", "rpm"]', '["deb", "msi"]'))).toMatchObject({
      key: 'format',
      path: 'source.formats[1]',
    });
    expect(failure(VALID.replace('["deb", "rpm"]', '[]'))).toMatchObject({ key: 'type', path: 'source.formats' });
    expect(failure(VALID.replace('["amd64"]', '[64]'))).toMatchObject({ key: 'type', path: 'source.architectures[0]' });
    for (const keep of ['0', '2.5', '"3"', '1001']) {
      expect(failure(VALID.replace('keepReleases: 3', `keepReleases: ${keep}`))).toMatchObject({
        key: 'type',
        path: 'source.keepReleases',
      });
    }
    expect(failure(VALID.replace('  keepReleases: 3\n', ''))).toEqual({ key: 'required', path: 'source.keepReleases' });
  });

  it('checks the recipe as the YAML import does', () => {
    expect(failure(VALID.replace('binaryName: "tool"', 'binaryName: "tool"\n  revision: 2'))).toEqual({
      key: 'unknownKey',
      path: 'recipe.revision',
    });
    expect(failure(VALID.replace('  packageName: "tool-bin"\n', ''))).toEqual({
      key: 'required',
      path: 'recipe.packageName',
    });
  });

  it('refuses a summary that is not a line of text, and a path that is not owner/repo', () => {
    expect(failure(VALID.replace('summary: "A tool"', 'summary: ""'))).toMatchObject({ key: 'type', path: 'summary' });
    expect(failure(VALID, 'recipes/tool.yaml')).toMatchObject({ key: 'invalid' });
    expect(failure('summary: [', 'recipes/acme/tool.yaml')).toMatchObject({ key: 'invalid' });
  });
});

describe('loadCatalog', () => {
  it('skips and reports an invalid file', () => {
    const report = vi.fn();
    const entries = loadCatalog(
      { 'recipes/zz/b.yaml': VALID, 'recipes/acme/broken.yaml': `${VALID}extra: 1\n`, 'recipes/aa/a.yaml': VALID },
      report
    );
    expect(entries.map((e) => e.id)).toEqual(['aa/a', 'zz/b']);
    expect(report).toHaveBeenCalledTimes(1);
    expect(report.mock.calls[0][0]).toContain('recipes/acme/broken.yaml');
  });
});
