import { expect, test } from '@playwright/test';

import { signIn, switchTo } from '../fixtures/ui';

// One test switches a repository to private: run them one after the other.
test.describe.configure({ mode: 'serial' });

test('repositories list one shelf per format and the signing key', async ({ page, request }) => {
  await signIn(page);
  await page.getByRole('link', { name: 'Repositories' }).click();
  await expect(page.getByRole('heading', { name: 'Repositories' })).toBeVisible();

  for (const format of ['apt', 'rpm', 'fdroid']) {
    await expect(page.getByTestId(`shelf-${format}`)).toBeVisible();
  }
  await expect(page.getByTestId('shelf-apt')).toContainText('Public');
  // Published at startup, even empty: clients get a valid repository.
  await expect(async () => {
    await page.reload();
    await expect(page.getByTestId('shelf-apt').getByTestId('published-stable')).toContainText('published', {
      timeout: 1000,
    });
  }).toPass({ timeout: 15_000 });

  // The fingerprint shown is the one of the public key served to clients.
  const key = await (await request.get('/api/v1/signing-key')).json();
  await expect(page.getByTestId('fingerprint')).toHaveText(key.fingerprint.replace(/(.{4})/g, '$1 ').trim());
  const armored = await (await request.get('/apt/public.key')).text();
  expect(armored).toContain('BEGIN PGP PUBLIC KEY BLOCK');

  // The address shown serves a signed, published repository.
  const url = await page.getByTestId('shelf-apt').getByTestId('url-stable').textContent();
  const inRelease = await request.get(`${url}/dists/stable/InRelease`);
  expect(inRelease.status()).toBe(200);
  expect(await inRelease.text()).toContain('Suite: stable');
  const rpmUrl = await page.getByTestId('shelf-rpm').getByTestId('url-stable').textContent();
  expect((await request.get(`${rpmUrl}/repodata/repomd.xml`)).status()).toBe(200);
});

test('installation commands point at the served repository and its key', async ({ page, request }) => {
  await signIn(page);
  await page.getByRole('link', { name: 'Repositories' }).click();
  const apt = page.getByTestId('install-apt');
  await apt.getByRole('button', { name: 'Install' }).click();
  const snippet = page.getByTestId('snippet-apt');
  await expect(snippet).toContainText('Suites: stable');
  const text = (await snippet.textContent()) ?? '';
  const keyUrl = /curl -fsSL (\S+)/.exec(text)?.[1];
  expect(keyUrl).toBeTruthy();
  expect(await (await request.get(keyUrl!)).text()).toContain('BEGIN PGP PUBLIC KEY BLOCK');
  const uri = /URIs: (\S+)/.exec(text)?.[1];
  expect((await request.get(`${uri}/dists/stable/InRelease`)).status()).toBe(200);

  await apt.getByTestId('install-prerelease').click();
  await expect(snippet).toContainText('Suites: prerelease');
});

test('the F-Droid card gives an address that serves the signed index', async ({ page, request }) => {
  await signIn(page);
  await page.getByRole('link', { name: 'Repositories' }).click();
  const fdroid = page.getByTestId('install-fdroid');
  await fdroid.getByRole('button', { name: 'Install' }).click();
  await expect(page.getByTestId('fdroid-qr').locator('svg')).toBeVisible();
  const address = (await page.getByTestId('snippet-fdroid').textContent()) ?? '';
  const key = await (await request.get('/api/v1/signing-key')).json();
  expect(address).toContain(`?fingerprint=${key.fdroid.fingerprint.toUpperCase()}`);
  const repo = address.split('?')[0];
  const entry = await request.get(`${repo}/entry.jar`);
  expect(entry.status()).toBe(200);
  expect(entry.headers()['content-type']).toBe('application/java-archive');
});

test('an environment pins the apt repository under its own suite', async ({ page, request }) => {
  const name = `prod${Date.now() % 100000}`;
  await signIn(page);
  await page.getByRole('link', { name: 'Repositories' }).click();
  await page.getByTestId('create-env-apt').click();
  await page.getByTestId('env-name').getByRole('textbox').fill(name);
  await page.getByTestId('save-env').click();
  await expect(page.getByTestId('snackbar')).toContainText(`Environment “${name}” created.`);
  const row = page.getByTestId(`env-apt-${name}`);
  await expect(row).toContainText('from stable');

  const release = await request.get(`/apt/dists/${name}/InRelease`);
  expect(release.status()).toBe(200);
  const text = await release.text();
  expect(text).toContain('BEGIN PGP SIGNED MESSAGE');
  expect(text).toContain(`Suite: ${name}`);

  await row.getByTestId('promote-env').click();
  await expect(page.getByTestId('snackbar')).toContainText('now serves the current channel snapshot');
  await expect(row.getByTestId('rollback-env')).toBeEnabled();
  await row.getByTestId('delete-env').click();
  await page.getByTestId('confirm').click();
  await expect(row).toHaveCount(0);
  expect((await request.get(`/apt/dists/${name}/InRelease`)).status()).toBe(404);
});

test('a repository is created, served under /s/ and deleted', async ({ page, request }) => {
  const slug = `team${Date.now() % 100000}`;
  await signIn(page);
  await page.getByRole('link', { name: 'Repositories' }).click();
  await page.getByTestId('create-shelf').click();
  // The address field takes its autofocus late: typed earlier, the name
  // could land in it.
  const slugField = page.getByTestId('shelf-slug').getByRole('textbox');
  await expect(slugField).toBeFocused();
  await slugField.fill(slug);
  await page.getByTestId('shelf-name').getByRole('textbox').fill('Team');
  await page.getByTestId('shelf-auto').getByRole('checkbox').check();
  await page.getByTestId('save-shelf').click();
  await expect(page.getByTestId('snackbar')).toContainText('Repository “Team” saved.');
  const card = page.getByTestId(`shelf-apt-${slug}`);
  await expect(card).toContainText(`/s/${slug}/apt`);

  const release = await request.get(`/s/${slug}/apt/dists/stable/InRelease`);
  expect(release.status()).toBe(200);
  expect(await release.text()).toContain('Suite: stable');

  await card.getByTestId('delete-shelf').click();
  await page.getByTestId('confirm').click();
  await expect(card).toHaveCount(0);
  expect((await request.get(`/s/${slug}/apt/dists/stable/InRelease`)).status()).toBe(404);
});

test('an administrator by grant creates and deletes a repository', async ({ page }) => {
  const CSRF = { 'X-Forgeshelf-Csrf': '1' };
  const stamp = Date.now();
  const username = `shelf-admin-${stamp}`;
  const password = 'e2e password';
  const slug = `granted${stamp % 100000}`;
  await signIn(page);
  const user = await page.request.post('/api/v1/users', { headers: CSRF, data: { username, password, role: 'user' } });
  expect(user.ok()).toBe(true);
  const { id } = (await user.json()) as { id: string };
  const grants = await page.request.put(`/api/v1/users/${id}/grants`, {
    headers: CSRF,
    data: [{ object: 'instance', level: 'admin' }],
  });
  expect(grants.ok()).toBe(true);

  await switchTo(page, username, password);
  await page.getByRole('link', { name: 'Repositories' }).click();
  await page.getByTestId('create-shelf').click();
  const slugField = page.getByTestId('shelf-slug').getByRole('textbox');
  await expect(slugField).toBeFocused();
  await slugField.fill(slug);
  await page.getByTestId('shelf-name').getByRole('textbox').fill('Granted');
  await page.getByTestId('shelf-auto').getByRole('checkbox').check();
  await page.getByTestId('save-shelf').click();
  await expect(page.getByTestId('snackbar')).toContainText('Repository “Granted” saved.');
  const card = page.getByTestId(`shelf-apt-${slug}`);
  await card.getByTestId('delete-shelf').click();
  await page.getByTestId('confirm').click();
  await expect(card).toHaveCount(0);
});

const REPOMD = '/rpm/stable/repodata/repomd.xml';

function basic(token: string) {
  return { Authorization: `Basic ${Buffer.from(`dnf:${token}`).toString('base64')}` };
}

test('a private repository is read with a token until it is revoked', async ({ page, request }) => {
  const name = `e2e-${Date.now()}`;
  await signIn(page);

  // Make the RPM repository private (the APT one stays public for the other tests).
  await page.getByRole('link', { name: 'Repositories' }).click();
  const rpm = page.getByTestId('shelf-rpm');
  await expect(rpm).toContainText('Public');
  await rpm.getByTestId('toggle-visibility').click();
  await page.getByTestId('confirm').click();
  await expect(page.getByTestId('snackbar')).toContainText('now private');
  await expect(rpm).toContainText('Private');
  expect((await request.get(REPOMD)).status()).toBe(401);

  try {
    // A token, shown once.
    await page.getByRole('link', { name: 'Read tokens' }).click();
    await page.getByTestId('create-token').click();
    await page.getByTestId('token-name').locator('input').fill(name);
    await page.getByTestId('save-token').click();
    const secret = (await page.getByTestId('token-secret').textContent())!.trim();
    expect(secret).toMatch(/^fsr_/);
    await page.getByTestId('close-token').click();
    expect((await request.get(REPOMD, { headers: basic(secret) })).status()).toBe(200);
    expect((await request.get(REPOMD, { headers: basic('fsr_wrong') })).status()).toBe(401);

    // Revoked: access is gone at once.
    const row = page.getByTestId(`token-${name}`);
    await expect(row).toContainText('Active');
    await row.getByTestId('revoke-token').click();
    await page.getByTestId('confirm').click();
    await expect(row).toContainText('Revoked');
    expect((await request.get(REPOMD, { headers: basic(secret) })).status()).toBe(401);
  } finally {
    await page.getByRole('link', { name: 'Repositories' }).click();
    await page.getByTestId('shelf-rpm').getByTestId('toggle-visibility').click();
    await page.getByTestId('confirm').click();
    await expect(page.getByTestId('shelf-rpm')).toContainText('Public');
  }
  expect((await request.get(REPOMD)).status()).toBe(200);
});
