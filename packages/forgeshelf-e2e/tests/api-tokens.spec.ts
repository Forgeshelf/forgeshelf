import { expect, test } from '@playwright/test';

import { signIn } from '../fixtures/ui';

function bearer(token: string) {
  return { Authorization: `Bearer ${token}` };
}

test('an API token calls the API within its scope until it is revoked', async ({ page, request }) => {
  const name = `e2e-${Date.now()}`;
  await signIn(page);

  // A token reading the instance, shown once.
  await page.getByRole('link', { name: 'API tokens' }).click();
  await expect(page.getByRole('heading', { name: 'API tokens' })).toBeVisible();
  await page.getByTestId('create-api-token').click();
  await page.getByTestId('api-token-name').locator('input').fill(name);
  await page.getByTestId('save-api-token').click();
  const secret = (await page.getByTestId('api-token-secret').textContent())!.trim();
  expect(secret).toMatch(/^fsa_/);
  await page.getByTestId('close-api-token').click();

  // No sign-in: the header is enough, and the scope holds even for an admin's token.
  expect((await request.get('/api/v1/sources', { headers: bearer(secret) })).status()).toBe(200);
  const write = await request.post('/api/v1/sources', {
    headers: bearer(secret),
    data: { owner: 'cli', repo: 'cli', formats: ['deb'] },
  });
  expect(write.status()).toBe(403);
  expect((await request.get('/api/v1/sources', { headers: bearer('fsa_wrong') })).status()).toBe(401);

  // Revoked: access is gone at once.
  const row = page.getByTestId(`api-token-${name}`);
  await expect(row).toContainText('Active');
  await expect(row).toContainText('Instance: Read');
  await row.getByTestId('revoke-api-token').click();
  await page.getByTestId('confirm').click();
  await expect(row).toContainText('Revoked');
  expect((await request.get('/api/v1/sources', { headers: bearer(secret) })).status()).toBe(401);
});
