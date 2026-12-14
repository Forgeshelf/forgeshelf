// End-to-end check with the real package managers.
//
// Starts a Forgeshelf instance on a throw-away SQLite database, watches real
// GitHub repositories (cli/cli: .deb and .rpm; LibChecker: .apk), waits
// until the repositories are published, then in podman containers:
// installs the package with apt (Debian 13) and dnf (Fedora 45), reads the
// F-Droid repository with fdroidcl (index, then the APK) and checks the JAR
// signatures of the F-Droid index with the JVM against the published
// fingerprint. Anonymously, then with a read token once the repositories
// are private.
//
// Needs network access (GitHub, Debian, Fedora and Go mirrors) and podman.
// Run with `task test:clients`.

import { spawn } from 'bun';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const PORT = Number(process.env.CLIENT_E2E_PORT ?? 18090);
const API = `http://127.0.0.1:${PORT}`;
const REPO = { owner: 'cli', repo: 'cli', binary: 'gh' };
const APK = { owner: 'LibChecker', repo: 'LibChecker', id: 'com.absinthe.libchecker' };
const DEBIAN = 'docker.io/library/debian:13';
const GOLANG = 'docker.io/library/golang:1-trixie';
const JDK = 'docker.io/library/eclipse-temurin:27-jdk';
const FEDORA = 'registry.fedoraproject.org/fedora:45';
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

function aptScript(token?: string, suite = 'stable'): string {
  return `
    apt-get update -qq && apt-get install -y -qq curl ca-certificates >/dev/null
    code=$(curl -s -o /dev/null -w '%{http_code}' ${API}/apt/dists/stable/InRelease)
    echo "anonymous InRelease: $code"
    ${token ? '[ "$code" = 401 ]' : '[ "$code" = 200 ]'}
    install -d /etc/apt/keyrings
    curl -fsS ${API}/apt/public.key -o /etc/apt/keyrings/forgeshelf.asc
    echo "deb [signed-by=/etc/apt/keyrings/forgeshelf.asc] ${API}/apt ${suite} main" > /etc/apt/sources.list.d/forgeshelf.list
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

/** fdroidcl, a third-party F-Droid client: index, app details, download
 *  (it checks the APK size and SHA-256 against the index). */
function fdroidclScript(token?: string): string {
  const url = token ? `http://token:${token}@127.0.0.1:${PORT}/fdroid/repo` : `${API}/fdroid/repo`;
  return `
    code=$(curl -s -o /dev/null -w '%{http_code}' ${API}/fdroid/repo/index-v1.jar)
    echo "anonymous index-v1.jar: $code"
    ${token ? '[ "$code" = 401 ]' : '[ "$code" = 200 ]'}
    GOFLAGS=-buildvcs=false go install mvdan.cc/fdroidcl@latest 2>/dev/null
    export PATH="$PATH:$(go env GOPATH)/bin" XDG_CONFIG_HOME=/tmp/cfg XDG_CACHE_HOME=/tmp/cache
    mkdir -p /tmp/cfg/fdroidcl
    printf '[[repos]]\\nid = "forgeshelf"\\nurl = "${url}"\\nenabled = true\\n' > /tmp/cfg/fdroidcl/config.toml
    fdroidcl update
    fdroidcl show ${APK.id}
    ${
      token
        ? `# fdroidcl downloads from the address the index announces, without
    # the credentials of the repository URL (the F-Droid client sends them):
    # download with the token, and check the APK against the index.
    curl -fsS -u token:${token} ${API}/fdroid/repo/index-v1.json -o index.json
    apk=$(grep -o '"apkName":"[^"]*"' index.json | head -1 | cut -d'"' -f4)
    hash=$(grep -o '"hash":"[^"]*"' index.json | head -1 | cut -d'"' -f4)
    curl -fsS -u token:${token} "${API}/fdroid/repo/$apk" -o app.apk
    echo "$hash  app.apk" | sha256sum -c -`
        : `fdroidcl download ${APK.id}
    find /tmp/cache -name '*.apk' -exec ls -l {} +`
    }
  `;
}

/** The JVM's JAR verification (as Android's): every index entry signed
 *  by the certificate whose SHA-256 the API publishes. The JVM fetches the
 *  JARs itself (the image has no curl). */
function jarScript(fingerprint: string, token?: string): string {
  const auth = token ? `Basic ${Buffer.from(`token:${token}`).toString('base64')}` : '';
  return `
    cd /tmp
    cat > Verify.java <<'JAVA'
import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.nio.file.Path;
import java.security.MessageDigest;
import java.util.HexFormat;
import java.util.jar.JarFile;
public class Verify {
  public static void main(String[] args) throws Exception {
    var http = HttpClient.newHttpClient();
    for (String name : new String[] {"entry.jar", "index-v1.jar"}) {
      var req = HttpRequest.newBuilder(URI.create(args[1] + "/" + name));
      if (args.length > 2) req.header("Authorization", args[2]);
      var resp = http.send(req.build(), HttpResponse.BodyHandlers.ofFile(Path.of(name)));
      if (resp.statusCode() != 200) throw new Exception(name + ": HTTP " + resp.statusCode());
      try (JarFile jar = new JarFile(name, true)) {
        var entries = jar.entries();
        while (entries.hasMoreElements()) {
          var e = entries.nextElement();
          if (e.getName().startsWith("META-INF/")) continue;
          jar.getInputStream(e).readAllBytes();
          var certs = e.getCertificates();
          if (certs == null) throw new Exception(name + ": " + e.getName() + " is not signed");
          var fp = HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(certs[0].getEncoded()));
          if (!fp.equals(args[0])) throw new Exception(name + ": signed by " + fp);
          System.out.println(name + ": " + e.getName() + " signed by " + fp);
        }
      }
    }
  }
}
JAVA
    java Verify.java ${fingerprint} ${API}/fdroid/repo ${auth ? `'${auth}'` : ''}
  `;
}

async function waitForPublication(session: string) {
  const deadline = Date.now() + PUBLISH_TIMEOUT_MS;
  for (;;) {
    const shelves = await api<
      { format: string; channels: { stable: { published: { packages: number } | null; pending: number } } }[]
    >('/api/v1/shelves', { token: session });
    const formats = ['apt', 'rpm', 'fdroid'];
    const ready = formats.map((f) => shelves.find((s) => s.format === f)!.channels.stable);
    console.log(ready.map((c, i) => `${formats[i]}: ${c.published?.packages ?? 0} published, ${c.pending} pending`).join(' · '));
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
    // F-Droid clients download from the address the index announces.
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
  await api('/api/v1/sources', {
    method: 'POST',
    token: session,
    body: JSON.stringify({ owner: APK.owner, repo: APK.repo, formats: ['apk'], keepReleases: 1 }),
  });
  await waitForPublication(session);
  const { fdroid } = await api<{ fdroid: { fingerprint: string } }>('/api/v1/signing-key');

  log('apt on Debian 13, anonymous');
  await container(DEBIAN, aptScript());
  log('dnf on Fedora 45, anonymous');
  await container(FEDORA, dnfScript());
  log('apt on Debian 13, from a "prod" environment (re-signed suite)');
  const allShelves = await api<{ id: string; format: string }[]>('/api/v1/shelves', { token: session });
  const aptShelf = allShelves.find((s) => s.format === 'apt')!;
  await api(`/api/v1/shelves/${aptShelf.id}/environments`, {
    method: 'POST',
    token: session,
    body: JSON.stringify({ name: 'prod', channel: 'stable' }),
  });
  await container(DEBIAN, aptScript(undefined, 'prod'));
  log('fdroidcl, anonymous');
  await container(GOLANG, fdroidclScript());
  log('F-Droid index signatures (JVM), anonymous');
  await container(JDK, jarScript(fdroid.fingerprint));

  log('private repositories, read token');
  const shelves = await api<{ id: string; format: string }[]>('/api/v1/shelves', { token: session });
  for (const shelf of shelves) {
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
  log('dnf on Fedora 45, with the token');
  await container(FEDORA, dnfScript(secret));
  log('fdroidcl, with the token');
  await container(GOLANG, fdroidclScript(secret));
  log('F-Droid index signatures (JVM), with the token');
  await container(JDK, jarScript(fdroid.fingerprint, secret));

  log('all clients installed the package');
} catch (e) {
  console.error(`\nFAILED: ${(e as Error).message}\nbackend log: ${join(work, 'backend.log')}`);
  backend.kill();
  process.exit(1);
}
backend.kill();
await backend.exited;
rmSync(work, { recursive: true, force: true });
