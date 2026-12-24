// End-to-end check of built packages with the real package managers.
//
// Starts a Forgeshelf instance on a throw-away SQLite database and watches
// two projects that only publish archives of their binary:
// - junegunn/fzf, with a recipe holding a system user, a directory and a
//   service, built for Debian, RPM and Arch Linux (systemd) and Alpine
//   (OpenRC);
// - zellij-org/zellij, with a plain recipe built for Alpine (which has no
//   systemd) from its static musl build, checked against the release's
//   own checksum file of that archive (`{stem}.sha256sum`), which lists
//   the binary inside it.
// Once the packages are built and published, podman containers install
// them with apt (Debian 13, Ubuntu 26.04), dnf (Fedora 45), pacman (Arch)
// and apk (Alpine): the binaries run, the user and the directory exist,
// the unit is valid, and the scripts keep their markers in a directory of
// root's, never following a link planted where older packages kept them.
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
const UBUNTU = 'docker.io/library/ubuntu:26.04';
const FEDORA = 'registry.fedoraproject.org/fedora:45';
const ARCH = 'docker.io/library/archlinux:latest';
const ALPINE = 'docker.io/library/alpine:3.25';
const ALPINE_SOURCE = { owner: 'zellij-org', repo: 'zellij' };
const ALPINE_PACKAGE = 'zellij-bin';
const ALPINE_RECIPE = {
  packageName: ALPINE_PACKAGE,
  license: 'MIT',
  binaryName: ALPINE_PACKAGE,
  binaryPath: 'zellij',
  assets: [{ pattern: '^zellij-x86_64-unknown-linux-musl\\.tar\\.gz$', architecture: 'amd64' }],
  verify: { checksums: '{stem}.sha256sum' },
};
const BUILD_TIMEOUT_MS = 10 * 60_000;

/** The tag of an image, its version for the log. */
const tag = (image: string) => image.split(':').pop();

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

function container(image: string, script: string, shell = 'bash'): Promise<void> {
  const options = shell === 'bash' ? ['-euo', 'pipefail'] : ['-eu'];
  return run(['podman', 'run', '--rm', '--network', 'host', image, shell, ...options, '-c', script]);
}

/** What every distribution checks once the package is installed. */
const CHECKS = `
  ${PACKAGE} --version
  getent passwd ${PACKAGE}
  test -d /var/log/${PACKAGE} && stat -c '%U %a %n' /var/log/${PACKAGE}
  test -f /usr/lib/systemd/system/${PACKAGE}.service
  systemd-analyze verify /usr/lib/systemd/system/${PACKAGE}.service
`;

/** Where packages up to 0.5.1 kept their markers, owned by the server's
 * account as on a host running it: a link and a marker planted there. */
const PLANT = `
  install -d -o 999 -g 999 -m 0750 /var/lib/forgeshelf
  echo keep > /etc/fs-victim
  ln -s /etc/fs-victim /var/lib/forgeshelf/${PACKAGE}.seen
  : > /var/lib/forgeshelf/${PACKAGE}.was-enabled
`;

/** Once installed: the marker in a directory of root's, the link removed,
 * not followed. */
const MARKERS = `
  test "$(stat -c '%U:%G %a' /var/lib/forgeshelf-packages)" = "root:root 755"
  test -f /var/lib/forgeshelf-packages/${PACKAGE}.seen
  test ! -L /var/lib/forgeshelf-packages/${PACKAGE}.seen
  test ! -L /var/lib/forgeshelf/${PACKAGE}.seen
  test ! -e /var/lib/forgeshelf/${PACKAGE}.was-enabled
  test ! -e /var/lib/forgeshelf-packages/${PACKAGE}.was-enabled
  test "$(cat /etc/fs-victim)" = keep
`;

const UNMARKED = `test ! -e /var/lib/forgeshelf-packages/${PACKAGE}.seen`;

function aptScript(): string {
  return `
    apt-get update -qq && apt-get install -y -qq curl ca-certificates systemd >/dev/null
    install -d /etc/apt/keyrings
    curl -fsS ${API}/apt/public.key -o /etc/apt/keyrings/forgeshelf.asc
    echo "deb [signed-by=/etc/apt/keyrings/forgeshelf.asc] ${API}/apt stable main" > /etc/apt/sources.list.d/forgeshelf.list
    apt-get update
    ${PLANT}
    apt-get install -y ${PACKAGE}
    ${CHECKS}
    ${MARKERS}
    apt-get purge -y ${PACKAGE}
    ! test -e /usr/bin/${PACKAGE}
    ${UNMARKED}
  `;
}

function dnfScript(): string {
  return `
    dnf -y -q install systemd >/dev/null
    printf '[forgeshelf]\\nname=Forgeshelf\\nbaseurl=${API}/rpm/stable\\nrepo_gpgcheck=1\\ngpgcheck=0\\ngpgkey=${API}/rpm/public.key\\nenabled=1\\n' > /etc/yum.repos.d/forgeshelf.repo
    ${PLANT}
    dnf -y install ${PACKAGE}
    ${CHECKS}
    ${MARKERS}
    dnf -y remove ${PACKAGE}
    ! test -e /usr/bin/${PACKAGE}
    ${UNMARKED}
  `;
}

function pacmanScript(fingerprint: string): string {
  return `
    pacman -Syu --noconfirm --needed systemd >/dev/null
    pacman-key --init >/dev/null 2>&1
    curl -fsS ${API}/arch/public.key | pacman-key --add - >/dev/null
    pacman-key --lsign-key ${fingerprint} >/dev/null
    printf '\\n[forgeshelf]\\nSigLevel = PackageNever DatabaseRequired\\nServer = ${API}/arch/stable/$arch\\n' >> /etc/pacman.conf
    ${PLANT}
    pacman -Sy --noconfirm ${PACKAGE}
    ${CHECKS}
    ${MARKERS}
    pacman -R --noconfirm ${PACKAGE}
    ! test -e /usr/bin/${PACKAGE}
    ${UNMARKED}
  `;
}

/** fzf on Alpine: its user, directory and OpenRC script, with OpenRC. */
function apkOpenrcScript(keyName: string): string {
  return `
    apk add -q openrc
    # OpenRC did not boot this container: let rc-service work all the same.
    mkdir -p /run/openrc && touch /run/openrc/softlevel
    wget -qO /etc/apk/keys/${keyName}.rsa.pub ${API}/alpine/${keyName}.rsa.pub
    echo '${API}/alpine/stable' >> /etc/apk/repositories
    apk update
    ${PLANT}
    apk add ${PACKAGE}
    ${PACKAGE} --version
    getent passwd ${PACKAGE}
    test "$(stat -c '%U:%G %a' /var/log/${PACKAGE})" = "${PACKAGE}:${PACKAGE} 750"
    test "$(stat -c '%U:%G %a' /var/lib/${PACKAGE})" = "${PACKAGE}:${PACKAGE} 750"
    test -x /etc/init.d/${PACKAGE}
    rc-service ${PACKAGE} describe
    ${MARKERS}
    apk del ${PACKAGE}
    ! test -e /usr/bin/${PACKAGE}
    ${UNMARKED}
  `;
}

function apkScript(keyName: string): string {
  return `
    wget -qO /etc/apk/keys/${keyName}.rsa.pub ${API}/alpine/${keyName}.rsa.pub
    echo '${API}/alpine/stable' >> /etc/apk/repositories
    apk update
    apk add ${ALPINE_PACKAGE}
    ${ALPINE_PACKAGE} --version
    apk del ${ALPINE_PACKAGE}
    ! test -e /usr/bin/${ALPINE_PACKAGE}
  `;
}

type Build = { format: string | null; status: string; name?: string; error?: string; reason?: string };

async function waitForBuilds(session: string, id: string, formats: string[]) {
  const deadline = Date.now() + BUILD_TIMEOUT_MS;
  for (;;) {
    const builds = await api<Build[]>(`/api/v1/sources/${id}/builds`, { token: session });
    console.log(builds.map((b) => `${b.format ?? '-'}: ${b.status} ${b.name ?? b.error ?? b.reason ?? ''}`).join(' · '));
    const failed = builds.find((b) => b.status === 'failed');
    if (failed) throw new Error(`build failed: ${failed.error}`);
    const built = (format: string) => builds.some((b) => b.format === format && b.status === 'built');
    if (formats.every(built)) return;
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
    const ready = ['apt', 'rpm', 'arch', 'alpine'].map(
      (f) => shelves.find((s) => s.format === f)!.channels.stable,
    );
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
    body: JSON.stringify({ ...SOURCE, formats: ['deb', 'rpm', 'arch', 'alpine'], architectures: ['amd64'], keepReleases: 1 }),
  });
  await api(`/api/v1/sources/${source.id}/recipe`, {
    method: 'PUT',
    token: session,
    body: JSON.stringify(RECIPE),
  });
  log(`watching ${ALPINE_SOURCE.owner}/${ALPINE_SOURCE.repo} with a recipe for Alpine`);
  const alpineSource = await api<{ id: string }>('/api/v1/sources', {
    method: 'POST',
    token: session,
    body: JSON.stringify({ ...ALPINE_SOURCE, formats: ['alpine'], architectures: ['amd64'], keepReleases: 1 }),
  });
  await api(`/api/v1/sources/${alpineSource.id}/recipe`, {
    method: 'PUT',
    token: session,
    body: JSON.stringify(ALPINE_RECIPE),
  });
  // The Alpine and Arch shelves start private.
  const shelves = await api<{ id: string; format: string }[]>('/api/v1/shelves', { token: session });
  for (const shelf of shelves.filter((s) => s.format === 'arch' || s.format === 'alpine')) {
    await api(`/api/v1/shelves/${shelf.id}/visibility`, {
      method: 'PUT',
      token: session,
      body: JSON.stringify({ visibility: 'public' }),
    });
  }
  await waitForBuilds(session, source.id, ['deb', 'rpm', 'arch', 'alpine']);
  await waitForBuilds(session, alpineSource.id, ['alpine']);
  await waitForPublication(session);
  const key = await api<{ fingerprint: string; fdroid: { fingerprint: string } }>('/api/v1/signing-key');

  log('apt on Debian 13');
  await container(DEBIAN, aptScript());
  log(`apt on Ubuntu ${tag(UBUNTU)}`);
  await container(UBUNTU, aptScript());
  log('dnf on Fedora 45');
  await container(FEDORA, dnfScript());
  log('pacman on Arch Linux');
  await container(ARCH, pacmanScript(key.fingerprint));
  log(`apk on Alpine ${tag(ALPINE)}`);
  // The key name the Repositories page shows (services/formats.ts).
  const alpineKey = `forgeshelf-${key.fdroid.fingerprint.slice(0, 8)}`;
  await container(ALPINE, apkScript(alpineKey), 'sh');
  log(`apk and OpenRC on Alpine ${tag(ALPINE)}`);
  await container(ALPINE, apkOpenrcScript(alpineKey), 'sh');
  log('every distribution installed the built package');
} catch (e) {
  console.error(`\nFAILED: ${(e as Error).message}\nbackend log: ${join(work, 'backend.log')}`);
  backend.kill();
  process.exit(1);
}
backend.kill();
await backend.exited;
rmSync(work, { recursive: true, force: true });
