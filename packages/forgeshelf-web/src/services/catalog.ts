import type { PackageFormat, Recipe } from '@forgeshelf/client';

import { PACKAGE_FORMATS } from '@/services/formats';
import { RecipeYamlError, recipeFromValue, recipeToYaml, yamlValue } from '@/services/recipeYaml';

/** The settings of the source a catalog entry creates. */
export interface CatalogSource {
  formats: PackageFormat[];
  architectures: string[];
  /** The N newest releases; null keeps up to 1000. */
  keepReleases: number | null;
}

/** A recipe of the catalog: a GitHub repository, the source to create for
 *  it and the recipe to set on that source. */
export interface CatalogEntry {
  /** `owner/repo`. */
  id: string;
  owner: string;
  repo: string;
  /** One line, for the listing. */
  summary: string;
  source: CatalogSource;
  recipe: Recipe;
  /** The recipe as the export dialog shows it. */
  yaml: string;
}

/** The catalog files, `recipes/<owner>/<repo>.yaml` at the repository
 *  root, bundled at build time: the front never fetches them. */
export const CATALOG_FILES: Record<string, string> = import.meta.glob('../../../../recipes/*/*.yaml', {
  query: '?raw',
  import: 'default',
  eager: true,
});

/** A GitHub owner or repository name. */
const NAME = /^[A-Za-z0-9_.-]+$/;
/** `recipes/<owner>/<repo>.yaml` at the end of a catalog path. */
const PATH = /(?:^|\/)recipes\/([^/]+)\/([^/]+)\.yaml$/;
const TOP_KEYS = ['summary', 'source', 'recipe'];
const SOURCE_KEYS = ['formats', 'architectures', 'keepReleases'];
/** The server keeps at most this many releases. */
const MAX_KEEP = 1000;

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

/** `value` is a mapping with exactly `keys`; throws on a missing or unknown one. */
function mapping(value: unknown, keys: string[], path: string): Record<string, unknown> {
  if (!isObject(value)) throw new RecipeYamlError(path ? 'type' : 'notMapping', { path, expected: 'mapping' });
  for (const key of Object.keys(value)) {
    if (!keys.includes(key)) throw new RecipeYamlError('unknownKey', { path: path ? `${path}.${key}` : key });
  }
  for (const key of keys) {
    if (value[key] === undefined) throw new RecipeYamlError('required', { path: path ? `${path}.${key}` : key });
  }
  return value;
}

function source(value: unknown): CatalogSource {
  const s = mapping(value, SOURCE_KEYS, 'source');
  if (!Array.isArray(s.formats) || s.formats.length === 0) {
    throw new RecipeYamlError('type', { path: 'source.formats', expected: 'list' });
  }
  const formats = s.formats.map((f, i) => {
    if (typeof f !== 'string' || !(PACKAGE_FORMATS as string[]).includes(f)) {
      throw new RecipeYamlError('format', { path: `source.formats[${i}]`, values: PACKAGE_FORMATS.join(', ') });
    }
    return f as PackageFormat;
  });
  if (!Array.isArray(s.architectures)) {
    throw new RecipeYamlError('type', { path: 'source.architectures', expected: 'list' });
  }
  const architectures = s.architectures.map((a, i) => {
    if (typeof a !== 'string' || !a.trim()) {
      throw new RecipeYamlError('type', { path: `source.architectures[${i}]`, expected: 'string' });
    }
    return a;
  });
  const keep = s.keepReleases;
  if (keep !== null && !(typeof keep === 'number' && Number.isInteger(keep) && keep >= 1 && keep <= MAX_KEEP)) {
    throw new RecipeYamlError('type', { path: 'source.keepReleases', expected: 'positive integer' });
  }
  return { formats, architectures, keepReleases: keep };
}

/** The catalog entry `text` describes, at `path` (`…/<owner>/<repo>.yaml`).
 *  Strict: an unknown or missing key, or a wrong type, throws
 *  `RecipeYamlError` naming it. */
export function parseCatalogFile(path: string, text: string): CatalogEntry {
  const [, owner, repo] = PATH.exec(path) ?? [];
  if (!owner || !repo || !NAME.test(owner) || !NAME.test(repo)) {
    throw new RecipeYamlError('invalid', { message: `${path} is not recipes/<owner>/<repo>.yaml` });
  }
  const doc = mapping(yamlValue(text), TOP_KEYS, '');
  if (typeof doc.summary !== 'string' || !doc.summary.trim()) {
    throw new RecipeYamlError('type', { path: 'summary', expected: 'string' });
  }
  const recipe = recipeFromValue(doc.recipe, 'recipe');
  return {
    id: `${owner}/${repo}`,
    owner,
    repo,
    summary: doc.summary.trim(),
    source: source(doc.source),
    recipe,
    yaml: recipeToYaml(recipe),
  };
}

/** Every valid entry of `files`, sorted by `owner/repo`. An invalid file
 *  is reported and left out: the unit tests fail on it, the app does not. */
export function loadCatalog(
  files: Record<string, string>,
  report: (message: string) => void = (m) => console.error(m)
): CatalogEntry[] {
  const entries: CatalogEntry[] = [];
  for (const [path, text] of Object.entries(files)) {
    try {
      entries.push(parseCatalogFile(path, text));
    } catch (e) {
      report(`Recipe catalog: ${path} skipped: ${e instanceof Error ? e.message : String(e)}`);
    }
  }
  return entries.sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
}

/** The recipe catalog shipped with the front. */
export const CATALOG: CatalogEntry[] = loadCatalog(CATALOG_FILES);
