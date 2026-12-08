// End-to-end check of the OpenID Connect sign-in against a real provider:
// Dex in a podman container with a static user. Starts Forgeshelf on a
// throw-away database, then signs in the way a browser does: start,
// Dex's login form, back to Forgeshelf with a session.
//
// Needs podman. Run with `task test:oidc`.

import { spawn } from 'bun';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const PORT = Number(process.env.OIDC_E2E_PORT ?? 18095);
const DEX_PORT = Number(process.env.OIDC_E2E_DEX_PORT ?? 15556);
const API = `http://127.0.0.1:${PORT}`;
const ISSUER = `http://127.0.0.1:${DEX_PORT}/dex`;
const DEX = 'ghcr.io/dexidp/dex:latest';
const CONTAINER = 'forgeshelf-oidc-e2e-dex';
const SECRET = 'oidc-e2e-client-secret';
// The bcrypt hash of "password", from Dex's example configuration.
const PASSWORD_HASH = '$2a$10$2b2cU8CPhOTaGrs1HRQuAueS7JTT5ZHsHSzYiFPm1leZck7Mc8T4W';

function log(message: string) {
  console.log(`\n=== ${message}`);
}

/** A tiny cookie jar: name=value per host. */
const jar = new Map<string, Map<string, string>>();
function remember(url: string, resp: Response) {
  const host = new URL(url).host;
  const cookies = jar.get(host) ?? new Map<string, string>();
  for (const line of resp.headers.getSetCookie()) {
    const [pair] = line.split(';');
    const i = pair.indexOf('=');
    cookies.set(pair.slice(0, i), pair.slice(i + 1));
  }
  jar.set(host, cookies);
}
function cookieHeader(url: string): string {
  const cookies = jar.get(new URL(url).host) ?? new Map();
  return [...cookies].filter(([, v]) => v !== '').map(([k, v]) => `${k}=${v}`).join('; ');
}

/** One request, without following redirects. */
async function request(url: string, init: RequestInit = {}): Promise<Response> {
  const headers = new Headers(init.headers);
  const cookie = cookieHeader(url);
  if (cookie) headers.set('Cookie', cookie);
  const resp = await fetch(url, { ...init, headers, redirect: 'manual' });
  remember(url, resp);
  return resp;
}

/** Follows redirects until a page or a Forgeshelf address. */
async function follow(url: string, stopAt: string): Promise<{ url: string; resp: Response }> {
  for (let i = 0; i < 10; i++) {
    const resp = await request(url);
    const location = resp.headers.get('location');
    if (resp.status < 300 || resp.status >= 400 || !location) return { url, resp };
    url = new URL(location, url).toString();
    if (url.startsWith(stopAt)) return { url, resp };
  }
  throw new Error('too many redirects');
}

const work = mkdtempSync(join(tmpdir(), 'forgeshelf-oidc-'));
writeFileSync(
  join(work, 'dex.yaml'),
  `issuer: "${ISSUER}"
storage:
  type: "memory"
web:
  http: "0.0.0.0:5556"
oauth2:
  skipApprovalScreen: true
enablePasswordDB: true
staticClients:
  - id: "forgeshelf"
    name: "Forgeshelf"
    secret: "${SECRET}"
    redirectURIs:
      - "${API}/api/v1/auth/oidc/callback"
staticPasswords:
  - email: "alice@example.org"
    hash: "${PASSWORD_HASH}"
    username: "alice"
    userID: "08a8684b-db88-4b73-90a9-3cd1661f5466"
`
);

async function run(cmd: string[]) {
  const proc = spawn(cmd, { stdout: 'inherit', stderr: 'inherit' });
  if ((await proc.exited) !== 0) throw new Error(`failed: ${cmd.slice(0, 3).join(' ')}`);
}

const backend = spawn(['cargo', 'run', '-q', '-p', 'shelf-http'], {
  env: {
    ...process.env,
    DATABASE_URL: `sqlite://${join(work, 'forgeshelf.db')}?mode=rwc`,
    JWT_SECRET: 'oidc-e2e-secret-oidc-e2e-secret-xxxxxx',
    BIND_ADDR: `127.0.0.1:${PORT}`,
    FORGESHELF_POLLING: '0',
    FORGESHELF_STORAGE_PATH: join(work, 'cache'),
    FORGESHELF_PUBLIC_URL: API,
    FORGESHELF_OIDC_ISSUER: ISSUER,
    FORGESHELF_OIDC_CLIENT_ID: 'forgeshelf',
    FORGESHELF_OIDC_CLIENT_SECRET: SECRET,
    FORGESHELF_OIDC_NAME: 'Dex',
    FORGESHELF_OIDC_AUTO_CREATE: '1',
    RUST_LOG: process.env.RUST_LOG ?? 'info',
  },
  stdout: Bun.file(join(work, 'backend.log')),
  stderr: Bun.file(join(work, 'backend.log')),
});

try {
  log('starting Dex');
  await run([
    'podman', 'run', '-d', '--rm', '--name', CONTAINER, '-p', `127.0.0.1:${DEX_PORT}:5556`,
    '-v', `${join(work, 'dex.yaml')}:/etc/dex/config.yaml:ro,Z`, DEX, 'dex', 'serve', '/etc/dex/config.yaml',
  ]);
  for (let i = 0; ; i++) {
    try {
      if ((await fetch(`${ISSUER}/.well-known/openid-configuration`)).ok) break;
    } catch {}
    if (i > 60) throw new Error('Dex did not start');
    await Bun.sleep(500);
  }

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
  const providers = await (await fetch(`${API}/api/v1/auth/providers`)).json();
  if (providers.providers[0]?.name !== 'Dex') throw new Error(`providers: ${JSON.stringify(providers)}`);

  log('signing in: Forgeshelf → Dex login form');
  const toDex = await request(`${API}/api/v1/auth/oidc/start?redirect=/sources`);
  const dexUrl = toDex.headers.get('location');
  if (toDex.status !== 302 || !dexUrl?.startsWith(ISSUER)) throw new Error(`start: ${toDex.status} ${dexUrl}`);
  const form = await follow(dexUrl, API);
  const html = await form.resp.text();
  const action = /<form[^>]*action="([^"]+)"/.exec(html)?.[1]?.replaceAll('&amp;', '&');
  if (!action) throw new Error(`no login form at ${form.url}:\n${html.slice(0, 500)}`);

  log('signing in: credentials → back to Forgeshelf');
  const posted = await request(new URL(action, form.url).toString(), {
    method: 'POST',
    headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
    body: new URLSearchParams({ login: 'alice@example.org', password: 'password' }),
  });
  const next = posted.headers.get('location');
  if (!next) throw new Error(`login: ${posted.status} ${(await posted.text()).slice(0, 300)}`);
  const back = await follow(new URL(next, action.startsWith('http') ? action : form.url).toString(), `${API}/login`);
  console.log(`landed on ${back.url}`);
  if (!back.url.startsWith(`${API}/login?sso=done&redirect=/sources`)) throw new Error(`callback: ${back.url}`);

  log('session');
  const resp = await request(`${API}/api/v1/auth/session`);
  const session = await resp.json();
  console.log(JSON.stringify(session));
  if (resp.status !== 200 || session.user?.username !== 'alice' || session.user?.provider !== 'oidc') {
    throw new Error('no session after sign-in');
  }

  log('signed in through Dex');
} catch (e) {
  console.error(`\nFAILED: ${(e as Error).message}\nbackend log: ${join(work, 'backend.log')}`);
  backend.kill();
  await run(['podman', 'rm', '-f', CONTAINER]).catch(() => undefined);
  process.exit(1);
}
backend.kill();
await backend.exited;
await run(['podman', 'rm', '-f', CONTAINER]).catch(() => undefined);
rmSync(work, { recursive: true, force: true });
