import { expect, test } from '@playwright/test';

test('home page renders and switches language', async ({ page }) => {
  await page.goto('/');
  await expect(page.getByRole('heading', { name: 'Welcome to Forgeshelf' })).toBeVisible();
  await expect(page.getByTestId('api-status')).toContainText(/Online \(v\d+\.\d+\.\d+\)/);

  await page.getByRole('button', { name: 'Language' }).click();
  await page.getByText('FR', { exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Bienvenue sur Forgeshelf' })).toBeVisible();
});
