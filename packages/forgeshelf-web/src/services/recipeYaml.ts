import type { Recipe, RecipeFormat } from '@forgeshelf/client';
import { Document, parseDocument, visit } from 'yaml';

/** Why a YAML document is not a recipe: a translation key under
 *  `recipe.yaml.error` and its parameters. */
export class RecipeYamlError extends Error {
  constructor(
    readonly key: 'invalid' | 'tooLarge' | 'notMapping' | 'unknownKey' | 'type' | 'required' | 'restart' | 'format',
    readonly params: Record<string, string> = {}
  ) {
    super(`${key} ${JSON.stringify(params)}`);
    this.name = 'RecipeYamlError';
  }
}

type Kind = 'string' | 'boolean' | 'strings' | 'restart' | 'formats';
/** A field: its kind, or the shape of a nested object (one, or a list of them). */
type Field = Kind | { shape: Shape; list?: boolean; required?: boolean } | { kind: Kind; required: true };
type Shape = Record<string, Field>;

const RESTARTS = ['no', 'on-failure', 'always'];
/** The formats an asset pattern may be scoped to. */
export const RECIPE_FORMATS: RecipeFormat[] = ['deb', 'rpm', 'arch', 'alpine'];

/** The keys of a recipe, as the JSON API names them. */
const RECIPE: Shape = {
  packageName: { kind: 'string', required: true },
  description: 'string',
  license: 'string',
  homepage: 'string',
  maintainer: 'string',
  binaryName: 'string',
  binaryPath: 'string',
  assets: {
    shape: {
      pattern: { kind: 'string', required: true },
      architecture: { kind: 'string', required: true },
      formats: 'formats',
    },
    list: true,
    required: true,
  },
  depends: 'strings',
  conflicts: 'strings',
  rpmRequires: 'strings',
  rpmConflicts: 'strings',
  archDepends: 'strings',
  archConflicts: 'strings',
  alpineDepends: 'strings',
  alpineConflicts: 'strings',
  verify: {
    shape: {
      checksums: 'string',
      minisignKey: 'string',
      minisignTag: 'boolean',
      cosignKey: 'string',
      sigstore: {
        shape: {
          bundle: { kind: 'string', required: true },
          identity: { kind: 'string', required: true },
          issuer: 'string',
        },
      },
      // The workflow is required: any workflow, on any branch, proves
      // nothing. The repository defaults to the source's.
      attestation: {
        shape: { repository: 'string', workflow: { kind: 'string', required: true }, ref: 'string' },
      },
    },
  },
  user: { shape: { name: { kind: 'string', required: true }, home: 'string' } },
  service: {
    shape: {
      arguments: 'strings',
      environmentFile: 'string',
      workingDirectory: 'string',
      restart: 'restart',
      enable: 'boolean',
      restartOnUpgrade: 'boolean',
    },
  },
  directories: { shape: { path: { kind: 'string', required: true }, mode: 'string' }, list: true },
  files: {
    shape: {
      source: { kind: 'string', required: true },
      destination: { kind: 'string', required: true },
      mode: 'string',
      config: 'boolean',
    },
    list: true,
  },
};

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

/** `value` checked against `shape`, null fields dropped; throws on the first problem. */
function check(value: unknown, shape: Shape, path: string): Record<string, unknown> {
  if (!isObject(value)) throw new RecipeYamlError(path ? 'type' : 'notMapping', { path, expected: 'mapping' });
  const out: Record<string, unknown> = {};
  for (const key of Object.keys(value)) {
    if (!Object.hasOwn(shape, key)) throw new RecipeYamlError('unknownKey', { path: path ? `${path}.${key}` : key });
  }
  for (const [key, field] of Object.entries(shape)) {
    const at = path ? `${path}.${key}` : key;
    const item = value[key];
    const required = typeof field === 'object' && !!field.required;
    if (item === undefined || item === null) {
      if (required) throw new RecipeYamlError('required', { path: at });
      continue;
    }
    if (typeof field === 'object' && 'shape' in field) {
      if (field.list) {
        if (!Array.isArray(item)) throw new RecipeYamlError('type', { path: at, expected: 'list' });
        out[key] = item.map((entry, i) => check(entry, field.shape, `${at}[${i}]`));
      } else {
        out[key] = check(item, field.shape, at);
      }
      continue;
    }
    const kind = typeof field === 'object' ? field.kind : field;
    out[key] = scalar(item, kind, at);
  }
  return out;
}

function scalar(value: unknown, kind: Kind, path: string): unknown {
  switch (kind) {
    case 'string':
      if (typeof value !== 'string') throw new RecipeYamlError('type', { path, expected: 'string' });
      return value;
    case 'boolean':
      if (typeof value !== 'boolean') throw new RecipeYamlError('type', { path, expected: 'boolean' });
      return value;
    case 'strings':
      if (!Array.isArray(value)) throw new RecipeYamlError('type', { path, expected: 'list' });
      return value.map((entry, i) => scalar(entry, 'string', `${path}[${i}]`));
    case 'restart':
      if (typeof value !== 'string' || !RESTARTS.includes(value)) {
        throw new RecipeYamlError('restart', { path, values: RESTARTS.join(', ') });
      }
      return value;
    case 'formats':
      if (!Array.isArray(value)) throw new RecipeYamlError('type', { path, expected: 'list' });
      return value.map((entry, i) => {
        if (typeof entry !== 'string' || !(RECIPE_FORMATS as string[]).includes(entry)) {
          throw new RecipeYamlError('format', { path: `${path}[${i}]`, values: RECIPE_FORMATS.join(', ') });
        }
        return entry;
      });
  }
}

/** Largest YAML recipe read: far above any real recipe. */
export const MAX_YAML_LENGTH = 256 * 1024;

/** `text` parsed as a single YAML document, into plain values. Throws
 *  `RecipeYamlError` when it is too large or not valid YAML. */
export function yamlValue(text: string): unknown {
  if (text.length > MAX_YAML_LENGTH) throw new RecipeYamlError('tooLarge', { max: String(MAX_YAML_LENGTH) });
  const doc = parseDocument(text);
  if (doc.errors.length) throw new RecipeYamlError('invalid', { message: doc.errors[0].message });
  return doc.toJS();
}

/** A recipe read from a value already parsed (a YAML mapping nested in a
 *  larger document), with the keys of the JSON API; `path` prefixes the
 *  key named in errors. Throws `RecipeYamlError` on an unknown key or a
 *  wrong type. */
export function recipeFromValue(value: unknown, path = ''): Recipe {
  return check(value, RECIPE, path) as unknown as Recipe;
}

/** A recipe read from a YAML document with the keys of the JSON API.
 *  Throws `RecipeYamlError` on invalid YAML, an unknown key or a wrong type. */
export function recipeFromYaml(text: string): Recipe {
  return recipeFromValue(yamlValue(text));
}

/** Only the keys of a recipe, in the order of the API: no revision, no
 *  warnings, nothing empty. */
function recipeOnly(value: Record<string, unknown>, shape: Shape): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [key, field] of Object.entries(shape)) {
    const item = value[key];
    if (item === undefined || item === null || (Array.isArray(item) && item.length === 0)) continue;
    if (typeof field === 'object' && 'shape' in field) {
      out[key] = Array.isArray(item)
        ? item.map((entry) => recipeOnly(entry as Record<string, unknown>, field.shape))
        : recipeOnly(item as Record<string, unknown>, field.shape);
    } else {
      out[key] = item;
    }
  }
  return out;
}

/** A recipe as a YAML document: strings double quoted (a mode such as
 *  `0750` stays a string), multi-line ones (a PEM key) as literal blocks. */
export function recipeToYaml(recipe: Recipe): string {
  const doc = new Document(recipeOnly(recipe as unknown as Record<string, unknown>, RECIPE));
  visit(doc, {
    Scalar(key, node) {
      if (key === 'key' || typeof node.value !== 'string') return;
      node.type = node.value.includes('\n') ? 'BLOCK_LITERAL' : 'QUOTE_DOUBLE';
    },
  });
  return doc.toString({ lineWidth: 0 });
}

/** The file name a recipe is exported to. */
export const recipeFileName = (recipe: Pick<Recipe, 'packageName'>) =>
  recipe.packageName ? `${recipe.packageName}.recipe.yaml` : 'recipe.yaml';
