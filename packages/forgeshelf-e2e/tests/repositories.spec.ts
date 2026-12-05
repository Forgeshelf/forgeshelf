import { expect, test } from '@playwright/test';

import { signIn } from '../fixtures/ui';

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
});
