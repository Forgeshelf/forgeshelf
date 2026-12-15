// End-to-end check of built packages with the real package managers.
//
// Starts a Forgeshelf instance on a throw-away SQLite database, watches a
// project that only publishes archives of its binary (junegunn/fzf), gives
// it a recipe (system user, directory, systemd unit), waits until the
// Debian and RPM packages are built and published, then in podman
// containers installs the package with apt (Debian 13, Ubuntu 24.04) and
// dnf (Fedora 45): the binary runs, the user and the directory exist, the
// unit is valid.
//
// Needs network access (GitHub, distribution mirrors) and podman.
// Run with `task test:recipes`.

import { spawn } from 'bun';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const PORT = Number(process.env.RECIPE_E2E_PORT ?? 18091);
const API = `http://127.0.0.1:${PORT}`;
const SOURCE = { owner: 'junegunn', repo: 'fzf' };
const PACKAGE = 'fzf-bin';
const DEBIAN = 'docker.io/library/debian:13';
const UBUNTU = 'docker.io/library/ubuntu:24.04';
const FEDORA = 'registry.fedoraproject.org/fedora:45';
const BUILD_TIMEOUT_MS = 10 * 60_000;

const RECIPE = {
  packageName: PACKAGE,
  description: 'fzf, packaged by Forgeshelf\n\nEnd-to-end test of built packages.',
  license: 'MIT',
  homepage: 'https://github.com/junegunn/fzf',
  binaryName: PACKAGE,
  binaryPath: 'fzf',
  assets: [{ pattern: 'linux_amd64\\.tar\\.gz$', architecture: 'amd64' }],
  user: { name: PACKAGE, home: `/var/lib/${PACKAGE}` },
  service: { arguments: ['--version'], enable: false },
  directories: [{ path: `/var/log/${PACKAGE}` }],
};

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

function container(image: string, script: string): Promise<void> {
  return run(['podman', 'run', '--rm', '--network', 'host', image, 'bash', '-euo', 'pipefail', '-c', script]);
}

/** What every distribution checks once the package is installed. */
const CHECKS = `
  ${PACKAGE} --version
  getent passwd ${PACKAGE}
  test -d /var/log/${PACKAGE} && stat -c '%U %a %n' /var/log/${PACKAGE}
  test -f /usr/lib/systemd/system/${PACKAGE}.service
  systemd-analyze verify /usr/lib/systemd/system/${PACKAGE}.service
`;

function aptScript(): string {
  return `
    apt-get update -qq && apt-get install -y -qq curl ca-certificates systemd >/dev/null
    install -d /etc/apt/keyrings
    curl -fsS ${API}/apt/public.key -o /etc/apt/keyrings/forgeshelf.asc
    echo "deb [signed-by=/etc/apt/keyrings/forgeshelf.asc] ${API}/apt stable main" > /etc/apt/sources.list.d/forgeshelf.list
    apt-get update
    apt-get install -y ${PACKAGE}
    ${CHECKS}
    apt-get purge -y ${PACKAGE}
    ! test -e /usr/bin/${PACKAGE}
  `;
}

function dnfScript(): string {
  return `
    dnf -y -q install systemd >/dev/null
    printf '[forgeshelf]\\nname=Forgeshelf\\nbaseurl=${API}/rpm/stable\\nrepo_gpgcheck=1\\ngpgcheck=0\\ngpgkey=${API}/rpm/public.key\\nenabled=1\\n' > /etc/yum.repos.d/forgeshelf.repo
    dnf -y install ${PACKAGE}
    ${CHECKS}
    dnf -y remove ${PACKAGE}
    ! test -e /usr/bin/${PACKAGE}
  `;
}

type Build = { format: string | null; status: string; name?: string; error?: string; reason?: string };

async function waitForBuilds(session: string, id: string) {
  const deadline = Date.now() + BUILD_TIMEOUT_MS;
  for (;;) {
    const builds = await api<Build[]>(`/api/v1/sources/${id}/builds`, { token: session });
    console.log(builds.map((b) => `${b.format ?? '-'}: ${b.status} ${b.name ?? b.error ?? b.reason ?? ''}`).join(' · '));
    const failed = builds.find((b) => b.status === 'failed');
    if (failed) throw new Error(`build failed: ${failed.error}`);
    const built = (format: string) => builds.some((b) => b.format === format && b.status === 'built');
    if (built('deb') && built('rpm')) return;
    if (Date.now() > deadline) throw new Error('packages not built in time');
    await Bun.sleep(3000);
  }
}

async function waitForPublication(session: string) {
  const deadline = Date.now() + BUILD_TIMEOUT_MS;
  for (;;) {
    const shelves = await api<
      { format: string; channels: { stable: { published: { packages: number } | null; pending: number } } }[]
    >('/api/v1/shelves', { token: session });
    const ready = ['apt', 'rpm'].map((f) => shelves.find((s) => s.format === f)!.channels.stable);
    if (ready.every((c) => (c.published?.packages ?? 0) > 0 && c.pending === 0)) return;
    if (Date.now() > deadline) throw new Error('repositories not published in time');
    await Bun.sleep(3000);
  }
}

const work = mkdtempSync(join(tmpdir(), 'forgeshelf-recipes-'));
const backend = spawn(['cargo', 'run', '-q', '-p', 'shelf-http'], {
  env: {
    ...process.env,
    // A full build at every core freezes small machines.
    CARGO_BUILD_JOBS: process.env.CARGO_BUILD_JOBS ?? '4',
    DATABASE_URL: `sqlite://${join(work, 'forgeshelf.db')}?mode=rwc`,
    JWT_SECRET: 'recipe-e2e-secret-recipe-e2e-secret',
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

  log(`watching ${SOURCE.owner}/${SOURCE.repo} with a recipe`);
  const source = await api<{ id: string }>('/api/v1/sources', {
    method: 'POST',
    token: session,
    body: JSON.stringify({ ...SOURCE, formats: ['deb', 'rpm'], architectures: ['amd64'], keepReleases: 1 }),
  });
  await api(`/api/v1/sources/${source.id}/recipe`, {
    method: 'PUT',
    token: session,
    body: JSON.stringify(RECIPE),
  });
  await waitForBuilds(session, source.id);
  await waitForPublication(session);

  log('apt on Debian 13');
  await container(DEBIAN, aptScript());
  log('apt on Ubuntu 24.04');
  await container(UBUNTU, aptScript());
  log('dnf on Fedora 45');
  await container(FEDORA, dnfScript());
  log('every distribution installed the built package');
} catch (e) {
  console.error(`\nFAILED: ${(e as Error).message}\nbackend log: ${join(work, 'backend.log')}`);
  backend.kill();
  process.exit(1);
}
backend.kill();
await backend.exited;
rmSync(work, { recursive: true, force: true });
