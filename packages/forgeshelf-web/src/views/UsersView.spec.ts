import type { ManagedUser, Shelf, Source } from '@forgeshelf/client';
import { flushPromises, mount } from '@vue/test-utils';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { defineComponent, h } from 'vue';
import { createMemoryHistory, createRouter } from 'vue-router';
import { createVuetify } from 'vuetify';

import i18n from '@/plugins/i18n';
import { routes } from '@/router';
import { client } from '@/services/client';
import { signInAs } from '@/test/session';
import UsersView from '@/views/UsersView.vue';

const Inline = defineComponent({
  setup: (_, { slots }) => () => h('div', [slots.activator?.({ props: {} }), slots.default?.()]),
});

function user(username: string, overrides: Partial<ManagedUser> = {}): ManagedUser {
  return {
    id: username,
    username,
    displayName: username.toUpperCase(),
    role: 'user',
    disabledAt: null,
    createdAt: new Date(Date.now() - 3_600_000).toISOString(),
    grants: [],
    provider: null,
    hasPassword: true,
    rolePinned: false,
    externalSubject: null,
    ...overrides,
  };
}

const shelf = { id: 'sh1', format: 'apt', slug: 'default' } as Shelf;
const source = { id: 'so1', owner: 'cli', repo: 'cli' } as Source;

async function mountView(users: ManagedUser[]) {
  signInAs();
  vi.spyOn(client, 'listUsers').mockResolvedValue(users);
  vi.spyOn(client, 'listSources').mockResolvedValue([source]);
  vi.spyOn(client, 'listShelves').mockResolvedValue([shelf]);
  vi.spyOn(client, 'listGroupRules').mockResolvedValue([]);
  const router = createRouter({ history: createMemoryHistory(), routes });
  await router.push('/users');
  const wrapper = mount(UsersView, {
    global: {
      plugins: [createVuetify(), i18n, router],
      stubs: { VDialog: Inline, VSnackbar: Inline },
    },
  });
  await flushPromises();
  return wrapper;
}

describe('UsersView', () => {
  beforeEach(() => vi.restoreAllMocks());

  it('lists accounts with their role, state and permissions', async () => {
    const wrapper = await mountView([
      user('alice', { role: 'admin' }),
      user('bob', {
        disabledAt: new Date().toISOString(),
        grants: [
          { object: 'instance', level: 'read' },
          { object: 'source', id: 'so1', level: 'maintain' },
        ],
      }),
      user('carol'),
    ]);
    expect(wrapper.get('[data-test="user-alice"]').text()).toContain('Everything (administrator)');
    expect(wrapper.get('[data-test="user-alice"]').find('[data-test="edit-grants"]').exists()).toBe(false);
    const bob = wrapper.get('[data-test="user-bob"]');
    expect(bob.find('[data-test="disabled"]').exists()).toBe(true);
    expect(bob.get('[data-test="grants-summary"]').text()).toBe('Whole instance · Read, Source cli/cli · Maintain');
    expect(wrapper.get('[data-test="user-carol"]').text()).toContain('Nothing yet');
  });

  it('creates a user once the form is valid', async () => {
    const create = vi.spyOn(client, 'createUser').mockResolvedValue(user('dave'));
    const wrapper = await mountView([]);
    await wrapper.get('[data-test="create-user"]').trigger('click');
    await wrapper.get('[data-test="user-username"] input').setValue('dave');
    await wrapper.get('[data-test="user-password"] input').setValue('short');
    expect(wrapper.get('[data-test="save-user"]').attributes('disabled')).toBeDefined();
    await wrapper.get('[data-test="user-password"] input').setValue('long enough');
    await wrapper.get('form').trigger('submit');
    await flushPromises();
    expect(create).toHaveBeenCalledWith({ username: 'dave', password: 'long enough', role: 'user' });
    expect(wrapper.text()).toContain('User “dave” created.');
  });

  it('edits an account without changing the password when left empty', async () => {
    const update = vi.spyOn(client, 'updateUser').mockResolvedValue(user('bob'));
    const wrapper = await mountView([user('bob')]);
    await wrapper.get('[data-test="user-bob"] [data-test="edit-user"]').trigger('click');
    await wrapper.get('[data-test="user-display-name"] input').setValue('Bobby');
    await wrapper.get('form').trigger('submit');
    await flushPromises();
    expect(update).toHaveBeenCalledWith('bob', { displayName: 'Bobby', role: 'user', disabled: false });
  });

  it('takes up the new session after changing one s own password', async () => {
    vi.spyOn(client, 'updateUser').mockResolvedValue(user('alice', { id: 'u1', role: 'admin' }));
    const expiresAt = new Date(Date.now() + 7_200_000).toISOString();
    const session = vi.spyOn(client, 'session').mockResolvedValue({
      expiresAt,
      user: { id: 'u1', username: 'alice', displayName: 'Alice', role: 'admin', permissions: { instance: 'admin', shelves: {}, sources: {} }, provider: null, tokenMaxDays: null },
    });
    const wrapper = await mountView([user('alice', { id: 'u1', role: 'admin' }), user('bob')]);
    await wrapper.get('[data-test="user-bob"] [data-test="edit-user"]').trigger('click');
    await wrapper.get('[data-test="user-password"] input').setValue('a new password');
    await wrapper.get('form').trigger('submit');
    await flushPromises();
    expect(session).not.toHaveBeenCalled();
    await wrapper.get('[data-test="user-alice"] [data-test="edit-user"]').trigger('click');
    await wrapper.get('[data-test="user-password"] input').setValue('a new password');
    await wrapper.get('form').trigger('submit');
    await flushPromises();
    expect(session).toHaveBeenCalledOnce();
  });

  it('leaves administrators and their role to administrators', async () => {
    const auth = signInAs();
    vi.spyOn(client, 'listUsers').mockResolvedValue([
      user('root', { role: 'admin' }),
      user('bob'),
      user('sso', { provider: 'oidc', externalSubject: 's1', hasPassword: false }),
    ]);
    vi.spyOn(client, 'listSources').mockResolvedValue([source]);
    vi.spyOn(client, 'listShelves').mockResolvedValue([shelf]);
    vi.spyOn(client, 'listGroupRules').mockResolvedValue([]);
    auth.$patch({ user: { ...auth.user!, role: 'user' } });
    const router = createRouter({ history: createMemoryHistory(), routes });
    await router.push('/users');
    const wrapper = mount(UsersView, {
      global: { plugins: [createVuetify(), i18n, router], stubs: { VDialog: Inline, VSnackbar: Inline } },
    });
    await flushPromises();
    expect(wrapper.find('[data-test="user-root"] [data-test="edit-user"]').exists()).toBe(false);
    await wrapper.get('[data-test="user-bob"] [data-test="edit-user"]').trigger('click');
    expect(wrapper.get('[data-test="user-role"]').classes()).toContain('v-input--disabled');
    expect(wrapper.find('[data-test="link-identity"]').exists()).toBe(false);
    expect(wrapper.find('[data-test="user-password"]').exists()).toBe(true);
    await wrapper.get('[data-test="user-sso"] [data-test="edit-user"]').trigger('click');
    expect(wrapper.find('[data-test="user-password"]').exists()).toBe(false);
  });

  it('replaces the grants of a user', async () => {
    const set = vi.spyOn(client, 'setUserGrants').mockResolvedValue(user('bob'));
    const wrapper = await mountView([user('bob', { grants: [{ object: 'shelf', id: 'sh1', level: 'read' }] })]);
    await wrapper.get('[data-test="user-bob"] [data-test="edit-grants"]').trigger('click');
    expect(wrapper.find('[data-test="grant-row-0"]').exists()).toBe(true);
    await wrapper.get('[data-test="add-grant"]').trigger('click');
    // A row left without a target is ignored.
    await wrapper.get('[data-test="save-grants"]').trigger('click');
    await flushPromises();
    expect(set).toHaveBeenCalledWith('bob', [{ object: 'shelf', id: 'sh1', level: 'read' }]);
    expect(wrapper.text()).toContain('Permissions of “bob” saved.');
  });

  it('keeps grants from a provider out of the editor and shows where they come from', async () => {
    const set = vi.spyOn(client, 'setUserGrants').mockResolvedValue(user('carol'));
    const wrapper = await mountView([
      user('carol', {
        provider: 'oidc',
        hasPassword: false,
        grants: [
          { object: 'instance', level: 'maintain', origin: 'oidc' },
          { object: 'shelf', id: 'sh1', level: 'read', origin: 'local' },
        ],
      }),
    ]);
    expect(wrapper.get('[data-test="user-carol"] [data-test="grants-summary"]').text()).toContain('(OpenID Connect)');
    await wrapper.get('[data-test="user-carol"] [data-test="edit-grants"]').trigger('click');
    expect(wrapper.get('[data-test="provider-grants"]').text()).toContain('OpenID Connect');
    expect(wrapper.find('[data-test="grant-row-1"]').exists()).toBe(false);
    await wrapper.get('[data-test="save-grants"]').trigger('click');
    await flushPromises();
    expect(set).toHaveBeenCalledWith('carol', [{ object: 'shelf', id: 'sh1', level: 'read' }]);
  });

  it('pins the role of an account from a provider', async () => {
    const update = vi.spyOn(client, 'updateUser').mockResolvedValue(user('carol'));
    const wrapper = await mountView([user('bob'), user('carol', { provider: 'oidc', hasPassword: false })]);
    await wrapper.get('[data-test="user-bob"] [data-test="edit-user"]').trigger('click');
    expect(wrapper.find('[data-test="user-role-pinned"]').exists()).toBe(false);
    await wrapper.get('[data-test="user-carol"] [data-test="edit-user"]').trigger('click');
    await wrapper.get('[data-test="user-role-pinned"] input').setValue(true);
    await wrapper.get('form').trigger('submit');
    await flushPromises();
    expect(update).toHaveBeenCalledWith('carol', { displayName: 'CAROL', role: 'user', disabled: false, rolePinned: true });
  });

  it('clears the failed sign-ins of an account', async () => {
    const unlock = vi.spyOn(client, 'unlockUser').mockResolvedValue();
    const wrapper = await mountView([user('bob')]);
    expect(wrapper.find('[data-test="unlock-user"]').exists()).toBe(false);
    await wrapper.get('[data-test="user-bob"] [data-test="edit-user"]').trigger('click');
    await wrapper.get('[data-test="unlock-user"]').trigger('click');
    await flushPromises();
    expect(unlock).toHaveBeenCalledWith('bob');
  });

  it('shows the provider of an account and links or unlinks an identity', async () => {
    const link = vi
      .spyOn(client, 'linkIdentity')
      .mockResolvedValue(user('bob', { provider: 'oidc', externalSubject: 'sub-1' }));
    const unlink = vi.spyOn(client, 'unlinkIdentity').mockResolvedValue(user('bob'));
    const wrapper = await mountView([user('bob'), user('carol', { provider: 'oidc', hasPassword: false, externalSubject: 'c' })]);
    expect(wrapper.get('[data-test="user-carol"] [data-test="user-provider"]').text()).toContain('OpenID Connect');
    expect(wrapper.find('[data-test="user-bob"] [data-test="user-provider"]').exists()).toBe(false);

    await wrapper.get('[data-test="user-bob"] [data-test="edit-user"]').trigger('click');
    expect(wrapper.get('[data-test="link-identity"]').attributes('disabled')).toBeDefined();
    await wrapper.get('[data-test="identity-subject"] input').setValue(' sub-1 ');
    await wrapper.get('[data-test="link-identity"]').trigger('click');
    await flushPromises();
    expect(link).toHaveBeenCalledWith('bob', 'oidc', 'sub-1');
    expect(wrapper.get('[data-test="identity-linked"]').text()).toContain('sub-1');
    await wrapper.get('[data-test="unlink-identity"]').trigger('click');
    await flushPromises();
    expect(unlink).toHaveBeenCalledWith('bob');

    // Without a password, unlinking is not offered.
    await wrapper.get('[data-test="user-carol"] [data-test="edit-user"]').trigger('click');
    expect(wrapper.get('[data-test="unlink-identity"]').attributes('disabled')).toBeDefined();
  });
});
