import type { Environment, Shelf } from '@forgeshelf/client';
import { flushPromises, mount } from '@vue/test-utils';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { defineComponent, h } from 'vue';
import { createVuetify } from 'vuetify';

import ShelfEnvironments from '@/components/ShelfEnvironments.vue';
import i18n from '@/plugins/i18n';
import { client } from '@/services/client';

const Inline = defineComponent({
  setup: (_, { slots }) => () => h('div', [slots.activator?.({ props: {} }), slots.default?.()]),
});

const shelf = (format: Shelf['format']) => ({ id: 'sh1', format, slug: 'default' }) as Shelf;

function env(overrides: Partial<Environment> = {}): Environment {
  const version = (packages: number, source: 'snapshot' | 'rollback') => ({
    id: `v${packages}`,
    source,
    sourceId: 'x',
    snapshotPublishedAt: null,
    packages,
    promotedAt: new Date(Date.now() - 60_000).toISOString(),
    promotedBy: null,
  });
  return {
    id: 'e1',
    shelfId: 'sh1',
    name: 'prod',
    channel: 'stable',
    createdAt: new Date().toISOString(),
    versions: [version(3, 'rollback'), version(5, 'snapshot')],
    canRollBack: true,
    ...overrides,
  };
}

async function mountIt(format: Shelf['format'], envs: Environment[], canAdmin = true) {
  vi.spyOn(client, 'listEnvironments').mockResolvedValue(envs);
  const wrapper = mount(ShelfEnvironments, {
    props: { shelf: shelf(format), root: `https://pkg.example/${format}`, canAdmin },
    global: { plugins: [createVuetify(), i18n], stubs: { VDialog: Inline } },
  });
  await flushPromises();
  return wrapper;
}

describe('ShelfEnvironments', () => {
  beforeEach(() => vi.restoreAllMocks());

  it('shows each environment, its address and what it serves', async () => {
    const wrapper = await mountIt('rpm', [env()]);
    const row = wrapper.get('[data-test="env-rpm-prod"]').text();
    expect(row).toContain('https://pkg.example/rpm/prod');
    expect(row).toContain('3 packages');
    expect(row).toContain('rolled back');
    expect(row).toContain('promoted 1 minute ago');
    const apt = await mountIt('apt', [env()]);
    expect(apt.text()).toContain('suite prod of https://pkg.example/apt');
  });

  it('promotes, rolls back and creates, for administrators only', async () => {
    const promote = vi.spyOn(client, 'promoteEnvironment').mockResolvedValue(env());
    const rollback = vi.spyOn(client, 'rollbackEnvironment').mockResolvedValue(env());
    const wrapper = await mountIt('apt', [env()]);
    await wrapper.get('[data-test="promote-env"]').trigger('click');
    await wrapper.get('[data-test="rollback-env"]').trigger('click');
    await flushPromises();
    expect(promote).toHaveBeenCalledWith('e1');
    expect(rollback).toHaveBeenCalledWith('e1');
    expect(wrapper.emitted('notify')?.[0]).toEqual(['“prod” now serves the current channel snapshot.', 'success']);

    const create = vi.spyOn(client, 'createEnvironment').mockResolvedValue(env());
    await wrapper.get('[data-test="create-env-apt"]').trigger('click');
    await wrapper.get('[data-test="env-name"] input').setValue('staging');
    await wrapper.get('form').trigger('submit');
    await flushPromises();
    expect(create).toHaveBeenCalledWith('sh1', 'staging', 'stable');

    const reader = await mountIt('apt', [env()], false);
    expect(reader.find('[data-test="promote-env"]').exists()).toBe(false);
    expect(reader.find('[data-test="create-env-apt"]').exists()).toBe(false);
  });

  it('cannot roll back past the first promotion', async () => {
    const one = env({ versions: env().versions.slice(1), canRollBack: false });
    const wrapper = await mountIt('fdroid', [one]);
    expect(wrapper.get('[data-test="rollback-env"]').attributes('disabled')).toBeDefined();
    expect(wrapper.text()).toContain('https://pkg.example/fdroid/prod/repo');
  });
});
