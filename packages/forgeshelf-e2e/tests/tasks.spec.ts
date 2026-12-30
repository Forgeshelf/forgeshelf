import { expect, test } from '@playwright/test';

import { signIn } from '../fixtures/ui';

test('the tasks page shows the publications live, with their logs', async ({ page }) => {
  await signIn(page);
  await page.getByRole('link', { name: 'Tasks' }).click();
  await expect(page.getByRole('heading', { name: 'Tasks' })).toBeVisible();
  // The stream goes through the dev server proxy, with the session cookie.
  await expect(page.getByTestId('live')).toHaveText('Live');

  // A finished publication: the startup one, or one the other tests
  // started (they run in parallel, and the history keeps the latest).
  const publication = page
    .getByRole('row', { name: /Publication/ })
    .filter({ hasText: 'Done' })
    .filter({ hasText: 'channels published' })
    .first();
  await publication.click();
  await expect(page.getByTestId('task-logs')).toContainText(/published [a-z]+\/\S+ \S+: \d+ packages?/);
});

test('the tasks page keeps opening the stream while the server refuses it', async ({ page }) => {
  await signIn(page);
  let refusals = 0;
  await page.route('**/api/v1/tasks/events', (route) => {
    if (refusals < 4) {
      refusals++;
      return route.fulfill({ status: 503, body: '' });
    }
    return route.continue();
  });
  await page.clock.install();
  await page.goto('/tasks');
  await expect(async () => {
    await page.clock.fastForward('01:00');
    await expect(page.getByTestId('live')).toHaveText('Live', { timeout: 1000 });
  }).toPass({ timeout: 30_000 });
  expect(refusals).toBe(4);
});
