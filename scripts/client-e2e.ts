// End-to-end check with the real package managers.
//
// Starts a Forgeshelf instance on a throw-away SQLite database, watches a
// real GitHub repository (cli/cli: .deb and .rpm), waits until both
// repositories are published, then installs the package with apt (Debian 13)
// and dnf (Fedora 43) in podman containers: anonymously, then with a read
// token once the repositories are private.
//
// Needs network access (GitHub, Debian and Fedora mirrors) and podman.
// Run with `task test:clients`.

import { spawn } from 'bun';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const PORT = Number(process.env.CLIENT_E2E_PORT ?? 18090);
const API = `http://127.0.0.1:${PORT}`;
const REPO = { owner: 'cli', repo: 'cli', binary: 'gh' };
const DEBIAN = 'docker.io/library/debian:13';
const FEDORA = 'registry.fedoraproject.org/fedora:43';
const PUBLISH_TIMEOUT_MS = 5 * 60_000;

function log(message: string) {
  console.log(`\n=== ${message}`);
}

/** `init.token`: the session cookie value, sent like the web front does. */
async function api<T>(path: string, init: RequestInit & { token?: string } = {}): Promise<T> {
  const headers = new Headers(init.headers);
  if (init.token) {
    headers.set('Cookie', `forgeshelf_session=${init.token}`);
    headers.set('X-Forgeshelf-Csrf', '1');
  }
  if (init.body) headers.set('Content-Type', 'application/json');
  const resp = await fetch(`${API}${path}`, { ...init, headers });
  if (!resp.ok) throw new Error(`${init.method ?? 'GET'} ${path}: ${resp.status} ${await resp.text()}`);
  return (resp.status === 204 ? undefined : await resp.json()) as T;
}

async function run(cmd: string[]): Promise<void> {
  const proc = spawn(cmd, { stdout: 'inherit', stderr: 'inherit' });
  if ((await proc.exited) !== 0) throw new Error(`failed: ${cmd.slice(0, 4).join(' ')} …`);
}

/** Runs a shell script in a container on the host network. */
function container(image: string, script: string): Promise<void> {
  return run(['podman', 'run', '--rm', '--network', 'host', image, 'bash', '-euo', 'pipefail', '-c', script]);
}

function aptScript(token?: string): string {
  return `
    apt-get update -qq && apt-get install -y -qq curl ca-certificates >/dev/null
    code=$(curl -s -o /dev/null -w '%{http_code}' ${API}/apt/dists/stable/InRelease)
    echo "anonymous InRelease: $code"
    ${token ? '[ "$code" = 401 ]' : '[ "$code" = 200 ]'}
    install -d /etc/apt/keyrings
    curl -fsS ${API}/apt/public.key -o /etc/apt/keyrings/forgeshelf.asc
    echo "deb [signed-by=/etc/apt/keyrings/forgeshelf.asc] ${API}/apt stable main" > /etc/apt/sources.list.d/forgeshelf.list
    ${
      token
        ? `# apt sends auth.conf credentials over plain http only when the machine
    # line names the scheme (see apt_auth.conf(5)).
    printf 'machine http://127.0.0.1:${PORT}\\nlogin token\\npassword ${token}\\n' > /etc/apt/auth.conf.d/forgeshelf.conf
    chmod 600 /etc/apt/auth.conf.d/forgeshelf.conf`
        : ''
    }
    apt-get update
    apt-cache policy ${REPO.binary}
    apt-cache policy ${REPO.binary} | grep -A1 '^  Candidate' | grep -q .
    apt-cache madison ${REPO.binary} | grep -q '127.0.0.1:${PORT}/apt'
    apt-get install -y ${REPO.binary}
    ${REPO.binary} --version
  `;
}

function dnfScript(token?: string): string {
  const credentials = token ? `username=token\npassword=${token}\n` : '';
  return `
    code=$(curl -s -o /dev/null -w '%{http_code}' ${API}/rpm/stable/repodata/repomd.xml)
    echo "anonymous repomd.xml: $code"
    ${token ? '[ "$code" = 401 ]' : '[ "$code" = 200 ]'}
    printf '[forgeshelf]\\nname=Forgeshelf\\nbaseurl=${API}/rpm/stable\\nrepo_gpgcheck=1\\ngpgcheck=0\\ngpgkey=${API}/rpm/public.key\\nenabled=1\\nskip_if_unavailable=0\\n${credentials.replaceAll('\n', '\\n')}' > /etc/yum.repos.d/forgeshelf.repo
    # Fedora's repositories stay enabled: they provide the dependencies.
    dnf -y install ${REPO.binary}
    origin=$(dnf -q repoquery --installed --qf '%{from_repo}' ${REPO.binary})
    echo "${REPO.binary} installed from: $origin"
    [ "$origin" = forgeshelf ]
    ${REPO.binary} --version
  `;
}

async function waitForPublication(session: string) {
  const deadline = Date.now() + PUBLISH_TIMEOUT_MS;
  for (;;) {
    const shelves = await api<
      { format: string; channels: { stable: { published: { packages: number } | null; pending: number } } }[]
    >('/api/v1/shelves', { token: session });
    const ready = ['apt', 'rpm'].map((f) => shelves.find((s) => s.format === f)!.channels.stable);
    console.log(ready.map((c, i) => `${['apt', 'rpm'][i]}: ${c.published?.packages ?? 0} published, ${c.pending} pending`).join(' · '));
    if (ready.every((c) => (c.published?.packages ?? 0) > 0 && c.pending === 0)) return;
    if (Date.now() > deadline) throw new Error('repositories not published in time');
    await Bun.sleep(3000);
  }
}

const work = mkdtempSync(join(tmpdir(), 'forgeshelf-clients-'));
const backend = spawn(['cargo', 'run', '-q', '-p', 'shelf-http'], {
  env: {
    ...process.env,
    DATABASE_URL: `sqlite://${join(work, 'forgeshelf.db')}?mode=rwc`,
    JWT_SECRET: 'client-e2e-secret-client-e2e-secret',
    BIND_ADDR: `127.0.0.1:${PORT}`,
    FORGESHELF_ADMIN_PASSWORD: 'admin',
    FORGESHELF_STORAGE_PATH: join(work, 'cache'),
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

  log(`watching ${REPO.owner}/${REPO.repo}, waiting for publication`);
  await api('/api/v1/sources', {
    method: 'POST',
    token: session,
    body: JSON.stringify({
      owner: REPO.owner,
      repo: REPO.repo,
      formats: ['deb', 'rpm'],
      architectures: ['amd64'],
      keepReleases: 1,
    }),
  });
  await waitForPublication(session);

  log('apt on Debian 13, anonymous');
  await container(DEBIAN, aptScript());
  log('dnf on Fedora 43, anonymous');
  await container(FEDORA, dnfScript());

  log('private repositories, read token');
  const shelves = await api<{ id: string; format: string }[]>('/api/v1/shelves', { token: session });
  for (const shelf of shelves.filter((s) => s.format !== 'fdroid')) {
    await api(`/api/v1/shelves/${shelf.id}/visibility`, {
      method: 'PUT',
      token: session,
      body: JSON.stringify({ visibility: 'private' }),
    });
  }
  const { secret } = await api<{ secret: string }>('/api/v1/read-tokens', {
    method: 'POST',
    token: session,
    body: JSON.stringify({ name: 'client-e2e', expiresInDays: 1 }),
  });

  log('apt on Debian 13, with the token');
  await container(DEBIAN, aptScript(secret));
  log('dnf on Fedora 43, with the token');
  await container(FEDORA, dnfScript(secret));

  log('all clients installed the package');
} catch (e) {
  console.error(`\nFAILED: ${(e as Error).message}\nbackend log: ${join(work, 'backend.log')}`);
  backend.kill();
  process.exit(1);
}
backend.kill();
await backend.exited;
rmSync(work, { recursive: true, force: true });
