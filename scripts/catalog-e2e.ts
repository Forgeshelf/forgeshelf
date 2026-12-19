// End-to-end check of the recipe catalog (`recipes/<owner>/<repo>.yaml`)
// against the real projects: their releases change names and checksum
// files over time, which only building them shows.
//
// Starts a Forgeshelf instance on a throw-away SQLite database, adds every
// catalog entry as a source with its recipe (the latest release), waits
// until each recipe has built every format for every architecture of its
// entry, upstream checks included (building needs no host of that
// architecture), then installs every amd64 package with apt (Debian 13)
// and apk (Alpine) in podman: each binary runs.
//
// Needs network access (GitHub, distribution mirrors) and podman.
// Run with `task test:catalog`.

import { spawn } from 'bun';
import { mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const PORT = Number(process.env.CATALOG_E2E_PORT ?? 18092);
const API = `http://127.0.0.1:${PORT}`;
const DEBIAN = 'docker.io/library/debian:13';
const ALPINE = 'docker.io/library/alpine:3.25';
/** For all entries together: below the CI step's limit, with the installs. */
const BUILD_TIMEOUT_MS = 45 * 60_000;
/** Skip reasons that mean the recipe no longer fits the release. */
const BROKEN = ['noAsset', 'severalAssets'];
const ROOT = join(import.meta.dir, '..');

type Entry = {
  owner: string;
  repo: string;
  source: { formats: string[]; architectures: string[]; keepReleases: number | null };
  recipe: { packageName: string; binaryName?: string } & Record<string, unknown>;
};

/** Every catalog entry, owner and repo from its path. */
function catalog(): Entry[] {
  const dir = join(ROOT, 'recipes');
  return readdirSync(dir, { withFileTypes: true })
    .filter((d) => d.isDirectory())
    .map((d) => d.name)
    .flatMap((owner) =>
    readdirSync(join(dir, owner))
      .filter((f) => f.endsWith('.yaml'))
      .map((file) => {
        const doc = Bun.YAML.parse(readFileSync(join(dir, owner, file), 'utf8')) as Omit<Entry, 'owner' | 'repo'>;
        return { owner, repo: file.replace(/\.yaml$/, ''), source: doc.source, recipe: doc.recipe };
      }),
  );
}

function log(message: string) {
  console.log(`\n=== ${message}`);
}

async function api<T>(path: string, init: RequestInit & { token?: string } = {}): Promise<T> {
  const headers = new Headers(init.headers);
  if (init.token) {
    headers.set('Cookie', `forgeshelf_session=${init.token}`);
    headers.set('X-Forgeshelf-Csrf', '1');
  }
  if (init.body) headers.set('Content-Type', 'application/json');
  const resp = await fetch(`${API}${path}`, { ...init, headers });
  if (!resp.ok) throw new Error(`${init.method ?? 'GET'} ${path}: ${resp.status} ${await resp.text()}`);
  return (resp.status === 204 || resp.status === 202 ? undefined : await resp.json()) as T;
}

async function run(cmd: string[]): Promise<void> {
  const proc = spawn(cmd, { stdout: 'inherit', stderr: 'inherit' });
  if ((await proc.exited) !== 0) throw new Error(`failed: ${cmd.slice(0, 4).join(' ')} …`);
}

function container(image: string, script: string, shell = 'bash'): Promise<void> {
  const options = shell === 'bash' ? ['-euo', 'pipefail'] : ['-eu'];
  return run(['podman', 'run', '--rm', '--network', 'host', image, shell, ...options, '-c', script]);
}

type Build = {
  architecture: string;
  format: string | null;
  status: string;
  name?: string;
  error?: string;
  reason?: { code: string };
};

/** Until the source has built every format for every architecture, failing
 *  at once on a failed build or on a recipe that no longer matches the
 *  release's assets. */
async function waitForBuilds(session: string, name: string, id: string, formats: string[], architectures: string[], deadline: number) {
  for (;;) {
    const builds = await api<Build[]>(`/api/v1/sources/${id}/builds`, { token: session });
    const describe = () => builds.map((b) => `${b.architecture}/${b.format ?? '-'}: ${b.status} ${b.reason?.code ?? b.error ?? ''}`).join(' · ');
    const failed = builds.find((b) => b.status === 'failed');
    if (failed) throw new Error(`${name}: build failed: ${failed.error}`);
    if (builds.some((b) => b.status === 'skipped' && BROKEN.includes(b.reason?.code ?? ''))) {
      throw new Error(`${name}: the recipe no longer matches the release: ${describe()}`);
    }
    const built = (format: string, arch: string) =>
      builds.some((b) => b.format === format && b.architecture === arch && b.status === 'built');
    if (architectures.every((a) => formats.every((f) => built(f, a)))) {
      console.log(`${name}: ${builds.map((b) => b.name).filter(Boolean).join(', ')}`);
      return;
    }
    if (Date.now() > deadline) throw new Error(`${name}: not built in time: ${describe()}`);
    await Bun.sleep(5000);
  }
}

async function waitForPublication(session: string, formats: string[]) {
  const deadline = Date.now() + BUILD_TIMEOUT_MS;
  for (;;) {
    const shelves = await api<
      { format: string; channels: { stable: { published: { packages: number } | null; pending: number } } }[]
    >('/api/v1/shelves', { token: session });
    const ready = formats.map((f) => shelves.find((s) => s.format === f)!.channels.stable);
    if (ready.every((c) => (c.published?.packages ?? 0) > 0 && c.pending === 0)) return;
    if (Date.now() > deadline) throw new Error('repositories not published in time');
    await Bun.sleep(3000);
  }
}

const entries = catalog();
const binaries = entries.map((e) => e.recipe.binaryName ?? e.recipe.packageName);
const packages = entries.map((e) => e.recipe.packageName).join(' ');
const runAll = binaries.map((b) => `${b} --version`).join('\n');

const work = mkdtempSync(join(tmpdir(), 'forgeshelf-catalog-'));
const backend = spawn(['cargo', 'run', '-q', '-p', 'shelf-http'], {
  env: {
    ...process.env,
    // A full build at every core freezes small machines.
    CARGO_BUILD_JOBS: process.env.CARGO_BUILD_JOBS ?? '4',
    DATABASE_URL: `sqlite://${join(work, 'forgeshelf.db')}?mode=rwc`,
    JWT_SECRET: 'catalog-e2e-secret-catalog-e2e-secret',
    BIND_ADDR: `127.0.0.1:${PORT}`,
    FORGESHELF_ADMIN_PASSWORD: 'admin',
    FORGESHELF_STORAGE_PATH: join(work, 'cache'),
    FORGESHELF_PUBLIC_URL: API,
    RUST_LOG: process.env.RUST_LOG ?? 'info',
  },
  stdout: Bun.file(join(work, 'backend.log')),
  stderr: Bun.file(join(work, 'backend.log')),
});
try {
  log('starting Forgeshelf');
  for (let i = 0; ; i++) {
    try {
      await fetch(`${API}/health`);
      break;
    } catch {
      if (i > 600) throw new Error('backend did not start');
      await Bun.sleep(500);
    }
  }
  const login = await fetch(`${API}/api/v1/auth/login`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ username: 'admin', password: 'admin' }),
  });
  const session = /forgeshelf_session=([^;]+)/.exec(login.headers.get('set-cookie') ?? '')?.[1];
  if (!login.ok || !session) throw new Error(`login failed: ${login.status}`);

  // The Alpine and Arch shelves start private.
  const shelves = await api<{ id: string; format: string }[]>('/api/v1/shelves', { token: session });
  for (const shelf of shelves.filter((s) => s.format === 'arch' || s.format === 'alpine')) {
    await api(`/api/v1/shelves/${shelf.id}/visibility`, {
      method: 'PUT',
      token: session,
      body: JSON.stringify({ visibility: 'public' }),
    });
  }
  const added: { name: string; id: string; formats: string[]; architectures: string[] }[] = [];
  for (const entry of entries) {
    const name = `${entry.owner}/${entry.repo}`;
    log(`adding ${name} from the catalog`);
    const source = await api<{ id: string }>('/api/v1/sources', {
      method: 'POST',
      token: session,
      body: JSON.stringify({
        owner: entry.owner,
        repo: entry.repo,
        formats: entry.source.formats,
        architectures: entry.source.architectures,
        keepReleases: 1,
      }),
    });
    await api(`/api/v1/sources/${source.id}/recipe`, {
      method: 'PUT',
      token: session,
      body: JSON.stringify(entry.recipe),
    });
    added.push({ name, id: source.id, formats: entry.source.formats, architectures: entry.source.architectures });
  }
  log('building every recipe, for every architecture');
  const deadline = Date.now() + BUILD_TIMEOUT_MS;
  for (const { name, id, formats, architectures } of added) {
    await waitForBuilds(session, name, id, formats, architectures, deadline);
  }
  await waitForPublication(session, ['apt', 'alpine']);
  const key = await api<{ fdroid: { fingerprint: string } }>('/api/v1/signing-key');

  log('apt on Debian 13');
  await container(
    DEBIAN,
    `
    apt-get update -qq && apt-get install -y -qq curl ca-certificates >/dev/null
    install -d /etc/apt/keyrings
    curl -fsS ${API}/apt/public.key -o /etc/apt/keyrings/forgeshelf.asc
    echo "deb [signed-by=/etc/apt/keyrings/forgeshelf.asc] ${API}/apt stable main" > /etc/apt/sources.list.d/forgeshelf.list
    apt-get update -qq
    apt-get install -y ${packages}
    ${runAll}
  `,
  );
  log('apk on Alpine');
  const alpineKey = `forgeshelf-${key.fdroid.fingerprint.slice(0, 8)}`;
  await container(
    ALPINE,
    `
    wget -qO /etc/apk/keys/${alpineKey}.rsa.pub ${API}/alpine/${alpineKey}.rsa.pub
    echo '${API}/alpine/stable' >> /etc/apk/repositories
    apk update
    apk add ${packages}
    ${runAll}
  `,
    'sh',
  );
  log(`every catalog recipe builds and runs: ${entries.map((e) => `${e.owner}/${e.repo}`).join(', ')}`);
} catch (e) {
  console.error(`\nFAILED: ${(e as Error).message}\nbackend log: ${join(work, 'backend.log')}`);
  backend.kill();
  process.exit(1);
}
backend.kill();
await backend.exited;
rmSync(work, { recursive: true, force: true });
