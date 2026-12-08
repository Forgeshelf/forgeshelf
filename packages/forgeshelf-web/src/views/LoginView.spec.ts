import { type AuthProviders, HttpError } from '@forgeshelf/client';
import { flushPromises, mount } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { defineComponent, h } from 'vue';
import { createMemoryHistory, createRouter } from 'vue-router';
import { createVuetify } from 'vuetify';
import { VApp } from 'vuetify/components';

import i18n from '@/plugins/i18n';
import { routes } from '@/router';
import { client } from '@/services/client';
import LoginView from '@/views/LoginView.vue';

async function mountLogin(path = '/login', providers: AuthProviders = { providers: [], localLogin: 'all', directory: null }) {
  vi.spyOn(client, 'authProviders').mockResolvedValue(providers);
  const router = createRouter({ history: createMemoryHistory(), routes });
  await router.push(path);
  // v-main needs the layout provided by v-app.
  const Page = defineComponent({ render: () => h(VApp, () => h(LoginView)) });
  const wrapper = mount(Page, { global: { plugins: [createVuetify(), i18n, router] } });
  return { wrapper, router };
}

async function fill(wrapper: Awaited<ReturnType<typeof mountLogin>>['wrapper']) {
  const inputs = wrapper.findAll('input');
  await inputs[0].setValue('alice');
  await inputs[1].setValue('pw');
  await wrapper.find('form').trigger('submit');
  await flushPromises();
}

describe('LoginView', () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    vi.restoreAllMocks();
  });

  it('shows a clear message on bad credentials', async () => {
    vi.spyOn(client, 'login').mockRejectedValue(new HttpError(401, 'invalid username or password'));
    const { wrapper } = await mountLogin();
    await fill(wrapper);
    expect(wrapper.get('[data-test="login-error"]').text()).toContain('Invalid username or password');
  });

  it('goes back to the requested page after login', async () => {
    vi.spyOn(client, 'login').mockResolvedValue({
      expiresAt: new Date(Date.now() + 3600_000).toISOString(),
      user: {
        id: 'u1',
        username: 'alice',
        displayName: 'Alice',
        role: 'user',
        permissions: { instance: 'read', shelves: {}, sources: {} },
        provider: null,
        tokenMaxDays: null,
      },
    });
    const { wrapper, router } = await mountLogin('/login?redirect=%2F%3Ftab%3Dreleases');
    await fill(wrapper);
    // The target page is lazy-loaded: wait for the navigation to finish.
    await vi.waitFor(() => expect(router.currentRoute.value.fullPath).toBe('/?tab=releases'));
  });

  it('never redirects to another site', async () => {
    vi.spyOn(client, 'login').mockResolvedValue({
      expiresAt: new Date(Date.now() + 3600_000).toISOString(),
      user: {
        id: 'u1',
        username: 'alice',
        displayName: 'Alice',
        role: 'user',
        permissions: { instance: 'read', shelves: {}, sources: {} },
        provider: null,
        tokenMaxDays: null,
      },
    });
    const { wrapper, router } = await mountLogin('/login?redirect=//evil.example');
    await fill(wrapper);
    await vi.waitFor(() => expect(router.currentRoute.value.name).toBe('home'));
  });

  it('offers the identity providers, keeping where to go back', async () => {
    const { wrapper } = await mountLogin('/login?redirect=%2Fsources', {
      providers: [{ id: 'oidc', name: 'Example SSO', startUrl: '/api/v1/auth/oidc/start' }],
      localLogin: 'admins',
      directory: null,
    });
    await flushPromises();
    const button = wrapper.get('[data-test="provider-oidc"]');
    expect(button.text()).toContain('Sign in with Example SSO');
    expect(button.attributes('href')).toBe('/api/v1/auth/oidc/start?redirect=%2Fsources');
    expect(wrapper.get('[data-test="local-label"]').text()).toContain('administrators');
  });

  it('explains a failed provider sign-in', async () => {
    const { wrapper } = await mountLogin('/login?error=sso_no_account');
    await flushPromises();
    expect(wrapper.get('[data-test="login-error"]').text()).toContain('No account here');
  });

  it('takes up the session opened by a provider and goes on', async () => {
    const resume = vi.spyOn(client, 'session').mockResolvedValue({
      expiresAt: new Date(Date.now() + 3600_000).toISOString(),
      user: {
        id: 'u1',
        username: 'alice',
        displayName: 'Alice',
        role: 'user',
        permissions: { instance: 'read', shelves: {}, sources: {} },
        provider: 'oidc',
        tokenMaxDays: 90,
      },
    });
    const { router } = await mountLogin('/login?sso=done&redirect=%2F%3Ftab%3Dreleases');
    await vi.waitFor(() => expect(router.currentRoute.value.fullPath).toBe('/?tab=releases'));
    expect(resume).toHaveBeenCalled();
  });

  it('tells directory accounts to use the password form', async () => {
    const { wrapper } = await mountLogin('/login', { providers: [], localLogin: 'all', directory: 'Corp LDAP' });
    await flushPromises();
    expect(wrapper.get('[data-test="directory-hint"]').text()).toBe('Sign in with your Corp LDAP account.');
  });
});
