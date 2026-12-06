import { expect, test } from '@playwright/test';

import { signIn } from '../fixtures/ui';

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

test('the dashboard counts the sources and links to them', async ({ page }) => {
  await signIn(page);
  await expect(page.getByRole('heading', { name: 'Dashboard' })).toBeVisible();
  await expect(page.getByTestId('no-activity')).toBeVisible();
  const before = Number(await page.getByTestId('kpi-sources').locator('.v-card-title').innerText());

  await page.goto('/sources');
  await page.getByTestId('add-source').click();
  await page.getByTestId('repository').locator('input').fill(`example/dash-${Date.now()}`);
  await page.getByTestId('save-source').click();
  await expect(page.getByTestId('snackbar')).toContainText('added');

  await page.getByRole('link', { name: 'Dashboard' }).click();
  // Other tests add sources in parallel: at least one more.
  const count = page.getByTestId('kpi-sources').locator('.v-card-title');
  await expect.poll(async () => Number(await count.innerText())).toBeGreaterThan(before);
});
