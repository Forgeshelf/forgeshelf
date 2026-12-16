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
