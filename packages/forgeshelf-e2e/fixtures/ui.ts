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

/** Sign in from the login page already open: fill the form, submit it and
 *  wait until signed in, again from the start if the page is reloaded
 *  meanwhile (a remount empties the form and takes the autofocus back to
 *  the username, which `loginForm` waits for). */
export async function logIn(page: Page, username = ADMIN_USERNAME, password = ADMIN_PASSWORD): Promise<void> {
  await expect(async () => {
    const form = await loginForm(page);
    await form.username.fill(username);
    await form.password.fill(password);
    await expect(form.username).toHaveValue(username, { timeout: 500 });
    await expect(form.password).toHaveValue(password, { timeout: 500 });
    await page.getByRole('button', { name: 'Sign in' }).click({ timeout: 1000 });
    await page.getByTestId('user-menu').waitFor({ timeout: 5000 });
  }).toPass({ timeout: 30_000 });
}

/** Sign in through the login page as the initial administrator. */
export async function signIn(page: Page, path = '/'): Promise<void> {
  await page.goto(path);
  await logIn(page);
}

/** Leave the current session without signing out, which would end every
 *  session of the account (the administrator's, in the other tests), then
 *  sign in as `username`. */
export async function switchTo(page: Page, username: string, password: string): Promise<void> {
  await page.context().clearCookies();
  await page.evaluate(() => localStorage.removeItem('auth'));
  await page.goto('/login');
  await logIn(page, username, password);
}
