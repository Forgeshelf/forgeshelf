import { expect, type Page } from '@playwright/test';

import { ADMIN_PASSWORD, ADMIN_USERNAME } from './env';

/** The login form, once the username field has taken its autofocus: typed
 *  earlier, the password could land in the username field when the delayed
 *  autofocus moves the focus back there. */
export async function loginForm(page: Page) {
  const username = page.getByLabel('Username');
  await expect(username).toBeFocused();
  return { username, password: page.getByLabel('Password', { exact: true }) };
}

/** Sign in through the login page as the initial administrator. The form
 *  is filled until both values hold: the page may still be remounted by the
 *  redirect to /login, which empties it. */
export async function signIn(page: Page, path = '/'): Promise<void> {
  await page.goto(path);
  await expect(async () => {
    const form = await loginForm(page);
    await form.username.fill(ADMIN_USERNAME);
    await form.password.fill(ADMIN_PASSWORD);
    await expect(form.username).toHaveValue(ADMIN_USERNAME, { timeout: 500 });
    await expect(form.password).toHaveValue(ADMIN_PASSWORD, { timeout: 500 });
    await expect(page.getByRole('button', { name: 'Sign in' })).toBeEnabled({ timeout: 500 });
  }).toPass({ timeout: 15_000 });
  await page.getByRole('button', { name: 'Sign in' }).click();
  await page.getByTestId('user-menu').waitFor();
}
