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
  // The backend posts to itself: /health only answers GET, so the test
  // delivery reaches it and fails visibly.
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
