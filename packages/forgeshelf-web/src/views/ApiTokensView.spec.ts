import type { ApiToken, Permissions } from '@forgeshelf/client';
import { flushPromises, mount } from '@vue/test-utils';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { defineComponent, h } from 'vue';
import { createMemoryHistory, createRouter } from 'vue-router';
import { createVuetify } from 'vuetify';

import i18n from '@/plugins/i18n';
import { routes } from '@/router';
import { client } from '@/services/client';
import { signInAs } from '@/test/session';
import ApiTokensView from '@/views/ApiTokensView.vue';

const Inline = defineComponent({
  setup: (_, { slots }) => () => h('div', [slots.activator?.({ props: {} }), slots.default?.()]),
});

function token(name: string, overrides: Partial<ApiToken> = {}): ApiToken {
  return {
    id: name,
    name,
    scopes: [{ object: 'instance', level: 'read' }],
    createdBy: { id: 'u1', username: 'alice' },
    createdAt: new Date(Date.now() - 3_600_000).toISOString(),
    expiresAt: null,
    lastUsedAt: null,
    revokedAt: null,
    active: true,
    ...overrides,
  };
}

async function mountView(permissions: Partial<Permissions> = { instance: 'maintain' }, tokenMaxDays: number | null = null) {
  const auth = signInAs(permissions);
  auth.$patch({ user: { ...auth.user!, tokenMaxDays } });
  const router = createRouter({ history: createMemoryHistory(), routes });
  await router.push('/api-tokens');
  const wrapper = mount(ApiTokensView, {
    global: {
      plugins: [createVuetify(), i18n, router],
      stubs: { VDialog: Inline, VSnackbar: Inline, VSelect: Inline, VAutocomplete: Inline },
    },
  });
  await flushPromises();
  return wrapper;
}

describe('ApiTokensView', () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    vi.spyOn(client, 'listShelves').mockResolvedValue([{ id: 't', format: 'rpm', slug: 'team', name: 'Team' } as never]);
    vi.spyOn(client, 'listSources').mockResolvedValue([{ id: 's', owner: 'cli', repo: 'cli' } as never]);
  });

  it('lists tokens with their scope and status', async () => {
    vi.spyOn(client, 'listApiTokens').mockResolvedValue([
      token('ci', {
        scopes: [
          { object: 'instance', level: 'read' },
          { object: 'source', id: 's', level: 'maintain' },
          { object: 'shelf', id: 'gone', level: 'admin' },
        ],
        lastUsedAt: new Date(Date.now() - 60_000).toISOString(),
      }),
      token('old', { revokedAt: new Date().toISOString(), active: false }),
    ]);
    const wrapper = await mountView();
    const scope = wrapper.get('[data-test="api-token-ci"] [data-test="api-token-scope"]').text();
    expect(scope).toContain('Instance: Read');
    expect(scope).toContain('Source cli/cli: Maintain');
    expect(scope).toContain('Repository (deleted): Admin');
    expect(wrapper.get('[data-test="api-token-ci"]').text()).toContain('1 minute ago');
    expect(wrapper.get('[data-test="api-token-old"]').text()).toContain('Revoked');
    expect(wrapper.get('[data-test="api-token-old"]').find('[data-test="revoke-api-token"]').exists()).toBe(false);
    // All the user's own: no creator to tell apart.
    expect(wrapper.find('[data-test="api-token-creator"]').exists()).toBe(false);
  });

  it('shows the creator when the list holds tokens of other accounts', async () => {
    vi.spyOn(client, 'listApiTokens').mockResolvedValue([token('ci', { createdBy: { id: 'u2', username: 'bob' } })]);
    const wrapper = await mountView({ instance: 'admin' });
    expect(wrapper.get('[data-test="api-token-creator"]').text()).toBe('bob');
  });

  it('creates a token with its scope, shows it once, then revokes it', async () => {
    const list = vi.spyOn(client, 'listApiTokens').mockResolvedValue([]);
    const create = vi.spyOn(client, 'createApiToken').mockResolvedValue({ ...token('ci'), secret: 'fsa_secret' });
    const wrapper = await mountView();
    expect(wrapper.find('[data-test="no-api-tokens"]').exists()).toBe(true);

    await wrapper.get('[data-test="create-api-token"]').trigger('click');
    await wrapper.get('[data-test="api-token-name"] input').setValue(' ci ');
    list.mockResolvedValue([token('ci')]);
    await wrapper.get('form').trigger('submit');
    await flushPromises();
    // 90 days by default, counted by the server.
    expect(create).toHaveBeenCalledWith('ci', [{ object: 'instance', level: 'read' }], 90);

    expect(wrapper.get('[data-test="api-token-secret"]').text()).toBe('fsa_secret');
    expect(wrapper.find('[persistent="true"]').exists()).toBe(true);
    await wrapper.get('[data-test="close-api-token"]').trigger('click');
    expect(wrapper.find('[data-test="api-token-secret"]').exists()).toBe(false);

    const revoke = vi.spyOn(client, 'revokeApiToken').mockResolvedValue();
    list.mockResolvedValue([token('ci', { revokedAt: new Date().toISOString(), active: false })]);
    await wrapper.get('[data-test="api-token-ci"] [data-test="revoke-api-token"]').trigger('click');
    await wrapper.get('[data-test="confirm"]').trigger('click');
    await flushPromises();
    expect(revoke).toHaveBeenCalledWith('ci');
    expect(wrapper.text()).toContain('API token “ci” revoked.');
  });

  it('waits for a target before creating a source grant', async () => {
    vi.spyOn(client, 'listApiTokens').mockResolvedValue([]);
    const create = vi.spyOn(client, 'createApiToken');
    const wrapper = await mountView();
    await wrapper.get('[data-test="create-api-token"]').trigger('click');
    await wrapper.get('[data-test="api-token-name"] input').setValue('ci');
    await wrapper.get('[data-test="add-scope"]').trigger('click');
    expect(wrapper.find('[data-test="scope-1"]').exists()).toBe(true);
    expect(wrapper.get('[data-test="save-api-token"]').attributes('disabled')).toBeDefined();
    await wrapper.get('form').trigger('submit');
    await flushPromises();
    expect(create).not.toHaveBeenCalled();
  });

  it('offers a user without instance grant only what they hold', async () => {
    vi.spyOn(client, 'listApiTokens').mockResolvedValue([]);
    const shelves = vi.spyOn(client, 'listShelves');
    const getSource = vi.spyOn(client, 'getSource').mockResolvedValue({ id: 's', owner: 'cli', repo: 'cli' } as never);
    const create = vi.spyOn(client, 'createApiToken').mockResolvedValue({ ...token('ci'), secret: 'fsa_x' });
    const wrapper = await mountView({ instance: null, sources: { s: 'maintain' } });
    // The lists need the instance: not even asked for.
    expect(shelves).not.toHaveBeenCalled();
    expect(getSource).toHaveBeenCalledWith('s');
    await wrapper.get('[data-test="create-api-token"]').trigger('click');
    const vm = wrapper.vm as unknown as {
      objects: string[];
      rows: { object: string; id: string | null; level: string }[];
      targets: (o: string) => { value: string; title: string }[];
      levels: (r: unknown) => string[];
    };
    expect(vm.objects).toEqual(['source']);
    expect(vm.rows).toEqual([{ object: 'source', id: null, level: 'read' }]);
    expect(vm.targets('source')).toEqual([{ value: 's', title: 'cli/cli' }]);
    // Before a target is picked, the levels held on any source.
    expect(vm.levels(vm.rows[0])).toEqual(['read', 'maintain']);
    vm.rows[0].id = 's';
    expect(vm.levels(vm.rows[0])).toEqual(['read', 'maintain']);
    vm.rows[0].level = 'maintain';
    await wrapper.get('[data-test="api-token-name"] input').setValue('ci');
    await wrapper.get('form').trigger('submit');
    await flushPromises();
    expect(create).toHaveBeenCalledWith('ci', [{ object: 'source', id: 's', level: 'maintain' }], 90);
  });

  it('shows a shelf by its id when the user cannot list shelves', async () => {
    vi.spyOn(client, 'listApiTokens').mockResolvedValue([token('ci', { scopes: [{ object: 'shelf', id: 'x1', level: 'read' }] })]);
    const wrapper = await mountView({ instance: null, shelves: { x1: 'read' } });
    expect(wrapper.get('[data-test="api-token-ci"] [data-test="api-token-scope"]').text()).toBe('Repository x1: Read');
  });

  it('says so when there is nothing to give', async () => {
    vi.spyOn(client, 'listApiTokens').mockResolvedValue([]);
    const wrapper = await mountView({ instance: null });
    await wrapper.get('[data-test="create-api-token"]').trigger('click');
    expect(wrapper.find('[data-test="nothing-to-delegate"]').exists()).toBe(true);
    expect(wrapper.get('[data-test="save-api-token"]').attributes('disabled')).toBeDefined();
  });
});
