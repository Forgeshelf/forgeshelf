import { describe, expect, it } from 'vitest';
import { createMemoryHistory, createRouter } from 'vue-router';

import { authGuard, routes } from '@/router';

async function resolve(path: string, signedIn: boolean) {
  const router = createRouter({ history: createMemoryHistory(), routes });
  router.beforeEach((to) => authGuard(to, signedIn));
  await router.push(path);
  return router.currentRoute.value;
}

describe('authGuard', () => {
  it('sends signed-out users to the login page, with a way back', async () => {
    expect((await resolve('/', false)).name).toBe('login');
    const route = await resolve('/sources', false);
    expect(route.name).toBe('login');
  });

  it('keeps the requested page after login', async () => {
    const router = createRouter({ history: createMemoryHistory(), routes });
    router.beforeEach((to) => authGuard(to, false));
    await router.push('/?tab=x');
    expect(router.currentRoute.value.query.redirect).toBe('/?tab=x');
  });

  it('lets signed-in users through and skips the login page', async () => {
    expect((await resolve('/', true)).name).toBe('home');
    expect((await resolve('/login', true)).name).toBe('home');
  });
});
