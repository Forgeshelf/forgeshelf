import { expect, test } from '@playwright/test';

import { loginForm } from '../fixtures/ui';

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
  await page.getByText('Sign out').click();
  await expect(page).toHaveURL(/\/login$/);
});

test('a page asked while signed out is reopened after login', async ({ page }) => {
  await page.goto('/?tab=activity');
  await expect(page).toHaveURL(/\/login\?redirect=/);
  await (await loginForm(page)).username.fill(ADMIN_USERNAME);
  await page.getByLabel('Password', { exact: true }).fill(ADMIN_PASSWORD);
  await page.getByRole('button', { name: 'Sign in' }).click();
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
