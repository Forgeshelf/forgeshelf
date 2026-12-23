import { expect, test } from '@playwright/test';

import { API_PORT } from '../fixtures/env';
import { signIn } from '../fixtures/ui';

test('a webhook channel is created, tested and deleted', async ({ page }) => {
  const name = `hook-${Date.now()}`;
  await signIn(page);
  await page.getByRole('link', { name: 'Notifications' }).click();
  await expect(page.getByRole('heading', { name: 'Notifications' })).toBeVisible();

  await page.getByTestId('create-channel').click();
  // Autofocus lands late: wait for it before filling the next field.
  const first = page.getByTestId('channel-name').getByRole('textbox');
  await expect(first).toBeFocused();
  await first.fill(name);
  // The backend posts to itself (allowed by FORGESHELF_NOTIFY_ALLOWED_HOSTS):
  // /health only answers GET, so the test delivery reaches it and fails
  // visibly.
  await page.getByTestId('channel-url').getByRole('textbox').fill(`http://127.0.0.1:${API_PORT}/health`);
  await page.getByTestId('save-channel').click();
  await expect(page.getByTestId('snackbar')).toContainText(`Channel “${name}” saved.`);

  const row = page.getByTestId(`channel-${name}`);
  await expect(row).toContainText('Every source · releases');
  await row.getByTestId('test-channel').click();
  await expect(page.getByTestId('snackbar')).toContainText(/Test failed: HTTP 40[45]/);
  await expect(row.getByTestId('last-delivery')).toContainText(/HTTP 40[45]/);

  await row.getByTestId('delete-channel').click();
  await page.getByTestId('confirm').click();
  await expect(row).toHaveCount(0);
});

test('a webhook moved to a new address needs its secret again', async ({ page }) => {
  const name = `signed-${Date.now()}`;
  await signIn(page);
  await page.getByRole('link', { name: 'Notifications' }).click();
  await page.getByTestId('create-channel').click();
  const first = page.getByTestId('channel-name').getByRole('textbox');
  await expect(first).toBeFocused();
  await first.fill(name);
  await page.getByTestId('channel-url').getByRole('textbox').fill('https://ci.invalid/hook');
  await page.getByTestId('channel-secret').locator('input').fill('whsec_1');
  await page.getByTestId('save-channel').click();
  await expect(page.getByTestId('snackbar')).toContainText(`Channel “${name}” saved.`);

  const row = page.getByTestId(`channel-${name}`);
  await expect(row).toContainText('https://ci.invalid/…');
  await expect(row).not.toContainText('/hook');
  await row.getByTestId('edit-channel').click();
  await expect(page.getByTestId('channel-name').getByRole('textbox')).toBeFocused();
  await page.getByTestId('channel-url').getByRole('textbox').fill('https://other.invalid/hook');
  await expect(page.getByText('The destination changes: type the secret again, or remove it.')).toBeVisible();
  await expect(page.getByTestId('save-channel')).toBeDisabled();
  await page.getByTestId('channel-secret').locator('input').fill('whsec_2');
  await page.getByTestId('save-channel').click();
  await expect(page.getByTestId('snackbar')).toContainText(`Channel “${name}” saved.`);

  await row.getByTestId('delete-channel').click();
  await page.getByTestId('confirm').click();
  await expect(row).toHaveCount(0);
});

test('a webhook to an internal address is refused', async ({ page }) => {
  await signIn(page);
  await page.getByRole('link', { name: 'Notifications' }).click();
  await page.getByTestId('create-channel').click();
  const first = page.getByTestId('channel-name').getByRole('textbox');
  await expect(first).toBeFocused();
  await first.fill(`internal-${Date.now()}`);
  await page.getByTestId('channel-url').getByRole('textbox').fill('http://169.254.169.254/latest/meta-data');
  await page.getByTestId('save-channel').click();
  await expect(page.getByTestId('channel-error')).toContainText('url must not be an internal address');
});

test('an ntfy topic is never shown and kept when left empty', async ({ page }) => {
  const name = `phones-${Date.now()}`;
  await signIn(page);
  await page.getByRole('link', { name: 'Notifications' }).click();
  await page.getByTestId('create-channel').click();
  const first = page.getByTestId('channel-name').getByRole('textbox');
  await expect(first).toBeFocused();
  await first.fill(name);
  await page.getByTestId('kind-ntfy').click();
  await page.getByTestId('channel-server').getByRole('textbox').fill('https://ntfy.invalid');
  await page.getByTestId('channel-topic').getByRole('textbox').fill('s3cr3t-topic');
  await page.getByTestId('save-channel').click();
  await expect(page.getByTestId('snackbar')).toContainText(`Channel “${name}” saved.`);

  const row = page.getByTestId(`channel-${name}`);
  await expect(row).toContainText('https://ntfy.invalid/…');
  await expect(row).not.toContainText('s3cr3t-topic');
  await row.getByTestId('edit-channel').click();
  await expect(page.getByTestId('channel-name').getByRole('textbox')).toBeFocused();
  await expect(page.getByText('Leave empty to keep the current topic.')).toBeVisible();
  await page.getByTestId('save-channel').click();
  await expect(page.getByTestId('snackbar')).toContainText(`Channel “${name}” saved.`);

  await row.getByTestId('delete-channel').click();
  await page.getByTestId('confirm').click();
  await expect(row).toHaveCount(0);
});

test('a new ntfy server needs the topic again', async ({ page }) => {
  const name = `moved-${Date.now()}`;
  await signIn(page);
  await page.getByRole('link', { name: 'Notifications' }).click();
  await page.getByTestId('create-channel').click();
  const first = page.getByTestId('channel-name').getByRole('textbox');
  await expect(first).toBeFocused();
  await first.fill(name);
  await page.getByTestId('kind-ntfy').click();
  await page.getByTestId('channel-server').getByRole('textbox').fill('https://1.0.0.1');
  await page.getByTestId('channel-topic').getByRole('textbox').fill('releases');
  await page.getByTestId('save-channel').click();
  await expect(page.getByTestId('snackbar')).toContainText(`Channel “${name}” saved.`);

  const row = page.getByTestId(`channel-${name}`);
  await row.getByTestId('edit-channel').click();
  await expect(page.getByTestId('channel-name').getByRole('textbox')).toBeFocused();
  await page.getByTestId('channel-server').getByRole('textbox').fill('https://1.1.1.1');
  await expect(page.getByText('The server changes: type the topic again.')).toBeVisible();
  await expect(page.getByTestId('save-channel')).toBeDisabled();
  await page.getByTestId('channel-topic').getByRole('textbox').fill('releases');
  await page.getByTestId('save-channel').click();
  await expect(page.getByTestId('snackbar')).toContainText(`Channel “${name}” saved.`);

  await row.getByTestId('delete-channel').click();
  await page.getByTestId('confirm').click();
  await expect(row).toHaveCount(0);
});
