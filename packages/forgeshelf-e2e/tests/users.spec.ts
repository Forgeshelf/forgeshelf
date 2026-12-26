import { expect, test } from '@playwright/test';

import { signIn, switchTo } from '../fixtures/ui';

test('an administrator creates a maintainer, who sees only what they may use', async ({ page }) => {
  const username = `maint-${Date.now()}`;
  const password = 'e2e password';
  await signIn(page);
  await page.getByRole('link', { name: 'Users' }).click();
  await expect(page.getByRole('heading', { name: 'Users' })).toBeVisible();

  await page.getByTestId('create-user').click();
  // Autofocus lands late: wait for it before filling the next field.
  const first = page.getByTestId('user-username').getByRole('textbox');
  await expect(first).toBeFocused();
  await first.fill(username);
  await page.getByTestId('user-password').getByLabel('Password').fill(password);
  await page.getByTestId('save-user').click();
  await expect(page.getByTestId('snackbar')).toContainText(`User “${username}” created.`);
  const row = page.getByTestId(`user-${username}`);
  await expect(row).toContainText('Nothing yet');

  // Maintainer of the whole instance.
  await row.getByTestId('edit-grants').click();
  await page.getByTestId('instance-level').click();
  await page.getByRole('option', { name: 'Maintain' }).click();
  await page.getByTestId('save-grants').click();
  await expect(row.getByTestId('grants-summary')).toHaveText('Whole instance · Maintain');

  // Their own session: read tokens, but no user administration.
  await switchTo(page, username, password);
  await expect(page.getByRole('link', { name: 'Read tokens' })).toBeVisible();
  await expect(page.getByRole('link', { name: 'Users' })).toHaveCount(0);
});

test('an administrator by grant sees the Users page', async ({ page }) => {
  const username = `granted-${Date.now()}`;
  const password = 'e2e password';
  await signIn(page);
  await page.getByRole('link', { name: 'Users' }).click();
  await page.getByTestId('create-user').click();
  const first = page.getByTestId('user-username').getByRole('textbox');
  await expect(first).toBeFocused();
  await first.fill(username);
  await page.getByTestId('user-password').getByLabel('Password').fill(password);
  await page.getByTestId('save-user').click();
  const row = page.getByTestId(`user-${username}`);
  await row.getByTestId('edit-grants').click();
  await page.getByTestId('instance-level').click();
  await page.getByRole('option', { name: 'Admin' }).click();
  await page.getByTestId('save-grants').click();
  await expect(row.getByTestId('grants-summary')).toHaveText('Whole instance · Admin');

  // The account keeps the user role: the grant alone opens the page.
  await switchTo(page, username, password);
  await page.getByRole('link', { name: 'Users' }).click();
  await expect(page.getByRole('heading', { name: 'Users' })).toBeVisible();
  await expect(page.getByTestId(`user-${username}`)).toBeVisible();
});

test('an administrator links an account to an identity provider subject', async ({ page }) => {
  const username = `linked-${Date.now()}`;
  await signIn(page);
  await page.getByRole('link', { name: 'Users' }).click();
  await page.getByTestId('create-user').click();
  const first = page.getByTestId('user-username').getByRole('textbox');
  await expect(first).toBeFocused();
  await first.fill(username);
  await page.getByTestId('user-password').getByLabel('Password').fill('e2e password');
  await page.getByTestId('save-user').click();
  const row = page.getByTestId(`user-${username}`);
  await expect(row).toBeVisible();

  await row.getByTestId('edit-user').click();
  await page.getByTestId('identity-subject').getByRole('textbox').fill(`sub-${username}`);
  await page.getByTestId('link-identity').click();
  await expect(page.getByTestId('identity-linked')).toContainText(`sub-${username}`);
  await expect(row.getByTestId('user-provider')).toContainText('OpenID Connect');

  // The link removed the local password: unlinking waits for a new one.
  await expect(page.getByTestId('unlink-identity')).toBeDisabled();
  await page.getByTestId('user-password').getByLabel('New password').fill('another e2e password');
  await page.getByTestId('save-user').click();
  await expect(page.getByTestId('snackbar')).toContainText(`“${username}”`);
  await row.getByTestId('edit-user').click();
  await page.getByTestId('unlink-identity').click();
  await expect(page.getByTestId('link-identity')).toBeVisible();
  await expect(row.getByTestId('user-provider')).toHaveCount(0);
});

test('an administrator clears the failed sign-ins of an account', async ({ page }) => {
  const username = `locked-${Date.now()}`;
  await signIn(page);
  await page.getByRole('link', { name: 'Users' }).click();
  await page.getByTestId('create-user').click();
  const first = page.getByTestId('user-username').getByRole('textbox');
  await expect(first).toBeFocused();
  await first.fill(username);
  await page.getByTestId('user-password').getByLabel('Password').fill('e2e password');
  await page.getByTestId('save-user').click();
  const row = page.getByTestId(`user-${username}`);
  await expect(row).toBeVisible();

  await row.getByTestId('edit-user').click();
  await page.getByTestId('unlock-user').click();
  await expect(page.getByTestId('snackbar')).toContainText(`Failed sign-ins of “${username}” cleared.`);
});
