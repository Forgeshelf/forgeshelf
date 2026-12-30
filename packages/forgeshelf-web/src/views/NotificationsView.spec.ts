import type { NotificationChannel } from '@forgeshelf/client';
import { flushPromises, mount } from '@vue/test-utils';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { defineComponent, h } from 'vue';
import { createMemoryHistory, createRouter } from 'vue-router';
import { createVuetify } from 'vuetify';

import i18n from '@/plugins/i18n';
import { routes } from '@/router';
import { client } from '@/services/client';
import NotificationsView from '@/views/NotificationsView.vue';

const Inline = defineComponent({
  setup: (_, { slots }) => () => h('div', [slots.activator?.({ props: {} }), slots.default?.()]),
});

function channel(name: string, overrides: Partial<NotificationChannel> = {}): NotificationChannel {
  return {
    id: name,
    name,
    target: { kind: 'webhook', url: 'https://ci.example/…', hasSecret: true },
    enabled: true,
    includePrereleases: false,
    sourceIds: [],
    createdAt: new Date().toISOString(),
    lastSentAt: null,
    lastError: null,
    unreadable: null,
    ...overrides,
  };
}

async function mountView(channels: NotificationChannel[], emailConfigured = true) {
  vi.spyOn(client, 'listNotifications').mockResolvedValue({ emailConfigured, channels });
  vi.spyOn(client, 'listSources').mockResolvedValue([{ id: 's1', owner: 'cli', repo: 'cli' } as never]);
  const router = createRouter({ history: createMemoryHistory(), routes });
  await router.push('/notifications');
  const wrapper = mount(NotificationsView, {
    global: { plugins: [createVuetify(), i18n, router], stubs: { VDialog: Inline, VSnackbar: Inline } },
  });
  await flushPromises();
  return wrapper;
}

describe('NotificationsView', () => {
  beforeEach(() => vi.restoreAllMocks());

  it('lists channels with what they announce and their last delivery', async () => {
    const wrapper = await mountView([
      channel('ci', { lastSentAt: new Date(Date.now() - 60_000).toISOString() }),
      channel('phones', {
        target: { kind: 'ntfy', server: 'https://ntfy.sh', hasToken: false, serverNeedsTopic: false },
        sourceIds: ['s1'],
        includePrereleases: true,
        lastSentAt: new Date().toISOString(),
        lastError: 'HTTP 403',
      }),
    ]);
    expect(wrapper.get('[data-test="channel-ci"]').text()).toContain('Every source · releases');
    expect(wrapper.get('[data-test="channel-ci"] [data-test="last-delivery"]').text()).toBe('Sent 1 minute ago');
    const phones = wrapper.get('[data-test="channel-phones"]').text();
    expect(phones).toContain('https://ntfy.sh/…');
    expect(phones).toContain('cli/cli · releases and prereleases');
    expect(phones).toContain('HTTP 403');
  });

  it('creates an ntfy channel', async () => {
    const create = vi.spyOn(client, 'createNotification').mockResolvedValue(channel('x'));
    const wrapper = await mountView([]);
    await wrapper.get('[data-test="create-channel"]').trigger('click');
    await wrapper.get('[data-test="channel-name"] input').setValue('phones');
    await wrapper.get('[data-test="kind-ntfy"]').trigger('click');
    await wrapper.get('[data-test="channel-topic"] input').setValue('releases');
    await wrapper.get('form').trigger('submit');
    await flushPromises();
    expect(create).toHaveBeenCalledWith({
      name: 'phones',
      target: { kind: 'ntfy', server: 'https://ntfy.sh', topic: 'releases', token: undefined },
      enabled: true,
      includePrereleases: false,
      sourceIds: [],
    });
  });

  it('keeps a stored secret unless replaced', async () => {
    const update = vi.spyOn(client, 'updateNotification').mockResolvedValue(channel('ci'));
    const wrapper = await mountView([channel('ci')]);
    await wrapper.get('[data-test="channel-ci"] [data-test="edit-channel"]').trigger('click');
    expect(wrapper.text()).toContain('Leave empty to keep the stored one.');
    expect(wrapper.text()).toContain('Leave empty to keep the current address, shown without its path.');
    expect(wrapper.get('[data-test="channel-url"] input').attributes('placeholder')).toBe('https://ci.example/…');
    await wrapper.get('form').trigger('submit');
    await flushPromises();
    expect(update.mock.calls[0][1].target).toEqual({ kind: 'webhook', url: undefined, secret: undefined });
  });

  it('asks for the secret again when the destination changes', async () => {
    const update = vi.spyOn(client, 'updateNotification').mockResolvedValue(channel('ci'));
    const wrapper = await mountView([channel('ci')]);
    await wrapper.get('[data-test="channel-ci"] [data-test="edit-channel"]').trigger('click');
    await wrapper.get('[data-test="channel-url"] input').setValue('https://other.example/hook');
    expect(wrapper.text()).toContain('The destination changes: type the secret again, or remove it.');
    expect(wrapper.get('[data-test="save-channel"]').attributes('disabled')).toBeDefined();
    await wrapper.get('[data-test="channel-secret"] input').setValue('whsec_2');
    expect(wrapper.get('[data-test="save-channel"]').attributes('disabled')).toBeUndefined();
    await wrapper.get('form').trigger('submit');
    await flushPromises();
    expect(update.mock.calls[0][1].target).toEqual({ kind: 'webhook', url: 'https://other.example/hook', secret: 'whsec_2' });
  });

  it('keeps the ntfy topic it never shows, unless a new one is typed', async () => {
    const update = vi.spyOn(client, 'updateNotification').mockResolvedValue(channel('phones'));
    const wrapper = await mountView([
      channel('phones', { target: { kind: 'ntfy', server: 'https://ntfy.sh', hasToken: true, serverNeedsTopic: false } }),
    ]);
    await wrapper.get('[data-test="channel-phones"] [data-test="edit-channel"]').trigger('click');
    expect(wrapper.text()).toContain('Leave empty to keep the current topic.');
    await wrapper.get('form').trigger('submit');
    await flushPromises();
    expect(update.mock.calls[0][1].target).toEqual({ kind: 'ntfy', server: 'https://ntfy.sh', topic: undefined, token: undefined });

    await wrapper.get('[data-test="channel-phones"] [data-test="edit-channel"]').trigger('click');
    await wrapper.get('[data-test="channel-topic"] input').setValue('other');
    expect(wrapper.text()).toContain('The destination changes: type the secret again, or remove it.');
    expect(wrapper.get('[data-test="save-channel"]').attributes('disabled')).toBeDefined();
  });

  it('asks for every setting of a channel that does not decrypt', async () => {
    const update = vi.spyOn(client, 'updateNotification').mockResolvedValue(channel('ci'));
    const reason = 'its settings do not decrypt: sealed with key 0a1b2c3d, which is not configured';
    const wrapper = await mountView([
      channel('ci', { target: { kind: 'webhook', url: '…', hasSecret: false }, unreadable: reason }),
      channel('phones', {
        target: { kind: 'ntfy', server: '…', hasToken: false, serverNeedsTopic: true },
        unreadable: reason,
      }),
    ]);
    const destination = wrapper.get('[data-test="channel-ci"] [data-test="destination"]');
    expect(destination.text()).toBe('Settings encrypted with a key that is not configured: enter them again, or configure that key.');
    expect(destination.attributes('title')).toBe(reason);

    await wrapper.get('[data-test="channel-ci"] [data-test="edit-channel"]').trigger('click');
    expect(wrapper.find('[data-test="channel-unreadable"]').exists()).toBe(true);
    expect(wrapper.text()).not.toContain('Leave empty to keep the current address');
    expect(wrapper.get('[data-test="save-channel"]').attributes('disabled')).toBeDefined();
    await wrapper.get('[data-test="channel-url"] input').setValue('https://ci.example/hook');
    await wrapper.get('form').trigger('submit');
    await flushPromises();
    expect(update.mock.calls[0][1].target).toEqual({ kind: 'webhook', url: 'https://ci.example/hook', secret: undefined });

    await wrapper.get('[data-test="channel-phones"] [data-test="edit-channel"]').trigger('click');
    expect(wrapper.get('[data-test="channel-server"] input').element).toHaveProperty('value', 'https://ntfy.sh');
    expect(wrapper.text()).not.toContain('Leave empty to keep the current topic.');
    expect(wrapper.text()).not.toContain('The server changes');
    expect(wrapper.get('[data-test="save-channel"]').attributes('disabled')).toBeDefined();
  });

  it('asks for the topic again when the ntfy server changes', async () => {
    const wrapper = await mountView([
      channel('phones', { target: { kind: 'ntfy', server: 'https://ntfy.sh', hasToken: false, serverNeedsTopic: false } }),
    ]);
    await wrapper.get('[data-test="channel-phones"] [data-test="edit-channel"]').trigger('click');
    await wrapper.get('[data-test="channel-server"] input').setValue('https://ntfy.invalid');
    expect(wrapper.text()).toContain('The server changes: type the topic again.');
    expect(wrapper.get('[data-test="save-channel"]').attributes('disabled')).toBeDefined();
    await wrapper.get('[data-test="channel-topic"] input').setValue('releases');
    expect(wrapper.get('[data-test="save-channel"]').attributes('disabled')).toBeUndefined();
  });

  it('asks for the topic of a stored server it cannot show in full', async () => {
    const wrapper = await mountView([
      channel('phones', { target: { kind: 'ntfy', server: 'https://ntfy.sh', hasToken: true, serverNeedsTopic: true } }),
    ]);
    await wrapper.get('[data-test="channel-phones"] [data-test="edit-channel"]').trigger('click');
    expect(wrapper.text()).toContain('The server changes: type the topic again.');
    expect(wrapper.get('[data-test="save-channel"]').attributes('disabled')).toBeDefined();
  });

  it('sends a test and says how it went', async () => {
    vi.spyOn(client, 'testNotification').mockResolvedValue({ ok: false, error: 'HTTP 500' });
    const wrapper = await mountView([channel('ci')]);
    await wrapper.get('[data-test="test-channel"]').trigger('click');
    await flushPromises();
    expect(wrapper.text()).toContain('Test failed: HTTP 500');
  });

  it('warns when email is not configured', async () => {
    const wrapper = await mountView([], false);
    await wrapper.get('[data-test="create-channel"]').trigger('click');
    await wrapper.get('[data-test="kind-email"]').trigger('click');
    expect(wrapper.find('[data-test="email-off"]').exists()).toBe(true);
  });
});
