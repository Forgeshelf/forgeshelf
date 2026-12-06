import { expect, test } from '@playwright/test';

import { signIn } from '../fixtures/ui';

test('the tasks page shows the publications live, with their logs', async ({ page }) => {
  await signIn(page);
  await page.getByRole('link', { name: 'Tasks' }).click();
  await expect(page.getByRole('heading', { name: 'Tasks' })).toBeVisible();
  // The stream goes through the dev server proxy, with the session cookie.
  await expect(page.getByTestId('live')).toHaveText('Live');

  // The startup publication of the empty repositories is in the history.
  const publication = page.getByRole('row', { name: /Publication/ }).first();
  await expect(publication).toContainText('Done');
  await expect(publication).toContainText('channels published');
  await publication.click();
  await expect(page.getByTestId('task-logs')).toContainText('published apt/default stable');
});
