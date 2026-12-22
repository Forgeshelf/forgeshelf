// End-to-end check of a Forgejo forge: a real Forgejo in podman holds a
// private repository whose release has a .deb, an Alpine package, an Arch
// package and a SHA256SUMS file. Forgeshelf, given the forge and a token,
// polls the release, takes the SHA-256 from the checksum file, indexes the
// packages and serves them from its apt, Alpine and pacman repositories,
// downloading them through the token. Real apk and pacman install them.
//
// Needs podman. Run with `task test:forgejo`.

import { spawn } from 'bun';
import { createHash } from 'node:crypto';
import { gzipSync } from 'node:zlib';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const PORT = Number(process.env.FORGEJO_E2E_PORT ?? 18097);
const FORGEJO_PORT = Number(process.env.FORGEJO_E2E_FORGEJO_PORT ?? 13300);
const API = `http://127.0.0.1:${PORT}`;
const FORGEJO = `http://127.0.0.1:${FORGEJO_PORT}`;
const IMAGE = 'codeberg.org/forgejo/forgejo:11';
const CONTAINER = 'forgeshelf-forgejo-e2e';
const USER = 'fsadmin';
const PASSWORD = 'forgejo-e2e-password';
const ROOT_PASSWORD = 'forgejo-e2e-root-password';
const PACKAGE = 'forgeshelf-forgejo-e2e';

function log(message: string) {
  console.log(`\n=== ${message}`);
}

function check(condition: unknown, message: string) {
  if (!condition) throw new Error(message);
}

async function run(cmd: string[], cwd?: string) {
  const proc = spawn(cmd, { cwd, stdout: 'inherit', stderr: 'inherit' });
  if ((await proc.exited) !== 0) throw new Error(`failed: ${cmd.slice(0, 4).join(' ')}`);
}

/** An `ar` member: 60-byte header, data, padding to an even size. */
function arMember(name: string, data: Buffer): Buffer {
  const field = (v: string, n: number) => v.padEnd(n, ' ');
  const header = field(`${name}/`, 16) + field('0', 12) + field('0', 6) + field('0', 6) + field('100644', 8) + field(String(data.length), 10) + '`\n';
  return Buffer.concat([Buffer.from(header), data, data.length % 2 ? Buffer.from('\n') : Buffer.alloc(0)]);
}

/** A minimal .deb: control file and an empty data archive. */
async function buildDeb(dir: string): Promise<Buffer> {
  mkdirSync(join(dir, 'control'), { recursive: true });
  mkdirSync(join(dir, 'data'), { recursive: true });
  writeFileSync(
    join(dir, 'control', 'control'),
    `Package: ${PACKAGE}\nVersion: 1.0.0\nArchitecture: amd64\nMaintainer: Forgeshelf <e2e@example.org>\nDescription: Forgejo end-to-end package\n`
  );
  await run(['tar', 'czf', '../control.tar.gz', '--owner=0', '--group=0', '.'], join(dir, 'control'));
  await run(['tar', 'czf', '../data.tar.gz', '--owner=0', '--group=0', '.'], join(dir, 'data'));
  return Buffer.concat([
    Buffer.from('!<arch>\n'),
    arMember('debian-binary', Buffer.from('2.0\n')),
    arMember('control.tar.gz', readFileSync(join(dir, 'control.tar.gz'))),
    arMember('data.tar.gz', readFileSync(join(dir, 'data.tar.gz'))),
  ]);
}

/** A tar archive of `files` (512-byte headers, ustar). */
function tarHeader(name: string, size: number, type: string, mode: string): Buffer {
  const header = Buffer.alloc(512);
  header.write(name, 0);
  header.write(mode, 100);
  header.write('0000000\0', 108);
  header.write('0000000\0', 116);
  header.write(size.toString(8).padStart(11, '0') + '\0', 124);
  header.write('14000000000\0', 136);
  header.write('        ', 148);
  header.write(type, 156);
  header.write('ustar\0', 257);
  header.write('00', 263);
  let sum = 0;
  for (const b of header) sum += b;
  header.write(sum.toString(8).padStart(6, '0') + '\0 ', 148);
  return header;
}

const pad = (n: number) => Buffer.alloc((512 - (n % 512)) % 512);

/** A tar archive of `files`; regular files carry their SHA-1 in a PAX
 *  header, as abuild writes them (`APK-TOOLS.checksum.SHA1`). */
function tar(files: [string, Buffer][], segment: boolean, checksums = false): Buffer {
  const blocks: Buffer[] = [];
  for (const [name, data] of files) {
    const dir = name.endsWith('/');
    if (checksums && !dir) {
      const record = (body: string) => {
        // "<length> <body>\n", the length counting itself.
        let len = body.length + 3;
        while (`${len} ${body}\n`.length !== len) len++;
        return `${len} ${body}\n`;
      };
      const pax = Buffer.from(record(`APK-TOOLS.checksum.SHA1=${createHash('sha1').update(data).digest('hex')}`));
      blocks.push(tarHeader(`PaxHeaders/${name}`.slice(0, 99), pax.length, 'x', '0000644\0'), pax, pad(pax.length));
    }
    blocks.push(tarHeader(name, data.length, dir ? '5' : '0', dir ? '0000755\0' : '0000644\0'), data, pad(data.length));
  }
  // A segment has no end blocks: the next stream's entries follow on.
  if (!segment) blocks.push(Buffer.alloc(1024));
  return Buffer.concat(blocks);
}

/** An unsigned Alpine package, as abuild makes them but for the signature:
 *  control stream (.PKGINFO with the data stream's hash), data stream. */
function buildAlpine(name: string, version: string): Buffer {
  const content = Buffer.from('hello from forgeshelf\n');
  const data = gzipSync(
    tar(
      [
        ['usr/', Buffer.alloc(0)],
        ['usr/share/', Buffer.alloc(0)],
        [`usr/share/${name}/`, Buffer.alloc(0)],
        [`usr/share/${name}/hello.txt`, content],
      ],
      false,
      true
    )
  );
  const pkginfo = Buffer.from(
    `pkgname = ${name}\npkgver = ${version}\npkgdesc = Forgejo end-to-end package\nurl = https://example.org\n` +
      `builddate = 1700000000\nsize = ${content.length}\narch = x86_64\nlicense = MIT\norigin = ${name}\n` +
      `datahash = ${createHash('sha256').update(data).digest('hex')}\n`
  );
  return Buffer.concat([gzipSync(tar([['.PKGINFO', pkginfo]], true)), data]);
}

/** An Arch package: .PKGINFO first, then the files, zstd-compressed. */
function buildArch(name: string, version: string): Buffer {
  const content = Buffer.from('hello from forgeshelf\n');
  const pkginfo = Buffer.from(
    `pkgname = ${name}\npkgbase = ${name}\npkgver = ${version}\npkgdesc = Forgejo end-to-end package\n` +
      `url = https://example.org\nbuilddate = 1700000000\npackager = Forgeshelf <e2e@example.org>\n` +
      `size = ${content.length}\narch = any\nlicense = MIT\n`
  );
  return Buffer.from(
    Bun.zstdCompressSync(
      tar(
        [
          ['.PKGINFO', pkginfo],
          ['usr/', Buffer.alloc(0)],
          ['usr/share/', Buffer.alloc(0)],
          [`usr/share/${name}/`, Buffer.alloc(0)],
          [`usr/share/${name}/hello.txt`, content],
        ],
        false
      )
    )
  );
}

async function forgejo(method: string, path: string, body?: unknown, auth = `token ${token}`) {
  const resp = await fetch(`${FORGEJO}/api/v1${path}`, {
    method,
    headers: { Authorization: auth, 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (!resp.ok) throw new Error(`Forgejo ${method} ${path}: ${resp.status} ${await resp.text()}`);
  return resp.json();
}

async function upload(releaseId: number, name: string, data: Buffer) {
  const form = new FormData();
  form.append('attachment', new Blob([data]), name);
  const resp = await fetch(`${FORGEJO}/api/v1/repos/${USER}/tool/releases/${releaseId}/assets?name=${name}`, {
    method: 'POST',
    headers: { Authorization: `token ${token}` },
    body: form,
  });
  if (!resp.ok) throw new Error(`upload ${name}: ${resp.status} ${await resp.text()}`);
}

let token = '';
const work = mkdtempSync(join(tmpdir(), 'forgeshelf-forgejo-'));
let backend: ReturnType<typeof spawn> | undefined;

try {
  log('starting Forgejo');
  await run([
    'podman', 'run', '-d', '--rm', '--name', CONTAINER, '-p', `127.0.0.1:${FORGEJO_PORT}:3000`,
    '-e', 'FORGEJO__security__INSTALL_LOCK=true',
    '-e', 'FORGEJO__database__DB_TYPE=sqlite3',
    '-e', `FORGEJO__server__ROOT_URL=${FORGEJO}/`,
    IMAGE,
  ]);
  for (let i = 0; ; i++) {
    try {
      if ((await fetch(`${FORGEJO}/api/v1/version`)).ok) break;
    } catch {}
    if (i > 120) throw new Error('Forgejo did not start');
    await Bun.sleep(500);
  }
  await run([
    'podman', 'exec', '-u', 'git', CONTAINER, 'forgejo', 'admin', 'user', 'create', '--admin',
    '--username', USER, '--password', PASSWORD, '--email', 'e2e@example.org', '--must-change-password=false',
  ]);
  const basic = `Basic ${Buffer.from(`${USER}:${PASSWORD}`).toString('base64')}`;
  token = (await forgejo('POST', `/users/${USER}/tokens`, { name: 'e2e', scopes: ['write:repository', 'write:user'] }, basic)).sha1;

  log('a private repository with a release: .deb and SHA256SUMS');
  await forgejo('POST', '/user/repos', { name: 'tool', private: true, auto_init: true, default_branch: 'main' });
  const release = await forgejo('POST', `/repos/${USER}/tool/releases`, { tag_name: 'v1.0.0', name: 'v1.0.0', target_commitish: 'main' });
  const deb = await buildDeb(join(work, 'deb'));
  const sha = createHash('sha256').update(deb).digest('hex');
  const debName = `${PACKAGE}_1.0.0_amd64.deb`;
  const alpineName = `${PACKAGE}-1.0.0-r0.apk`;
  const alpine = buildAlpine(PACKAGE, '1.0.0-r0');
  const alpineSha = createHash('sha256').update(alpine).digest('hex');
  await upload(release.id, debName, deb);
  await upload(release.id, alpineName, alpine);
  // An AppImage: an ELF header with the AppImage magic is all Forgeshelf reads.
  const appimageName = `Forgeshelf_E2E-1.0.0-x86_64.AppImage`;
  const appimage = Buffer.alloc(4096, 0x41);
  Buffer.from([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1, 0, 0x41, 0x49, 2]).copy(appimage, 0);
  appimage.writeUInt16LE(0x3e, 18);
  const appimageSha = createHash('sha256').update(appimage).digest('hex');
  await upload(release.id, appimageName, appimage);
  const archName = `${PACKAGE}-1.0.0-1-any.pkg.tar.zst`;
  const arch = buildArch(PACKAGE, '1.0.0-1');
  const archSha = createHash('sha256').update(arch).digest('hex');
  await upload(release.id, archName, arch);
  await upload(
    release.id,
    'SHA256SUMS',
    Buffer.from(
      `${sha}  ${debName}\n${alpineSha}  ${alpineName}\n${archSha}  ${archName}\n${appimageSha}  ${appimageName}\n`
    )
  );

  log('starting Forgeshelf with the forge');
  backend = spawn(['cargo', 'run', '-q', '-p', 'shelf-http'], {
    env: {
      ...process.env,
      DATABASE_URL: `sqlite://${join(work, 'forgeshelf.db')}?mode=rwc`,
      JWT_SECRET: 'forgejo-e2e-secret-forgejo-e2e-secret-xx',
      BIND_ADDR: `127.0.0.1:${PORT}`,
      FORGESHELF_STORAGE_PATH: join(work, 'cache'),
      FORGESHELF_ADMIN_USERNAME: 'root',
      FORGESHELF_ADMIN_PASSWORD: ROOT_PASSWORD,
      FORGESHELF_FORGES: 'local',
      FORGESHELF_FORGE_LOCAL_KIND: 'forgejo',
      FORGESHELF_FORGE_LOCAL_URL: FORGEJO,
      FORGESHELF_FORGE_LOCAL_TOKEN: token,
      RUST_LOG: process.env.RUST_LOG ?? 'info',
    },
    stdout: Bun.file(join(work, 'backend.log')),
    stderr: Bun.file(join(work, 'backend.log')),
  });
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
    body: JSON.stringify({ username: 'root', password: ROOT_PASSWORD }),
  });
  const cookie = (login.headers.getSetCookie().find((c) => c.startsWith('forgeshelf_session=')) ?? '').split(';')[0];
  const api = async (method: string, path: string, body?: unknown) => {
    const resp = await fetch(`${API}${path}`, {
      method,
      headers: { Cookie: cookie, 'X-Forgeshelf-Csrf': '1', 'Content-Type': 'application/json' },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    if (!resp.ok) throw new Error(`${method} ${path}: ${resp.status} ${await resp.text()}`);
    return resp.json();
  };
  // The default shelves of the formats added after apt, rpm and F-Droid start private.
  for (const shelf of await api('GET', '/api/v1/shelves')) {
    if (shelf.slug === 'default' && ['alpine', 'arch', 'appimage'].includes(shelf.format)) {
      check(shelf.visibility === 'private', `${shelf.format}: default shelf not private`);
      await api('PUT', `/api/v1/shelves/${shelf.id}/visibility`, { visibility: 'public' });
    }
  }
  const forges = await api('GET', '/api/v1/forges');
  check(forges.some((f: any) => f.name === 'local' && f.kind === 'forgejo'), `forges: ${JSON.stringify(forges)}`);

  log('preview and source');
  const preview = await api('GET', `/api/v1/forge/preview?owner=${USER}&repo=tool&forge=local`);
  console.log(JSON.stringify(preview.assets));
  check(preview.assets.some((a: any) => a.name === debName && a.verifiable && a.format === 'deb'), 'preview: .deb not verifiable');
  check(preview.private === true, `preview: repository not private (${preview.private})`);
  const fields = { owner: USER, repo: 'tool', formats: ['deb', 'alpine', 'arch', 'appimage'] };
  const source = await api('POST', '/api/v1/sources', { forge: 'local', ...fields });
  check(source.private === true, 'source of a private repository not private');
  // Published anonymously by the default shelves on purpose, from here on.
  await api('PUT', `/api/v1/sources/${source.id}`, { ...fields, private: false });

  log('waiting for the package in the apt repository');
  let packages = '';
  for (let i = 0; i < 120; i++) {
    const resp = await fetch(`${API}/apt/dists/stable/main/binary-amd64/Packages`);
    packages = resp.ok ? await resp.text() : '';
    if (packages.includes(`Package: ${PACKAGE}`)) break;
    await Bun.sleep(1000);
  }
  check(packages.includes(`Package: ${PACKAGE}`), `not published; source: ${JSON.stringify(await api('GET', `/api/v1/sources/${source.id}`))}`);
  check(packages.includes(`SHA256: ${sha}`), 'Packages: wrong SHA-256');
  const filename = /^Filename: (.+)$/m.exec(packages)![1];

  log(`downloading ${filename} through Forgeshelf (private asset, token)`);
  const got = Buffer.from(await (await fetch(`${API}/apt/${filename}`)).arrayBuffer());
  check(createHash('sha256').update(got).digest('hex') === sha, `downloaded bytes differ (${got.length} bytes)`);

  log('Alpine: apk installs the package');
  const key = await api('GET', '/api/v1/signing-key');
  const keyName = `forgeshelf-${key.fdroid.fingerprint.slice(0, 8)}`;
  for (let i = 0; i < 60; i++) {
    if ((await fetch(`${API}/alpine/stable/x86_64/APKINDEX.tar.gz`)).ok) break;
    await Bun.sleep(1000);
  }
  await run([
    'podman', 'run', '--rm', '--network', 'host', 'docker.io/library/alpine:3.25', 'sh', '-euc',
    `wget -qO /etc/apk/keys/${keyName}.rsa.pub ${API}/alpine/${keyName}.rsa.pub
     echo '${API}/alpine/stable' > /etc/apk/repositories
     apk update
     apk add ${PACKAGE}
     cat /usr/share/${PACKAGE}/hello.txt
     apk info -e ${PACKAGE}`,
  ]);

  log('Arch: pacman installs the package');
  for (let i = 0; i < 60; i++) {
    if ((await fetch(`${API}/arch/stable/x86_64/forgeshelf.db`)).ok) break;
    await Bun.sleep(1000);
  }
  await run([
    'podman', 'run', '--rm', '--network', 'host', 'docker.io/library/archlinux:latest', 'bash', '-euo', 'pipefail', '-c',
    `pacman-key --init >/dev/null
     curl -fsSL ${API}/arch/public.key | pacman-key --add -
     pacman-key --lsign-key ${key.fingerprint}
     printf '\n[forgeshelf]\nSigLevel = PackageNever DatabaseRequired\nServer = ${API}/arch/stable/$arch\n' >> /etc/pacman.conf
     pacman -Sy --noconfirm ${PACKAGE}
     cat /usr/share/${PACKAGE}/hello.txt
     pacman -Qi ${PACKAGE} | grep -E '^(Name|Version)'`,
  ]);

  log('AppImage: the index and the stable address of the newest one');
  let index: any = null;
  for (let i = 0; i < 60; i++) {
    const resp = await fetch(`${API}/appimage/stable/index.json`);
    index = resp.ok ? await resp.json() : null;
    if (index?.appImages?.length) break;
    await Bun.sleep(1000);
  }
  console.log(JSON.stringify(index.appImages[0]));
  check(index.appImages[0].name === 'Forgeshelf-E2E' && index.appImages[0].arch === 'x86_64', 'AppImage index');
  const latest = Buffer.from(await (await fetch(`${API}/appimage/stable/latest/Forgeshelf-E2E-x86_64.AppImage`)).arrayBuffer());
  check(createHash('sha256').update(latest).digest('hex') === appimageSha, 'latest AppImage bytes differ');

  log('served private Forgejo packages through apt, apk, pacman and AppImage');
} catch (e) {
  console.error(`\nFAILED: ${(e as Error).message}\nbackend log: ${join(work, 'backend.log')}`);
  backend?.kill();
  await run(['podman', 'rm', '-f', CONTAINER]).catch(() => undefined);
  process.exit(1);
}
backend?.kill();
await backend?.exited;
await run(['podman', 'rm', '-f', CONTAINER]).catch(() => undefined);
rmSync(work, { recursive: true, force: true });
