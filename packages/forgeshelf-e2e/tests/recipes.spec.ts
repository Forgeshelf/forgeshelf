import { expect, test } from '@playwright/test';

import { signIn } from '../fixtures/ui';

test('a recipe is written, previewed, saved and removed', async ({ page }) => {
  const stamp = Date.now();
  const repo = `recipe-${stamp}`;
  const name = `e2etool${stamp}`;
  await signIn(page, '/sources');
  await page.getByTestId('add-source').click();
  await page.getByTestId('repository').locator('input').fill(`example/${repo}`);
  await page.getByTestId('save-source').click();
  await expect(page.getByTestId('snackbar')).toContainText('added');
  await page.getByRole('link', { name: `example/${repo}` }).click();
  await expect(page.getByTestId('source-title')).toHaveText(`example/${repo}`);

  // No recipe yet: the administrator may write one.
  await expect(page.getByTestId('no-recipe')).toBeVisible();
  await page.getByTestId('create-recipe').click();
  await page.getByTestId('recipe-package-name').locator('input').fill(name);
  await page.getByTestId('recipe-asset-pattern-0').locator('input').fill('linux_amd64\\.tar\\.gz$');
  await page.getByTestId('recipe-asset-arch-0').locator('input').fill('amd64');

  // The preview lists the binary it installs.
  await page.getByTestId('preview-recipe').click();
  await expect(page.getByTestId('preview-files')).toContainText(`/usr/bin/${name}`);
  await expect(page.getByTestId('preview-control')).toContainText(`Package: ${name}`);

  await page.getByTestId('save-recipe').click();
  await expect(page.getByTestId('snackbar')).toContainText('Recipe saved (revision 1)');
  await expect(page.getByTestId('recipe-summary')).toContainText(`/usr/bin/${name}`);
  await expect(page.getByTestId('recipe-assets')).toContainText('amd64');

  // Removed after confirmation: back to no recipe.
  await page.getByTestId('remove-recipe').click();
  await page.getByTestId('confirm').click();
  await expect(page.getByTestId('snackbar')).toContainText('Recipe removed.');
  await expect(page.getByTestId('create-recipe')).toBeVisible();
  await expect(page.getByTestId('recipe-summary')).toHaveCount(0);
});
