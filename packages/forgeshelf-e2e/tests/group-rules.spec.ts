import { expect, test } from '@playwright/test';

import { signIn } from '../fixtures/ui';

test('an administrator maps a provider group to permissions, then removes the rule', async ({ page }) => {
  const group = `platform-${Date.now()}`;
  await signIn(page);
  await page.getByRole('link', { name: 'Users' }).click();
  await expect(page.getByRole('heading', { name: 'Group rules' })).toBeVisible();

  await page.getByTestId('create-rule').click();
  await page.getByTestId('rule-group').getByRole('textbox').fill(group);
  await page.getByTestId('rule-level').click();
  await page.getByRole('option', { name: 'Maintain' }).click();
  await page.getByTestId('save-rule').click();
  await expect(page.getByTestId('snackbar')).toContainText(`Rule for ${group} added`);
  const row = page.getByTestId(`rule-${group}`);
  await expect(row).toContainText('OpenID Connect');
  await expect(row.getByTestId('rule-gives')).toHaveText('Whole instance · Maintain');

  await row.getByTestId('delete-rule').click();
  await page.getByTestId('confirm').click();
  await expect(page.getByTestId('snackbar')).toContainText(`Rule for ${group} deleted`);
  await expect(row).toHaveCount(0);
});
