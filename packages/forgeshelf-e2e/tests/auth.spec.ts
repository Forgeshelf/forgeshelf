import { expect, test } from '@playwright/test';

import { logIn, loginForm, signIn, switchTo } from '../fixtures/ui';

import { ADMIN_PASSWORD, ADMIN_USERNAME } from '../fixtures/env';

test('signing in opens the dashboard, signing out comes back to the login page', async ({
  page,
}) => {
  await page.goto('/');
  await expect(page).toHaveURL(/\/login$/);

  await (await loginForm(page)).username.fill(ADMIN_USERNAME);
  await page.getByLabel('Password', { exact: true }).fill('wrong password');
  await page.getByRole('button', { name: 'Sign in' }).click();
  await expect(page.getByTestId('login-error')).toHaveText('Invalid username or password.');

  await page.getByLabel('Password', { exact: true }).fill(ADMIN_PASSWORD);
  await page.getByRole('button', { name: 'Sign in' }).click();
  await expect(page).toHaveURL(/\/$/);
  await expect(page.getByRole('heading', { name: 'Dashboard' })).toBeVisible();
  await expect(page.getByTestId('api-status')).toContainText(/Online \(v\d+\.\d+\.\d+\)/);

  // The session survives a reload.
  await page.reload();
  await expect(page.getByRole('heading', { name: 'Dashboard' })).toBeVisible();

  await page.getByTestId('user-menu').click();
  await expect(page.getByTestId('user-name')).toContainText('Administrator');
  await page.keyboard.press('Escape');

  // Signing out ends every session of the account: not the administrator's,
  // which the other tests use.
  const username = `leaving-${Date.now()}`;
  const created = await page.request.post('/api/v1/users', {
    headers: { 'X-Forgeshelf-Csrf': '1' },
    data: { username, password: 'e2e password', role: 'user' },
  });
  expect(created.ok()).toBe(true);
  await switchTo(page, username, 'e2e password');
  const session = await page.context().cookies();
  await page.getByTestId('user-menu').click();
  await page.getByText('Sign out').click();
  await expect(page).toHaveURL(/\/login$/);

  // The session is over, even replayed.
  await page.context().addCookies(session);
  expect((await page.request.get('/api/v1/auth/me')).status()).toBe(401);
});

test('a page asked while signed out is reopened after login', async ({ page }) => {
  await page.goto('/?tab=activity');
  await expect(page).toHaveURL(/\/login\?redirect=/);
  await logIn(page);
  await expect(page).toHaveURL(/\/\?tab=activity$/);
});

test('the interface switches to French', async ({ page }) => {
  await page.goto('/login');
  await page.getByRole('button', { name: 'Sign in' }).waitFor();
  await page.evaluate(() => {
    localStorage.setItem('config', JSON.stringify({ locale: 'fr', theme: 'system' }));
  });
  await page.reload();
  await expect(page.getByRole('button', { name: 'Se connecter' })).toBeVisible();
});

test.describe('with a French browser', () => {
  test.use({ locale: 'fr-FR' });

  test('the interface speaks French by default', async ({ page }) => {
    await page.goto('/login');
    await expect(page.getByRole('button', { name: 'Se connecter' })).toBeVisible();
    await expect(page.locator('html')).toHaveAttribute('lang', 'fr');
  });
});

test('language and theme are chosen on the settings page', async ({ page }) => {
  await signIn(page);
  await page.getByTestId('user-menu').click();
  await page.getByTestId('settings-link').click();
  await expect(page.getByRole('heading', { name: 'Settings' })).toBeVisible();

  await page.getByTestId('language-fr').getByRole('radio').check();
  await expect(page.getByRole('heading', { name: 'Paramètres' })).toBeVisible();
  await page.getByTestId('theme-dark').getByRole('radio').check();
  await expect(page.locator('.v-application')).toHaveClass(/v-theme--forgeshelfDark/);

  // Kept across reloads.
  await page.reload();
  await expect(page.getByRole('heading', { name: 'Paramètres' })).toBeVisible();
  await page.getByTestId('language-auto').getByRole('radio').check();
  await expect(page.getByRole('heading', { name: 'Settings' })).toBeVisible();
});
