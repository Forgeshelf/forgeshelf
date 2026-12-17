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

test('a recipe is imported from YAML, verifies upstream and is exported again', async ({ page }) => {
  const stamp = Date.now();
  const repo = `recipe-yaml-${stamp}`;
  const name = `e2eyaml${stamp}`;
  await signIn(page, '/sources');
  await page.getByTestId('add-source').click();
  await page.getByTestId('repository').locator('input').fill(`example/${repo}`);
  await page.getByTestId('save-source').click();
  await expect(page.getByTestId('snackbar')).toContainText('added');
  await page.getByRole('link', { name: `example/${repo}` }).click();
  await expect(page.getByTestId('source-title')).toHaveText(`example/${repo}`);

  await page.getByTestId('create-recipe').click();
  await page.getByTestId('recipe-import-yaml').click();
  const yaml = page.getByTestId('recipe-yaml-text').locator('textarea');

  // An unknown key is refused: nothing reaches the form.
  await yaml.fill(`packageName: "${name}"\nassets: []\nrevision: 3\n`);
  await page.getByTestId('recipe-yaml-apply').click();
  await expect(page.getByTestId('recipe-yaml-error')).toContainText('Unknown key: revision.');

  await yaml.fill(
    [
      `packageName: "${name}"`,
      'assets:',
      '  - pattern: "linux_amd64\\\\.tar\\\\.gz$"',
      '    architecture: "amd64"',
      // A musl build for Alpine, the glibc one for the other formats.
      '  - pattern: "linux_amd64_musl\\\\.tar\\\\.gz$"',
      '    architecture: "amd64"',
      '    formats: ["alpine"]',
      'archDepends:',
      '  - "glibc"',
      'alpineConflicts:',
      '  - "tool-edge"',
      'verify:',
      '  checksums: "^SHA256SUMS$"',
      '',
    ].join('\n')
  );
  await page.getByTestId('recipe-yaml-apply').click();
  await expect(page.getByTestId('recipe-yaml')).toBeHidden();
  await expect(page.getByTestId('recipe-package-name').locator('input')).toHaveValue(name);
  await expect(page.getByTestId('recipe-archDepends').locator('textarea').first()).toHaveValue('glibc');
  await expect(page.getByTestId('recipe-checksums').locator('input')).toHaveValue('^SHA256SUMS$');

  await page.getByTestId('save-recipe').click();
  await expect(page.getByTestId('snackbar')).toContainText('Recipe saved (revision 1)');
  await expect(page.getByTestId('recipe-summary')).toContainText('checksums (^SHA256SUMS$)');
  await expect(page.getByTestId('recipe-assets')).toContainText('amd64 (alpine)');

  // The stored recipe exported, ready to share.
  await page.getByTestId('export-recipe').click();
  const exported = page.getByTestId('recipe-yaml').filter({ visible: true }).getByTestId('recipe-yaml-text').locator('textarea');
  await expect(exported).toHaveValue(/archDepends:\n {2}- "glibc"/);
  await expect(exported).toHaveValue(new RegExp(`packageName: "${name}"`));
  await expect(exported).toHaveValue(/checksums: "\^SHA256SUMS\$"/);
  await expect(exported).toHaveValue(/architecture: "amd64"\n {4}formats:\n {6}- "alpine"/);
});
