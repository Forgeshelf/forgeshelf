// Dependency audit: cargo audit on Cargo.lock, bun audit on bun.lock.
//
//   bun scripts/audit.ts                 every advisory fails
//   bun scripts/audit.ts --new <ref>     only advisories <ref> does not have
//   bun scripts/audit.ts --report <file> also write a Markdown report
//
// Pull requests use `--new` against their base: an advisory published for
// a dependency `main` already has is reported on `main` (where a tracking
// issue is opened), not on every pull request until Renovate brings the
// fix. A pull request adding a vulnerable dependency still fails.
//
// Ignored advisories: Rust ones in .cargo/audit.toml, web ones below, each
// with the reason it does not apply.

import { spawnSync } from 'bun';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const IGNORED_WEB = [
  // glob 13 / minimatch 10 only reach js-beautify's CLI (js/src/cli.js),
  // through @vue/test-utils, a test-only dependency that calls the library
  // API and never the CLI. js-beautify pins glob ^13.
  'GHSA-qxr8-q827-836c',
  'GHSA-c6wh-w8c3-cv3g',
  'GHSA-g3hv-75wg-m249',
  'GHSA-c859-jr93-m5j4',
];

interface Advisory {
  id: string;
  package: string;
  title: string;
  url: string;
}

function run(cmd: string[], cwd?: string): string {
  const result = spawnSync({ cmd, cwd, stdout: 'pipe', stderr: 'pipe' });
  const out = result.stdout.toString();
  // A non-zero exit means "advisories found" as long as JSON came out.
  const start = out.indexOf('{');
  if (start < 0) {
    throw new Error(`${cmd.join(' ')} failed: ${result.stderr.toString() || out}`);
  }
  return out.slice(start);
}

/** Vulnerabilities of a Cargo.lock (warnings such as unmaintained are not). */
function rust(lockfile?: string): Advisory[] {
  const args = ['cargo', 'audit', '--json'];
  if (lockfile) args.push('--file', lockfile);
  const report = JSON.parse(run(args));
  return (report.vulnerabilities?.list ?? []).map(
    (v: { advisory: { id: string; title: string; url?: string }; package: { name: string; version: string } }) => ({
      id: v.advisory.id,
      package: `${v.package.name} ${v.package.version}`,
      title: v.advisory.title,
      url: v.advisory.url ?? `https://rustsec.org/advisories/${v.advisory.id}`,
    }),
  );
}

/** Advisories of the web packages of the checkout at `dir`. */
function web(dir: string): Advisory[] {
  // `--ignore` does not apply to the JSON output: filter here.
  const report: Record<string, { url: string; title: string }[]> = JSON.parse(
    run(['bun', 'audit', '--json'], dir),
  );
  return Object.entries(report)
    .flatMap(([pkg, list]) =>
      list.map((a) => ({ id: a.url.split('/').pop() ?? a.url, package: pkg, title: a.title, url: a.url })),
    )
    .filter((a) => !IGNORED_WEB.includes(a.id));
}

/** The advisories of the checkout at `dir` (its Cargo.lock and bun.lock). */
function audit(dir: string): Advisory[] {
  return [...rust(join(dir, 'Cargo.lock')), ...web(dir)];
}

const key = (a: Advisory) => `${a.id} ${a.package}`;

function table(list: Advisory[]): string {
  return list.map((a) => `| [${a.id}](${a.url}) | \`${a.package}\` | ${a.title.replaceAll('|', '\\|')} |`).join('\n');
}

const args = process.argv.slice(2);
const base = args.includes('--new') ? args[args.indexOf('--new') + 1] : undefined;
const reportFile = args.includes('--report') ? args[args.indexOf('--report') + 1] : undefined;

const head = audit(process.cwd());
let known: Advisory[] = [];
if (base) {
  // The base checkout, for its lockfiles and package manifests.
  const tmp = mkdtempSync(join(tmpdir(), 'audit-base-'));
  const worktree = join(tmp, 'base');
  try {
    const added = spawnSync({ cmd: ['git', 'worktree', 'add', '--detach', worktree, base], stderr: 'pipe' });
    if (!added.success) throw new Error(`git worktree add ${base}: ${added.stderr.toString()}`);
    known = audit(worktree);
  } finally {
    spawnSync({ cmd: ['git', 'worktree', 'remove', '--force', worktree] });
    rmSync(tmp, { recursive: true, force: true });
  }
}
const knownKeys = new Set(known.map(key));
const failing = head.filter((a) => !knownKeys.has(key(a)));
const existing = head.filter((a) => knownKeys.has(key(a)));

for (const a of existing) {
  console.log(`warning: ${a.id} (${a.package}) is already on ${base}: ${a.title}`);
}
for (const a of failing) {
  console.log(`error: ${a.id} (${a.package}): ${a.title} ${a.url}`);
}
if (reportFile) {
  writeFileSync(
    reportFile,
    failing.length === 0
      ? 'No advisory.\n'
      : `| Advisory | Package | Title |\n|---|---|---|\n${table(failing)}\n`,
  );
}
if (failing.length > 0) {
  console.log(`${failing.length} advisor${failing.length > 1 ? 'ies' : 'y'}${base ? ` new since ${base}` : ''}`);
  process.exit(1);
}
console.log(base ? `no advisory new since ${base}` : 'no advisory');
