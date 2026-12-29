// End-to-end check of LDAP sign-in against a real directory: lldap in a
// podman container. Its administrator (in group lldap_admin) and a user
// bob created here sign in through Forgeshelf's password form; group
// rules give the administrator role; carol, found by uid or email, is
// throttled per directory entry whatever name she types, until unlocked;
// bob, removed from the directory, is disabled by the account check.
//
// Needs podman. Run with `task test:ldap`.

import { spawn } from 'bun';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const PORT = Number(process.env.LDAP_E2E_PORT ?? 18096);
const LDAP_PORT = Number(process.env.LDAP_E2E_LDAP_PORT ?? 13890);
const WEB_PORT = Number(process.env.LDAP_E2E_WEB_PORT ?? 17171);
const API = `http://127.0.0.1:${PORT}`;
const LLDAP_WEB = `http://127.0.0.1:${WEB_PORT}`;
const LLDAP = 'docker.io/lldap/lldap:stable';
const CONTAINER = 'forgeshelf-ldap-e2e-lldap';
const BASE_DN = 'dc=example,dc=org';
const LDAP_ADMIN_PASSWORD = 'ldap-e2e-admin-password';
const BOB_PASSWORD = 'ldap-e2e-bob-password';
const CAROL_PASSWORD = 'ldap-e2e-carol-password';
const ROOT_PASSWORD = 'ldap-e2e-root-password';

function log(message: string) {
  console.log(`\n=== ${message}`);
}

function check(condition: boolean, message: string) {
  if (!condition) throw new Error(message);
}

async function run(cmd: string[]) {
  const proc = spawn(cmd, { stdout: 'inherit', stderr: 'inherit' });
  if ((await proc.exited) !== 0) throw new Error(`failed: ${cmd.slice(0, 4).join(' ')}`);
}

/** Signs in through the password form; returns the status and the session cookie. */
async function signIn(username: string, password: string): Promise<{ status: number; cookie: string; body: any }> {
  const resp = await fetch(`${API}/api/v1/auth/login`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ username, password }),
  });
  const cookie = (resp.headers.getSetCookie().find((c) => c.startsWith('forgeshelf_session=')) ?? '').split(';')[0];
  const body = resp.status === 200 ? await resp.json() : await resp.text();
  return { status: resp.status, cookie, body };
}

async function api(cookie: string, method: string, path: string, body?: unknown) {
  const resp = await fetch(`${API}${path}`, {
    method,
    headers: { Cookie: cookie, 'X-Forgeshelf-Csrf': '1', 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (!resp.ok) throw new Error(`${method} ${path}: ${resp.status} ${await resp.text()}`);
  return resp.status === 204 ? null : resp.json();
}

/** A GraphQL call to lldap as its administrator. */
async function lldap(query: string, variables: Record<string, unknown> = {}) {
  const login = await fetch(`${LLDAP_WEB}/auth/simple/login`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ username: 'admin', password: LDAP_ADMIN_PASSWORD }),
  });
  const { token } = await login.json();
  const resp = await fetch(`${LLDAP_WEB}/api/graphql`, {
    method: 'POST',
    headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' },
    body: JSON.stringify({ query, variables }),
  });
  const answer = await resp.json();
  if (answer.errors) throw new Error(`lldap: ${JSON.stringify(answer.errors)}`);
  return answer.data;
}

const work = mkdtempSync(join(tmpdir(), 'forgeshelf-ldap-'));
const backend = spawn(['cargo', 'run', '-q', '-p', 'shelf-http'], {
  env: {
    ...process.env,
    DATABASE_URL: `sqlite://${join(work, 'forgeshelf.db')}?mode=rwc`,
    JWT_SECRET: 'ldap-e2e-secret-ldap-e2e-secret-xxxxxx',
    BIND_ADDR: `127.0.0.1:${PORT}`,
    FORGESHELF_POLLING: '0',
    FORGESHELF_STORAGE_PATH: join(work, 'cache'),
    FORGESHELF_ADMIN_USERNAME: 'root',
    FORGESHELF_ADMIN_PASSWORD: ROOT_PASSWORD,
    FORGESHELF_LDAP_URL: `ldap://127.0.0.1:${LDAP_PORT}`,
    // lldap serves plain LDAP in this test: never in production.
    FORGESHELF_LDAP_INSECURE: '1',
    FORGESHELF_LDAP_BIND_DN: `uid=admin,ou=people,${BASE_DN}`,
    FORGESHELF_LDAP_BIND_PASSWORD: LDAP_ADMIN_PASSWORD,
    FORGESHELF_LDAP_USER_BASE: `ou=people,${BASE_DN}`,
    // Test only: lldap users cannot change their mail here; never match a
    // self-service attribute in production (see configuration.md).
    FORGESHELF_LDAP_USER_FILTER: '(&(objectClass=person)(|(uid={username})(mail={username})))',
    FORGESHELF_LDAP_NAME: 'Example LDAP',
    FORGESHELF_LDAP_AUTO_CREATE: '1',
    RUST_LOG: process.env.RUST_LOG ?? 'info',
  },
  stdout: Bun.file(join(work, 'backend.log')),
  stderr: Bun.file(join(work, 'backend.log')),
});

try {
  log('starting lldap');
  await run([
    'podman', 'run', '-d', '--rm', '--name', CONTAINER,
    '-p', `127.0.0.1:${LDAP_PORT}:3890`, '-p', `127.0.0.1:${WEB_PORT}:17170`,
    '-e', 'LLDAP_JWT_SECRET=ldap-e2e-jwt-secret-ldap-e2e-jwt-secret',
    '-e', 'LLDAP_KEY_SEED=ldap-e2e-key-seed',
    '-e', `LLDAP_LDAP_BASE_DN=${BASE_DN}`,
    '-e', `LLDAP_LDAP_USER_PASS=${LDAP_ADMIN_PASSWORD}`,
    LLDAP,
  ]);
  for (let i = 0; ; i++) {
    try {
      if ((await fetch(`${LLDAP_WEB}/health`)).ok) break;
    } catch {}
    if (i > 120) throw new Error('lldap did not start');
    await Bun.sleep(500);
  }

  log('creating bob in the directory');
  await lldap('mutation($u: CreateUserInput!) { createUser(user: $u) { id } }', {
    u: { id: 'bob', email: 'bob@example.org', displayName: 'Bob Builder' },
  });
  await run([
    'podman', 'exec', CONTAINER, '/app/lldap_set_password', '--base-url', 'http://localhost:17170',
    '--admin-username', 'admin', '--admin-password', LDAP_ADMIN_PASSWORD, '--username', 'bob', '--password', BOB_PASSWORD,
  ]);

  await lldap('mutation($u: CreateUserInput!) { createUser(user: $u) { id } }', {
    u: { id: 'carol', email: 'carol@example.org', displayName: 'Carol' },
  });
  await run([
    'podman', 'exec', CONTAINER, '/app/lldap_set_password', '--base-url', 'http://localhost:17170',
    '--admin-username', 'admin', '--admin-password', LDAP_ADMIN_PASSWORD, '--username', 'carol', '--password', CAROL_PASSWORD,
  ]);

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
  check(providers.directory === 'Example LDAP', `providers: ${JSON.stringify(providers)}`);

  log('group rule: lldap_admin, by its DN, gives the administrator role');
  const root = await signIn('root', ROOT_PASSWORD);
  check(root.status === 200, `root sign-in: ${root.status}`);
  const short = await fetch(`${API}/api/v1/group-rules`, {
    method: 'POST',
    headers: { Cookie: root.cookie, 'X-Forgeshelf-Csrf': '1', 'Content-Type': 'application/json' },
    body: JSON.stringify({ provider: 'ldap', group: 'lldap_admin', role: 'admin' }),
  });
  check(short.status === 400, `rule on a short name: ${short.status}`);
  await api(root.cookie, 'POST', '/api/v1/group-rules', {
    provider: 'ldap',
    group: `cn=lldap_admin,ou=groups,${BASE_DN}`,
    role: 'admin',
  });

  log('the directory administrator signs in');
  const admin = await signIn('admin', LDAP_ADMIN_PASSWORD);
  check(admin.status === 200, `admin sign-in: ${admin.status} ${admin.body}`);
  console.log(JSON.stringify(admin.body.user));
  check(admin.body.user.role === 'admin' && admin.body.user.provider === 'ldap', 'admin: role or provider');

  log('bob signs in, then fails with a wrong or empty password');
  const bob = await signIn('bob', BOB_PASSWORD);
  check(bob.status === 200, `bob sign-in: ${bob.status} ${bob.body}`);
  check(bob.body.user.role === 'user' && bob.body.user.displayName === 'Bob Builder', 'bob: role or name');
  check((await signIn('bob', 'wrong password')).status === 401, 'wrong password accepted');
  check((await signIn('bob', '')).status === 401, 'empty password accepted');
  check((await signIn('nobody', 'whatever')).status === 401, 'unknown user accepted');

  log('carol: failures under her uid lock her entry, also under her email, until unlocked');
  const carol = await signIn('carol', CAROL_PASSWORD);
  check(carol.status === 200, `carol sign-in: ${carol.status} ${carol.body}`);
  for (let i = 0; i < 5; i++) {
    const attempt = await signIn('carol', 'wrong password');
    check(attempt.status === 401, `carol wrong password ${i}: ${attempt.status}`);
  }
  // The email has no failures of its own, and the entry never accepted it,
  // so an unlock does not know it: only the entry refuses it, and its
  // refusals must cost the address, not the email.
  for (let i = 0; i < 6; i++) {
    const attempt = await signIn('carol@example.org', i === 0 ? CAROL_PASSWORD : 'wrong password');
    check(attempt.status === 429, `entry not throttled under the email (${i}): ${attempt.status}`);
  }
  const users: any[] = await api(root.cookie, 'GET', '/api/v1/users');
  const carolId = users.find((u) => u.username === 'carol').id;
  await api(root.cookie, 'POST', `/api/v1/users/${carolId}/unlock`);
  check((await signIn('carol@example.org', CAROL_PASSWORD)).status === 200, 'email still locked after unlock');
  check((await signIn('carol', CAROL_PASSWORD)).status === 200, 'uid still locked after unlock');

  log('bob leaves the directory: the check disables him');
  await lldap('mutation { deleteUser(userId: "bob") { ok } }');
  const report = await api(root.cookie, 'POST', '/api/v1/auth/ldap/check');
  console.log(JSON.stringify(report));
  check(report.checked === 3 && report.disabled.length === 1 && report.disabled[0] === 'bob', 'check report');
  const me = await fetch(`${API}/api/v1/auth/me`, { headers: { Cookie: bob.cookie } });
  check(me.status === 401, `bob's session still works: ${me.status}`);

  log('most accounts gone at once: the check changes nothing');
  for (const id of ['dave', 'erin']) {
    await lldap('mutation($u: CreateUserInput!) { createUser(user: $u) { id } }', {
      u: { id, email: `${id}@example.org`, displayName: id },
    });
    await run([
      'podman', 'exec', CONTAINER, '/app/lldap_set_password', '--base-url', 'http://localhost:17170',
      '--admin-username', 'admin', '--admin-password', LDAP_ADMIN_PASSWORD, '--username', id, '--password', CAROL_PASSWORD,
    ]);
    check((await signIn(id, CAROL_PASSWORD)).status === 200, `${id} sign-in`);
  }
  for (const id of ['carol', 'dave', 'erin']) {
    await lldap(`mutation { deleteUser(userId: "${id}") { ok } }`);
  }
  const refused = await fetch(`${API}/api/v1/auth/ldap/check`, {
    method: 'POST',
    headers: { Cookie: root.cookie, 'X-Forgeshelf-Csrf': '1' },
  });
  check(refused.status === 409, `check with most accounts gone: ${refused.status}`);
  const after: any[] = await api(root.cookie, 'GET', '/api/v1/users');
  check(
    after.filter((u) => ['carol', 'dave', 'erin'].includes(u.username)).every((u) => u.disabledAt === null),
    'accounts disabled by a refused check',
  );

  log('signed in through LDAP');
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
