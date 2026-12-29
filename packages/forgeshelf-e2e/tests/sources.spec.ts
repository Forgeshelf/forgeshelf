import { expect, test } from '@playwright/test';

import { signIn, switchTo } from '../fixtures/ui';

test('a source is added, edited, checked and deleted', async ({ page }) => {
  const repo = `e2e-${Date.now()}`;
  await signIn(page);
  await page.getByRole('link', { name: 'Sources' }).click();
  await expect(page.getByRole('heading', { name: 'Sources' })).toBeVisible();

  // Add, from a GitHub URL, with two formats.
  await page.getByTestId('add-source').click();
  await page.getByTestId('repository').locator('input').fill(`https://github.com/example/${repo}`);
  await page.getByTestId('format-rpm').click();
  await page.getByTestId('save-source').click();
  await expect(page.getByTestId('snackbar')).toContainText(`example/${repo} added`);
  const row = page.getByRole('row', { name: new RegExp(`example/${repo}`) });
  await expect(row).toContainText('deb');
  await expect(row).toContainText('rpm');
  await expect(row).toContainText('Pending');

  // The same repository cannot be added twice.
  await page.getByTestId('add-source').click();
  await page.getByTestId('repository').locator('input').fill(`example/${repo}`);
  await page.getByTestId('save-source').click();
  await expect(page.getByTestId('source-error')).toHaveText('This repository is already watched.');
  await page.getByRole('button', { name: 'Cancel' }).click();

  // Edit: drop rpm.
  await row.getByTestId('edit-source').click();
  await page.getByTestId('format-rpm').click();
  await page.getByTestId('save-source').click();
  await expect(page.getByTestId('snackbar')).toContainText('saved');
  await expect(row).not.toContainText('rpm');

  // The e2e backend runs without polling: checking now is refused clearly.
  await row.getByTestId('poll-source').click();
  await expect(page.getByTestId('snackbar')).toContainText('Background polling is disabled on this server.');

  // Delete, after confirmation.
  await row.getByTestId('delete-source').click();
  await page.getByTestId('confirm').click();
  await expect(page.getByTestId('snackbar')).toContainText('deleted');
  await expect(row).toHaveCount(0);
});

test('a source opens on its detail page', async ({ page }) => {
  const repo = `detail-${Date.now()}`;
  await signIn(page, '/sources');
  await page.getByTestId('add-source').click();
  await page.getByTestId('repository').locator('input').fill(`example/${repo}`);
  await page.getByTestId('save-source').click();
  await expect(page.getByTestId('snackbar')).toContainText('added');

  await page.getByRole('link', { name: `example/${repo}` }).click();
  await expect(page.getByTestId('source-title')).toHaveText(`example/${repo}`);
  await expect(page.getByTestId('no-releases')).toContainText('Not checked yet');
  await expect(page.getByText('10', { exact: true })).toBeVisible();

  // Edit from the detail page.
  await page.getByTestId('edit-source').click();
  await page.getByTestId('format-apk').click();
  await page.getByTestId('save-source').click();
  await expect(page.getByTestId('snackbar')).toContainText('saved');
  await expect(page.locator('.v-chip', { hasText: 'apk' }).first()).toBeVisible();

  await page.getByRole('link', { name: 'Sources' }).first().click();
  await expect(page.getByRole('heading', { name: 'Sources' })).toBeVisible();
});

test('a source changed while its form is open is not overwritten', async ({ page }) => {
  const repo = `stale-${Date.now()}`;
  await signIn(page, '/sources');
  await page.getByTestId('add-source').click();
  await page.getByTestId('repository').locator('input').fill(`example/${repo}`);
  await page.getByTestId('save-source').click();
  await expect(page.getByTestId('snackbar')).toContainText('added');
  const row = page.getByRole('row', { name: new RegExp(`example/${repo}`) });
  await row.getByTestId('edit-source').click();

  // Moved by someone else meanwhile.
  const sources = await (await page.request.get('/api/v1/sources')).json();
  const source = sources.find((s: { repo: string }) => s.repo === repo);
  const moved = await page.request.put(`/api/v1/sources/${source.id}`, {
    headers: { 'X-Forgeshelf-Csrf': '1' },
    data: { owner: 'example', repo: `${repo}-moved`, formats: ['deb'] },
  });
  expect(moved.ok()).toBe(true);

  await page.getByTestId('format-rpm').click();
  await page.getByTestId('save-source').click();
  await expect(page.getByTestId('source-error')).toHaveText(
    'This source was changed meanwhile. Reload the page and edit it again.'
  );
  const kept = await (await page.request.get(`/api/v1/sources/${source.id}`)).json();
  expect(kept.repo).toBe(`${repo}-moved`);
  expect(kept.formats).toEqual(['deb']);
});

test('the dashboard counts the sources and links to them', async ({ page }) => {
  const repo = `dash-${Date.now()}`;
  await signIn(page);
  await expect(page.getByRole('heading', { name: 'Dashboard' })).toBeVisible();
  await expect(page.getByTestId('no-activity')).toBeVisible();

  await page.goto('/sources');
  await page.getByTestId('add-source').click();
  await page.getByTestId('repository').locator('input').fill(`example/${repo}`);
  await page.getByTestId('save-source').click();
  await expect(page.getByTestId('snackbar')).toContainText('added');
  // The Sources page has read its list again: its request is over.
  await expect(page.getByRole('row', { name: new RegExp(`example/${repo}`) })).toBeVisible();

  // Other tests add and delete sources in parallel: the count is the one of
  // the list the dashboard read, which holds the new source.
  const [response] = await Promise.all([
    page.waitForResponse(
      (r) =>
        r.request().method() === 'GET' &&
        new URL(r.url()).pathname === '/api/v1/sources' &&
        new URL(page.url()).pathname === '/'
    ),
    page.getByRole('link', { name: 'Dashboard' }).click(),
  ]);
  const sources = (await response.json()) as { repo: string }[];
  expect(sources.map((s) => s.repo)).toContain(repo);
  await expect(page.getByTestId('kpi-sources').locator('.v-card-title')).toHaveText(String(sources.length));
});

test('adding a source suggests repositories and previews their packages', async ({ page }) => {
  const repo = `suggested-${Date.now()}`;
  // The forge is mocked: the test does not depend on GitHub.
  await page.route('**/api/v1/forge/repositories?*', (route) =>
    route.fulfill({
      json: [{ owner: 'example', repo, description: 'A tool', stars: 42, private: false }],
    })
  );
  await page.route('**/api/v1/forge/preview?*', (route) =>
    route.fulfill({
      json: {
        tag: 'v1.0.0',
        name: null,
        prerelease: false,
        publishedAt: new Date().toISOString(),
        assets: [
          { name: 'tool_1_amd64.deb', size: 10, format: 'deb', verifiable: true },
          { name: 'tool-1.x86_64.rpm', size: 10, format: 'rpm', verifiable: true },
        ],
      },
    })
  );
  await signIn(page);
  await page.getByRole('link', { name: 'Sources' }).click();
  await page.getByTestId('add-source').click();
  await page.getByTestId('repository').locator('input').fill('example/sug');
  await page.getByTestId(`suggestion-example-${repo}`).click();
  await expect(page.getByTestId('repository').locator('input')).toHaveValue(`example/${repo}`);
  await expect(page.getByTestId('preview')).toContainText('Latest release v1.0.0');
  await page.getByTestId('use-detected').click();
  await page.getByTestId('save-source').click();
  await expect(page.getByTestId('snackbar')).toContainText(`example/${repo} added`);
  await expect(page.getByRole('row', { name: new RegExp(`example/${repo}`) })).toContainText('rpm');
});

test('a maintainer of one source edits it but keeps its repository', async ({ page }) => {
  const CSRF = { 'X-Forgeshelf-Csrf': '1' };
  const stamp = Date.now();
  const username = `scoped-${stamp}`;
  const password = 'e2e password';
  await signIn(page);
  const created = await page.request.post('/api/v1/sources', {
    headers: CSRF,
    data: { owner: 'example', repo: `scoped-${stamp}`, private: false, formats: ['deb'] },
  });
  expect(created.ok()).toBe(true);
  const { id } = (await created.json()) as { id: string };
  const user = await page.request.post('/api/v1/users', {
    headers: CSRF,
    data: { username, password, role: 'user' },
  });
  expect(user.ok()).toBe(true);
  const { id: userId } = (await user.json()) as { id: string };
  const grants = await page.request.put(`/api/v1/users/${userId}/grants`, {
    headers: CSRF,
    data: [{ object: 'source', id, level: 'maintain' }],
  });
  expect(grants.ok()).toBe(true);

  await switchTo(page, username, password);
  await page.goto(`/sources/${id}`);
  await page.getByTestId('edit-source').click();
  await expect(page.getByTestId('repository').locator('input')).toBeDisabled();
  await expect(page.getByText('Only instance maintainers point a source at another repository.')).toBeVisible();
  await page.getByTestId('format-rpm').click();
  await page.getByTestId('save-source').click();
  await expect(page.getByTestId('snackbar')).toContainText('saved');

  // The API refuses the move too.
  const moved = await page.request.put(`/api/v1/sources/${id}`, {
    headers: CSRF,
    data: { owner: 'elsewhere', repo: 'secret', private: false, formats: ['deb'] },
  });
  expect(moved.status()).toBe(403);
});

test('the source of a private repository stays out of the shared repositories', async ({ page }) => {
  const repo = `secret-${Date.now()}`;
  await page.route('**/api/v1/forge/repositories?*', (route) =>
    route.fulfill({ json: [{ owner: 'example', repo, description: null, stars: 0, private: true }] })
  );
  await page.route('**/api/v1/forge/preview?*', (route) =>
    route.fulfill({
      json: {
        tag: 'v1.0.0',
        name: null,
        prerelease: false,
        publishedAt: new Date().toISOString(),
        assets: [{ name: 'tool_1_amd64.deb', size: 10, format: 'deb', verifiable: true }],
        private: true,
      },
    })
  );
  await signIn(page, '/sources');
  await page.getByTestId('add-source').click();
  await page.getByTestId('repository').locator('input').fill('example/sec');
  await page.getByTestId(`suggestion-example-${repo}`).click();
  await expect(page.getByTestId('preview')).toContainText('Latest release v1.0.0');
  await expect(page.getByTestId('source-private-switch').locator('input')).toBeChecked();
  await page.getByTestId('save-source').click();
  await expect(page.getByTestId('snackbar')).toContainText(`example/${repo} added`);
  const row = page.getByRole('row', { name: new RegExp(`example/${repo}`) });
  await expect(row.getByTestId('source-private')).toHaveText('Private');

  const shelves = (await (await page.request.get('/api/v1/shelves')).json()) as {
    format: string;
    slug: string;
    sources: { repo: string }[];
  }[];
  const apt = shelves.find((s) => s.format === 'apt' && s.slug === 'default');
  expect(apt).toBeDefined();
  expect(apt!.sources.map((s) => s.repo)).not.toContain(repo);
});

test('the source of a repository the forge reports public joins the shared repositories', async ({ page }) => {
  const repo = `public-${Date.now()}`;
  await page.route('**/api/v1/forge/preview?*', (route) =>
    route.fulfill({
      json: {
        tag: 'v1.0.0',
        name: null,
        prerelease: false,
        publishedAt: new Date().toISOString(),
        assets: [{ name: 'tool_1_amd64.deb', size: 10, format: 'deb', verifiable: true }],
        private: false,
      },
    })
  );
  await signIn(page, '/sources');
  await page.getByTestId('add-source').click();
  const privateSwitch = page.getByTestId('source-private-switch').locator('input');
  await expect(privateSwitch).toBeChecked();
  await page.getByTestId('repository').locator('input').fill(`example/${repo}`);
  await expect(page.getByTestId('preview')).toContainText('Latest release v1.0.0');
  await expect(privateSwitch).not.toBeChecked();
  await page.getByTestId('save-source').click();
  await expect(page.getByTestId('snackbar')).toContainText(`example/${repo} added`);
  const row = page.getByRole('row', { name: new RegExp(`example/${repo}`) });
  await expect(row.getByTestId('source-private')).toHaveCount(0);

  const shelves = (await (await page.request.get('/api/v1/shelves')).json()) as {
    format: string;
    slug: string;
    sources: { repo: string }[];
  }[];
  const apt = shelves.find((s) => s.format === 'apt' && s.slug === 'default');
  expect(apt!.sources.map((s) => s.repo)).toContain(repo);
});

test('a maintainer of one source sees it without reading the instance', async ({ page }) => {
  const repo = `granted-${Date.now()}`;
  const username = `source-maint-${Date.now()}`;
  const password = 'e2e password';
  await signIn(page, '/sources');
  await page.getByTestId('add-source').click();
  await page.getByTestId('repository').locator('input').fill(`example/${repo}`);
  await page.getByTestId('save-source').click();
  await expect(page.getByTestId('snackbar')).toContainText('added');

  await page.getByRole('link', { name: 'Users' }).click();
  await page.getByTestId('create-user').click();
  const first = page.getByTestId('user-username').getByRole('textbox');
  await expect(first).toBeFocused();
  await first.fill(username);
  await page.getByTestId('user-password').getByLabel('Password').fill(password);
  await page.getByTestId('save-user').click();
  const row = page.getByTestId(`user-${username}`);
  await row.getByTestId('edit-grants').click();
  await page.getByTestId('add-grant').click();
  await page.getByTestId('grant-target').click();
  await page.getByRole('option', { name: `Source example/${repo}` }).click();
  await page.getByTestId('grant-level').click();
  await page.getByRole('option', { name: 'Maintain' }).click();
  await page.getByTestId('save-grants').click();
  await expect(row.getByTestId('grants-summary')).toContainText(`example/${repo}`);

  await switchTo(page, username, password);
  // Read on the instance used to be needed for the forges: the link below
  // would then fall back to github.com whatever the forge.
  const forges = await page.request.get('/api/v1/forges');
  expect(forges.status()).toBe(200);
  expect(((await forges.json()) as { kind: string }[]).map((f) => f.kind)).toEqual(['github']);
  await expect(page.getByTestId('kpi-sources')).toContainText('1');
  await expect(page.getByRole('alert')).toHaveCount(0);

  await page.getByRole('link', { name: 'Sources' }).click();
  await expect(page.getByTestId('source-link')).toHaveCount(1);
  await page.getByRole('link', { name: `example/${repo}` }).click();
  await expect(page.getByTestId('source-title')).toHaveText(`example/${repo}`);
  await expect(page.getByTestId('forge-link')).toHaveAttribute('href', `https://github.com/example/${repo}`);
});
