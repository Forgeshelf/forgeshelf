import type { ReadToken } from '@forgeshelf/client';
import { flushPromises, mount } from '@vue/test-utils';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { defineComponent, h } from 'vue';
import { createMemoryHistory, createRouter } from 'vue-router';
import { createVuetify } from 'vuetify';

import i18n from '@/plugins/i18n';
import { routes } from '@/router';
import { client } from '@/services/client';
import { signInAs } from '@/test/session';
import TokensView from '@/views/TokensView.vue';

const Inline = defineComponent({
  setup: (_, { slots }) => () => h('div', [slots.activator?.({ props: {} }), slots.default?.()]),
});

function token(name: string, overrides: Partial<ReadToken> = {}): ReadToken {
  return {
    id: name,
    name,
    createdAt: new Date(Date.now() - 3_600_000).toISOString(),
    lastUsedAt: null,
    expiresAt: null,
    revokedAt: null,
    active: true,
    shelfIds: [],
    scope: 'all',
    ...overrides,
  };
}

async function mountView(tokenMaxDays: number | null = null) {
  const auth = signInAs({ instance: 'maintain' });
  auth.$patch({ user: { ...auth.user!, tokenMaxDays } });
  const router = createRouter({ history: createMemoryHistory(), routes });
  await router.push('/tokens');
  const wrapper = mount(TokensView, {
    global: {
      plugins: [createVuetify(), i18n, router],
      stubs: { VDialog: Inline, VSnackbar: Inline, VSelect: Inline },
    },
  });
  await flushPromises();
  return wrapper;
}

describe('TokensView', () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    vi.spyOn(client, 'listShelves').mockResolvedValue([
      { id: 'd', format: 'apt', slug: 'default', name: 'Default' } as never,
      { id: 't', format: 'rpm', slug: 'team', name: 'Team' } as never,
    ]);
  });

  it('shows what each token reads', async () => {
    vi.spyOn(client, 'listReadTokens').mockResolvedValue([
      token('all'),
      token('team', { shelfIds: ['t'], scope: 'shelves' }),
      token('gone', { scope: 'none' }),
    ]);
    const wrapper = await mountView();
    expect(wrapper.get('[data-test="token-gone"] [data-test="token-scope"]').text()).toBe('No repository any more (deleted)');
    expect(wrapper.get('[data-test="token-all"] [data-test="token-scope"]').text()).toBe('Every repository');
    expect(wrapper.get('[data-test="token-team"] [data-test="token-scope"]').text()).toBe('rpm/team');
  });

  it('lists tokens with their status', async () => {
    vi.spyOn(client, 'listReadTokens').mockResolvedValue([
      token('ci', { lastUsedAt: new Date(Date.now() - 60_000).toISOString() }),
      token('old', { revokedAt: new Date().toISOString(), active: false }),
      token('past', { expiresAt: new Date(Date.now() - 1000).toISOString(), active: false }),
    ]);
    const wrapper = await mountView();
    const ci = wrapper.get('[data-test="token-ci"]').text();
    expect(ci).toContain('Active');
    expect(ci).toContain('1 minute ago');
    expect(ci).toContain('Never');
    expect(wrapper.get('[data-test="token-old"]').text()).toContain('Revoked');
    expect(wrapper.get('[data-test="token-old"]').find('[data-test="revoke-token"]').exists()).toBe(false);
    expect(wrapper.get('[data-test="token-past"]').text()).toContain('Expired');
  });

  it('creates a token with Enter', async () => {
    vi.spyOn(client, 'listReadTokens').mockResolvedValue([]);
    const create = vi.spyOn(client, 'createReadToken').mockResolvedValue({ ...token('ci'), secret: 'fsr_x' });
    const wrapper = await mountView();
    await wrapper.get('[data-test="create-token"]').trigger('click');
    await wrapper.get('[data-test="token-name"] input').setValue('ci');
    await wrapper.get('form').trigger('submit');
    await flushPromises();
    expect(create).toHaveBeenCalledWith('ci', 90, []);
  });

  it('keeps tokens of accounts from a provider within their limit', async () => {
    vi.spyOn(client, 'listReadTokens').mockResolvedValue([]);
    const create = vi.spyOn(client, 'createReadToken').mockResolvedValue({ ...token('ci'), secret: 'fsr_x' });
    const wrapper = await mountView(30);
    await wrapper.get('[data-test="create-token"]').trigger('click');
    await wrapper.get('[data-test="token-name"] input').setValue('ci');
    await wrapper.get('form').trigger('submit');
    await flushPromises();
    expect(create).toHaveBeenCalledWith('ci', 30, []);
  });

  it('shows a new token once, then revokes it after confirmation', async () => {
    const list = vi.spyOn(client, 'listReadTokens').mockResolvedValue([]);
    const create = vi
      .spyOn(client, 'createReadToken')
      .mockResolvedValue({ ...token('ci'), secret: 'fsr_secret' });
    const wrapper = await mountView();
    expect(wrapper.find('[data-test="no-tokens"]').exists()).toBe(true);

    await wrapper.get('[data-test="create-token"]').trigger('click');
    await wrapper.get('[data-test="token-name"] input').setValue(' ci ');
    list.mockResolvedValue([token('ci')]);
    await wrapper.get('form').trigger('submit');
    await flushPromises();
    expect(create).toHaveBeenCalledWith('ci', 90, []);
    expect(wrapper.get('[data-test="token-secret"]').text()).toBe('fsr_secret');
    // Only the explicit button closes the dialog while the secret is shown.
    // (the dialog stub receives the prop as an attribute)
    expect(wrapper.find('[persistent="true"]').exists()).toBe(true);
    await wrapper.get('[data-test="close-token"]').trigger('click');
    expect(wrapper.find('[data-test="token-secret"]').exists()).toBe(false);

    const revoke = vi.spyOn(client, 'revokeReadToken').mockResolvedValue();
    list.mockResolvedValue([token('ci', { revokedAt: new Date().toISOString(), active: false })]);
    await wrapper.get('[data-test="token-ci"] [data-test="revoke-token"]').trigger('click');
    await wrapper.get('[data-test="confirm"]').trigger('click');
    await flushPromises();
    expect(revoke).toHaveBeenCalledWith('ci');
    expect(wrapper.text()).toContain('Token “ci” revoked.');
  });
});
