import type { Shelf, SigningKey } from '@forgeshelf/client';
import { flushPromises, mount } from '@vue/test-utils';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { defineComponent, h } from 'vue';
import { createMemoryHistory, createRouter } from 'vue-router';
import { createVuetify } from 'vuetify';

import i18n from '@/plugins/i18n';
import { routes } from '@/router';
import { client } from '@/services/client';
import { signInAs } from '@/test/session';
import RepositoriesView from '@/views/RepositoriesView.vue';

const Inline = defineComponent({
  setup: (_, { slots }) => () => h('div', [slots.activator?.({ props: {} }), slots.default?.()]),
});

const empty = { packages: 0, pending: 0, invalid: 0, published: null };

function shelf(format: Shelf['format'], overrides: Partial<Shelf> = {}): Shelf {
  return {
    id: format,
    format,
    packageFormat: format === 'apt' ? 'deb' : format === 'rpm' ? 'rpm' : 'apk',
    slug: 'default',
    name: 'Default',
    visibility: 'public',
    autoInclude: true,
    sourceId: null,
    ownKey: null,
    sources: [],
    channels: { stable: empty, prerelease: empty },
    ...overrides,
  };
}

const key: SigningKey = {
  fingerprint: '5057532EFF06E9B9D6E19044E46D215F63037D4A',
  algorithm: 'ed25519',
  createdAt: '2026-12-09T00:00:00Z',
  publicKey: '-----BEGIN PGP PUBLIC KEY BLOCK-----',
  fdroid: {
    fingerprint: 'ab'.repeat(32),
    algorithm: 'rsa3072',
    createdAt: '2026-12-09T00:00:00Z',
    certificate: '-----BEGIN CERTIFICATE-----',
  },
};

async function mountView() {
  const router = createRouter({ history: createMemoryHistory(), routes });
  await router.push('/repositories');
  const wrapper = mount(RepositoriesView, {
    global: { plugins: [createVuetify(), i18n, router], stubs: { VSnackbar: Inline, VDialog: Inline } },
  });
  await flushPromises();
  return wrapper;
}

describe('RepositoriesView', () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    vi.spyOn(client, 'listEnvironments').mockResolvedValue([]);
    vi.spyOn(client, 'listSources').mockResolvedValue([
      { id: 's1', owner: 'cli', repo: 'cli', formats: ['deb'] } as never,
      { id: 's2', owner: 'app', repo: 'app', formats: ['apk'] } as never,
    ]);
    signInAs({ instance: 'read' });
  });

  it('shows each shelf with its channels and sources, and the signing key', async () => {
    vi.spyOn(client, 'listShelves').mockResolvedValue([
      shelf('apt', {
        sources: [{ id: 's1', forgeId: 'f', owner: 'cli', repo: 'cli', enabled: true }],
        channels: {
          stable: {
            packages: 8,
            pending: 0,
            invalid: 0,
            published: { publishedAt: new Date(Date.now() - 120_000).toISOString(), packages: 8 },
          },
          prerelease: { packages: 9, pending: 2, invalid: 1, published: null },
        },
      }),
      shelf('fdroid'),
      shelf('rpm', { visibility: 'private' }),
    ]);
    vi.spyOn(client, 'getSigningKey').mockResolvedValue(key);
    const wrapper = await mountView();

    const apt = wrapper.get('[data-test="shelf-apt"]').text();
    expect(apt).toContain('APT');
    expect(apt).toContain('Public');
    expect(apt).toContain('8 packages');
    expect(apt).toContain('2 pending');
    expect(apt).toContain('1 invalid');
    expect(apt).toContain('cli/cli');
    expect(wrapper.get('[data-test="published-stable"]').text()).toBe('published 2 minutes ago');
    expect(wrapper.get('[data-test="published-prerelease"]').text()).toBe('not published yet');
    const origin = window.location.origin;
    expect(wrapper.get('[data-test="shelf-apt"] [data-test="url-stable"]').text()).toBe(`${origin}/apt`);
    expect(wrapper.get('[data-test="shelf-rpm"] [data-test="url-prerelease"]').text()).toBe(
      `${origin}/rpm/prerelease`
    );

    const rpm = wrapper.get('[data-test="shelf-rpm"]').text();
    expect(rpm).toContain('Private');
    expect(rpm).toContain('No source publishes .rpm files yet.');
    expect(wrapper.get('[data-test="shelf-fdroid"] [data-test="url-stable"]').text()).toBe(
      `${window.location.origin}/fdroid/repo`
    );

    expect(wrapper.get('[data-test="fingerprint"]').text()).toBe(
      '5057 532E FF06 E9B9 D6E1 9044 E46D 215F 6303 7D4A'
    );
    expect(wrapper.get('[data-test="fdroid-fingerprint"]').text()).toBe(('AB'.repeat(2) + ' ').repeat(16).trim());
    expect(wrapper.get('[data-test="signing-key"]').text()).toContain('ed25519');
  });

  it('lets administrators switch a repository to private', async () => {
    signInAs({ instance: 'admin' });
    vi.spyOn(client, 'listShelves').mockResolvedValue([shelf('apt')]);
    vi.spyOn(client, 'getSigningKey').mockResolvedValue(key);
    const set = vi.spyOn(client, 'setShelfVisibility').mockResolvedValue(shelf('apt', { visibility: 'private' }));
    const wrapper = await mountView();

    await wrapper.get('[data-test="toggle-visibility"]').trigger('click');
    expect(wrapper.text()).toContain('lose access');
    await wrapper.get('[data-test="confirm"]').trigger('click');
    await flushPromises();
    expect(set).toHaveBeenCalledWith('apt', 'private');
    expect(wrapper.get('[data-test="shelf-apt"]').text()).toContain('Private');
  });

  it('lets a shelf administrator switch that shelf only', async () => {
    signInAs({ instance: 'read', shelves: { apt: 'admin' } });
    vi.spyOn(client, 'listShelves').mockResolvedValue([shelf('apt'), shelf('rpm')]);
    vi.spyOn(client, 'getSigningKey').mockResolvedValue(key);
    const wrapper = await mountView();
    expect(wrapper.find('[data-test="shelf-apt"] [data-test="toggle-visibility"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="shelf-rpm"] [data-test="toggle-visibility"]').exists()).toBe(false);
  });

  it('hides the visibility switch from other users', async () => {
    vi.spyOn(client, 'listShelves').mockResolvedValue([shelf('apt')]);
    vi.spyOn(client, 'getSigningKey').mockResolvedValue(key);
    const wrapper = await mountView();
    expect(wrapper.find('[data-test="toggle-visibility"]').exists()).toBe(false);
  });

  it('keeps the shelves when only the signing key fails', async () => {
    vi.spyOn(client, 'listShelves').mockResolvedValue([shelf('apt')]);
    vi.spyOn(client, 'getSigningKey').mockRejectedValue(new Error('boom'));
    const wrapper = await mountView();
    expect(wrapper.find('[data-test="shelf-apt"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="key-error"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="load-error"]').exists()).toBe(false);
  });

  it('marks disabled sources in words, not only by colour', async () => {
    vi.spyOn(client, 'listShelves').mockResolvedValue([
      shelf('apt', { sources: [{ id: 's1', forgeId: 'f', owner: 'cli', repo: 'cli', enabled: false }] }),
    ]);
    vi.spyOn(client, 'getSigningKey').mockResolvedValue(key);
    const wrapper = await mountView();
    expect(wrapper.get('[data-test="shelf-sources"]').text()).toContain('cli/cli (disabled)');
  });

  it('reports a loading error', async () => {
    vi.spyOn(client, 'listShelves').mockRejectedValue(new Error('boom'));
    vi.spyOn(client, 'getSigningKey').mockResolvedValue(key);
    const wrapper = await mountView();
    expect(wrapper.find('[data-test="load-error"]').exists()).toBe(true);
  });

  it('gives installation commands per channel, with a token for a private shelf', async () => {
    vi.spyOn(client, 'listShelves').mockResolvedValue([shelf('apt'), shelf('rpm', { visibility: 'private' })]);
    vi.spyOn(client, 'getSigningKey').mockResolvedValue(key);
    const wrapper = await mountView();

    await wrapper.get('[data-test="install-apt"] button').trigger('click');
    await flushPromises();
    const apt = () => wrapper.get('[data-test="snippet-apt"]').text();
    expect(apt()).toContain(`URIs: ${window.location.origin}/apt`);
    expect(apt()).toContain('Suites: stable');
    expect(apt()).not.toContain('auth.conf');
    await wrapper.get('[data-test="install-apt"] [data-test="install-prerelease"]').trigger('click');
    await wrapper.get('[data-test="install-apt"] [data-test="install-token"]').trigger('click');
    expect(apt()).toContain('Suites: prerelease');
    expect(apt()).toContain('password <TOKEN>');

    await wrapper.get('[data-test="install-rpm"] button').trigger('click');
    await flushPromises();
    expect(wrapper.get('[data-test="snippet-rpm"]').text()).toContain('password=<TOKEN>');
    expect(
      wrapper.get('[data-test="install-rpm"] [data-test="install-anonymous"]').attributes('disabled')
    ).toBeDefined();
  });

  it('gives the F-Droid address with its fingerprint, as text and QR code', async () => {
    vi.spyOn(client, 'listShelves').mockResolvedValue([shelf('fdroid')]);
    vi.spyOn(client, 'getSigningKey').mockResolvedValue(key);
    const wrapper = await mountView();
    await wrapper.get('[data-test="install-fdroid"] button').trigger('click');
    await flushPromises();
    const url = () => wrapper.get('[data-test="snippet-fdroid"]').text();
    expect(url()).toBe(`${window.location.origin}/fdroid/repo?fingerprint=${'AB'.repeat(32)}`);
    expect(wrapper.get('[data-test="fdroid-qr"]').html()).toContain('<svg');

    await wrapper.get('[data-test="install-fdroid"] [data-test="install-prerelease"]').trigger('click');
    expect(url()).toContain('/fdroid/prerelease/repo?');
    // With a token: credentials in the address, no QR code of a placeholder.
    await wrapper.get('[data-test="install-fdroid"] [data-test="install-token"]').trigger('click');
    expect(url()).toContain('//token:<TOKEN>@');
    expect(wrapper.find('[data-test="fdroid-qr"]').exists()).toBe(false);
  });

  it('lets instance administrators create, edit and delete repositories', async () => {
    signInAs({ instance: 'admin' });
    const team = shelf('apt', { id: 'team', slug: 'team', name: 'Team', autoInclude: false });
    vi.spyOn(client, 'listShelves').mockResolvedValue([shelf('apt'), team]);
    vi.spyOn(client, 'getSigningKey').mockResolvedValue(key);
    const create = vi.spyOn(client, 'createShelf').mockResolvedValue(team);
    const remove = vi.spyOn(client, 'deleteShelf').mockResolvedValue();
    const wrapper = await mountView();

    const card = wrapper.get('[data-test="shelf-apt-team"]');
    expect(card.text()).toContain('APT · Team');
    expect(card.text()).toContain('/s/team/apt');
    expect(wrapper.get('[data-test="shelf-apt"]').find('[data-test="delete-shelf"]').exists()).toBe(false);

    await wrapper.get('[data-test="create-shelf"]').trigger('click');
    await wrapper.get('[data-test="shelf-slug"] input').setValue('gh-mobile');
    await wrapper.get('[data-test="shelf-name"] input').setValue('Mobile');
    await wrapper.get('[data-test="shelf-format-fdroid"]').trigger('click');
    await wrapper.get('[data-test="shelf-auto"] input').setValue(true);
    await wrapper.get('#shelf-form').trigger('submit');
    await flushPromises();
    expect(create, 'gh- is kept for the sources').not.toHaveBeenCalled();
    await wrapper.get('[data-test="shelf-slug"] input').setValue('mobile');
    await wrapper.get('#shelf-form').trigger('submit');
    await flushPromises();
    expect(create).toHaveBeenCalledWith({
      format: 'fdroid',
      slug: 'mobile',
      name: 'Mobile',
      visibility: 'public',
      autoInclude: true,
      sourceIds: [],
    });

    await card.get('[data-test="delete-shelf"]').trigger('click');
    await wrapper.get('[data-test="confirm"]').trigger('click');
    await flushPromises();
    expect(remove).toHaveBeenCalledWith('team');
  });

  it('lets administrators by grant create and delete repositories', async () => {
    signInAs({ instance: 'admin' }, 'user');
    vi.spyOn(client, 'listShelves').mockResolvedValue([shelf('apt', { id: 'team', slug: 'team', name: 'Team' })]);
    vi.spyOn(client, 'getSigningKey').mockResolvedValue(key);
    const wrapper = await mountView();
    expect(wrapper.find('[data-test="create-shelf"]').exists()).toBe(true);
    expect(wrapper.get('[data-test="shelf-apt-team"]').find('[data-test="delete-shelf"]').exists()).toBe(true);
  });

  it('keeps creation and deletion from shelf administrators', async () => {
    signInAs({ instance: 'read', shelves: { team: 'admin' } });
    vi.spyOn(client, 'listShelves').mockResolvedValue([shelf('apt', { id: 'team', slug: 'team', name: 'Team' })]);
    vi.spyOn(client, 'getSigningKey').mockResolvedValue(key);
    const wrapper = await mountView();
    expect(wrapper.find('[data-test="create-shelf"]').exists()).toBe(false);
    const card = wrapper.get('[data-test="shelf-apt-team"]');
    expect(card.find('[data-test="toggle-key"]').exists()).toBe(true);
    expect(card.find('[data-test="delete-shelf"]').exists()).toBe(false);
  });

  it('switches a repository to a key of its own', async () => {
    signInAs({ instance: 'admin' });
    vi.spyOn(client, 'listShelves').mockResolvedValue([shelf('fdroid')]);
    vi.spyOn(client, 'getSigningKey').mockResolvedValue(key);
    const own = { fingerprint: 'cd'.repeat(32), algorithm: 'rsa3072', createdAt: new Date().toISOString() };
    const createKey = vi.spyOn(client, 'createShelfKey').mockResolvedValue(shelf('fdroid', { ownKey: own }));
    const wrapper = await mountView();
    await wrapper.get('[data-test="shelf-fdroid"] [data-test="toggle-key"]').trigger('click');
    expect(wrapper.text()).toContain('must import the new key');
    await wrapper.get('[data-test="confirm"]').trigger('click');
    await flushPromises();
    expect(createKey).toHaveBeenCalledWith('fdroid');
    expect(wrapper.get('[data-test="own-key"]').text()).toContain('rsa3072');
    // The F-Droid address carries the repository's own fingerprint.
    await wrapper.get('[data-test="install-fdroid"] button').trigger('click');
    await flushPromises();
    expect(wrapper.get('[data-test="snippet-fdroid"]').text()).toContain(`fingerprint=${'CD'.repeat(32)}`);
  });
});
