import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { expect, test, type APIRequestContext } from '@playwright/test';
import { parse } from 'yaml';

import { ADMIN_PASSWORD, ADMIN_USERNAME } from '../fixtures/env';
import { signIn } from '../fixtures/ui';

/** The recipe catalog at the repository root: `recipes/<owner>/<repo>.yaml`. */
const CATALOG_DIR = fileURLToPath(new URL('../../../recipes', import.meta.url));

interface CatalogFile {
  owner: string;
  repo: string;
  source: { formats: string[]; architectures: string[]; keepReleases: number | null };
  recipe: Record<string, unknown> & { packageName: string };
}

function catalog(): CatalogFile[] {
  return readdirSync(CATALOG_DIR, { withFileTypes: true })
    .filter((d) => d.isDirectory())
    .flatMap((owner) =>
      readdirSync(join(CATALOG_DIR, owner.name))
        .filter((f) => f.endsWith('.yaml'))
        .map((f) => ({
          owner: owner.name,
          repo: f.replace(/\.yaml$/, ''),
          ...(parse(readFileSync(join(CATALOG_DIR, owner.name, f), 'utf8')) as Omit<CatalogFile, 'owner' | 'repo'>),
        }))
    );
}

const CSRF = { 'X-Forgeshelf-Csrf': '1' };

/** Delete the source of `owner/repo`, left by an earlier run on a reused server. */
async function forget(request: APIRequestContext, owner: string, repo: string) {
  const sources = (await (await request.get('/api/v1/sources')).json()) as { id: string; owner: string; repo: string }[];
  for (const s of sources.filter((s) => s.owner === owner && s.repo === repo)) {
    expect((await request.delete(`/api/v1/sources/${s.id}`, { headers: CSRF })).ok()).toBe(true);
  }
}

// Both tests create the same repositories: one after the other.
test.describe.configure({ mode: 'serial' });

test('the server accepts every recipe of the catalog', async ({ request }) => {
  const files = catalog();
  expect(files.length).toBeGreaterThan(0);
  const login = await request.post('/api/v1/auth/login', {
    headers: CSRF,
    data: { username: ADMIN_USERNAME, password: ADMIN_PASSWORD },
  });
  expect(login.ok()).toBe(true);

  for (const file of files) {
    const name = `${file.owner}/${file.repo}`;
    await forget(request, file.owner, file.repo);
    // Polling is off and `private` is given: creating the source reaches no forge.
    const created = await request.post('/api/v1/sources', {
      headers: CSRF,
      data: { owner: file.owner, repo: file.repo, private: false, ...file.source },
    });
    expect(created.ok(), `${name}: ${await created.text()}`).toBe(true);
    const { id } = (await created.json()) as { id: string };

    // The server's own validation is the authority.
    const preview = await request.post(`/api/v1/sources/${id}/recipe/preview`, { headers: CSRF, data: file.recipe });
    expect(preview.ok(), `${name} preview: ${await preview.text()}`).toBe(true);
    const saved = await request.put(`/api/v1/sources/${id}/recipe`, { headers: CSRF, data: file.recipe });
    expect(saved.ok(), `${name} recipe: ${await saved.text()}`).toBe(true);
    expect(((await saved.json()) as { packageName: string }).packageName).toBe(file.recipe.packageName);

    expect((await request.delete(`/api/v1/sources/${id}`, { headers: CSRF })).ok()).toBe(true);
  }
});

test('a source is added from the catalog with its recipe', async ({ page }) => {
  const entry = catalog().find((f) => f.owner === 'junegunn' && f.repo === 'fzf') ?? catalog()[0];
  const name = `${entry.owner}/${entry.repo}`;
  await signIn(page, '/sources');
  await forget(page.request, entry.owner, entry.repo);

  await page.getByTestId('add-source').click();
  // The repository field takes the delayed autofocus: typed in the
  // catalog before it lands, the menu would close.
  await expect(page.getByTestId('repository').locator('input')).toBeFocused();
  const catalogInput = page.getByTestId('catalog').locator('input');
  await catalogInput.fill(entry.repo);
  await page.getByRole('option', { name: new RegExp(name) }).click();
  await expect(page.getByTestId('repository').locator('input')).toHaveValue(name);
  await expect(page.getByTestId('catalog-review')).toContainText(entry.recipe.packageName);
  await expect(page.getByTestId('catalog-yaml').locator('textarea')).toHaveValue(
    new RegExp(`packageName: "${entry.recipe.packageName}"`)
  );

  await page.getByTestId('save-source').click();
  await expect(page.getByTestId('snackbar')).toContainText(`${name} added with the ${entry.recipe.packageName} recipe`);
  await page.getByRole('link', { name }).click();
  await expect(page.getByTestId('source-title')).toHaveText(name);
  const binary = typeof entry.recipe.binaryName === 'string' ? entry.recipe.binaryName : entry.recipe.packageName;
  await expect(page.getByTestId('recipe-summary')).toContainText(`/usr/bin/${binary}`);

  await forget(page.request, entry.owner, entry.repo);
});
