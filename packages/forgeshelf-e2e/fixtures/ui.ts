import type { Page } from '@playwright/test';

import { ADMIN_PASSWORD, ADMIN_USERNAME } from './env';

/** Sign in through the login page as the initial administrator. */
export async function signIn(page: Page, path = '/'): Promise<void> {
  await page.goto(path);
  await page.getByLabel('Username').fill(ADMIN_USERNAME);
  await page.getByLabel('Password', { exact: true }).fill(ADMIN_PASSWORD);
  await page.getByRole('button', { name: 'Sign in' }).click();
  await page.getByTestId('user-menu').waitFor();
}
