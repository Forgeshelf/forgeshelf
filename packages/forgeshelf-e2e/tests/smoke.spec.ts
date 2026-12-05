import { expect, test } from '@playwright/test';

import { ADMIN_PASSWORD, ADMIN_USERNAME, API_PORT } from '../fixtures/env';

test('the initial administrator can log in through the API', async ({ request }) => {
  const api = `http://127.0.0.1:${API_PORT}/api/v1`;
  const login = await request.post(`${api}/auth/login`, {
    data: { username: ADMIN_USERNAME, password: ADMIN_PASSWORD },
  });
  expect(login.status()).toBe(200);
  const { token } = await login.json();

  const me = await request.get(`${api}/auth/me`, {
    headers: { Authorization: `Bearer ${token}` },
  });
  expect(await me.json()).toMatchObject({ username: ADMIN_USERNAME, role: 'admin' });
});

test('the app opens on the login page when signed out', async ({ page }) => {
  await page.goto('/');
  await expect(page).toHaveURL(/\/login$/);
  await expect(page.getByRole('button', { name: 'Sign in' })).toBeVisible();
});
