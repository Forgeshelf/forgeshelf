import { expect, test } from '@playwright/test';

import { signIn } from '../fixtures/ui';

test('the cache page shows usage and the hit rate', async ({ page, request }) => {
  await signIn(page);
  await page.getByRole('link', { name: 'Cache' }).click();
  await expect(page.getByRole('heading', { name: 'Cache' })).toBeVisible();
  await expect(page.getByTestId('usage')).toContainText('no size limit');
  await expect(page.getByTestId('hit-rate')).toBeVisible();
  // Nothing is downloaded in the end-to-end tests: the table stays empty.
  await expect(page.getByTestId('no-packages')).toBeVisible();
  // Anonymous clients get nothing.
  expect((await request.get('/api/v1/cache')).status()).toBe(401);
});
