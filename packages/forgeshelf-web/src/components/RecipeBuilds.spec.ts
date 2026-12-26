import { HttpError, type BuildState } from '@forgeshelf/client';
import { flushPromises, mount } from '@vue/test-utils';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { defineComponent, h } from 'vue';
import { createVuetify } from 'vuetify';

import RecipeBuilds from '@/components/RecipeBuilds.vue';
import i18n from '@/plugins/i18n';
import { client } from '@/services/client';
import { signInAs } from '@/test/session';

const Inline = defineComponent({
  setup: (_, { slots }) => () => h('div', [slots.activator?.({ props: {} }), slots.default?.()]),
});

const base = { releaseId: 'r1', tag: 'v1.2.0', architecture: 'amd64', input: 'tool_linux_amd64.tar.gz' };
const builds: BuildState[] = [
  { ...base, format: 'deb', status: 'built', name: 'tool_1.2.0-1_amd64.deb' },
  { ...base, format: 'rpm', status: 'failed', error: 'no file named tool', retryAt: new Date(Date.now() + 3_600_000).toISOString() },
  { ...base, architecture: 'arm64', format: 'deb', input: null, status: 'pending' },
  { releaseId: 'r0', tag: 'v1.1.0', architecture: '', format: null, input: null, status: 'skipped', reason: { code: 'versionAgain', version: '1.1.0', newer: 'v1.1' } },
];

async function mountBuilds() {
  const wrapper = mount(RecipeBuilds, {
    props: { sourceId: 's1' },
    global: { plugins: [createVuetify(), i18n], stubs: { VTooltip: Inline } },
  });
  await flushPromises();
  return wrapper;
}

describe('RecipeBuilds', () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    signInAs();
  });

  it('lists each build with its status, error or reason', async () => {
    vi.spyOn(client, 'listBuilds').mockResolvedValue(builds.filter((b) => b.status !== 'pending'));
    const wrapper = await mountBuilds();

    const built = wrapper.get('[data-test="build-built"]').text();
    expect(built).toContain('v1.2.0');
    expect(built).toContain('amd64');
    expect(built).toContain('deb');
    expect(built).toContain('tool_linux_amd64.tar.gz');
    expect(built).toContain('built');
    expect(built).toContain('tool_1.2.0-1_amd64.deb');
    const failed = wrapper.get('[data-test="build-failed"]').text();
    expect(failed).toContain('no file named tool');
    expect(failed).toContain('retried in 1 hour');
    const skipped = wrapper.get('[data-test="build-skipped"]').text();
    expect(skipped).toContain('Whole release');
    expect(skipped).toContain('Same version 1.1.0 as the newer release v1.1: only that one is built.');
  });

  it('says which release a kept version comes from', async () => {
    vi.spyOn(client, 'listBuilds').mockResolvedValue([
      { releaseId: 'r3', tag: 'v1.1.0', architecture: 'amd64', format: 'deb', input: null, status: 'skipped', reason: { code: 'versionKept', version: '1.1.0', from: 'v1.1.0' } },
    ]);
    const wrapper = await mountBuilds();

    expect(wrapper.get('[data-test="build-skipped"]').text()).toContain(
      'Version 1.1.0 kept from release v1.1.0: its package is published with this release, not built again.',
    );
  });

  it('says which release keeps a published version', async () => {
    vi.spyOn(client, 'listBuilds').mockResolvedValue([
      { releaseId: 'r2', tag: '1.1.0', architecture: '', format: null, input: null, status: 'skipped', reason: { code: 'versionPublished', version: '1.1.0', by: 'v1.1.0' } },
    ]);
    const wrapper = await mountBuilds();

    expect(wrapper.get('[data-test="build-skipped"]').text()).toContain(
      'Version 1.1.0 is already published by release v1.1.0: it keeps it, this one is not built.',
    );
  });

  it('builds the failed packages again, then refreshes the list', async () => {
    const list = vi
      .spyOn(client, 'listBuilds')
      .mockResolvedValueOnce(builds.filter((b) => b.status !== 'pending'))
      .mockResolvedValue([builds[0]]);
    const retry = vi.spyOn(client, 'retryBuilds').mockResolvedValue({ retried: 1 });
    const wrapper = await mountBuilds();

    await wrapper.get('[data-test="retry-builds"]').trigger('click');
    await flushPromises();
    expect(retry).toHaveBeenCalledWith('s1');
    expect(list).toHaveBeenCalledTimes(2);
    expect(wrapper.find('[data-test="build-failed"]').exists()).toBe(false);
    expect(wrapper.emitted('notify')?.[0]).toEqual(['1 failed build is built again.']);
    // Nothing failed any more.
    expect(wrapper.get('[data-test="retry-builds"]').attributes('disabled')).toBeDefined();
  });

  it('offers no retry to readers', async () => {
    signInAs({ instance: 'read' });
    vi.spyOn(client, 'listBuilds').mockResolvedValue(builds);
    const wrapper = await mountBuilds();
    expect(wrapper.find('[data-test="builds"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="retry-builds"]').exists()).toBe(false);
    wrapper.unmount();
  });

  it('refreshes the list while builds are pending', async () => {
    vi.useFakeTimers();
    try {
      const list = vi
        .spyOn(client, 'listBuilds')
        .mockResolvedValueOnce([builds[2]])
        .mockResolvedValue([{ ...base, architecture: 'arm64', format: 'deb', status: 'built', name: 'tool_arm64.deb' }]);
      const wrapper = await mountBuilds();
      expect(wrapper.find('[data-test="build-pending"]').exists()).toBe(true);

      await vi.advanceTimersByTimeAsync(5000);
      expect(list).toHaveBeenCalledTimes(2);
      expect(wrapper.get('[data-test="build-built"]').text()).toContain('tool_arm64.deb');

      // Nothing pending any more: no further refresh.
      await vi.advanceTimersByTimeAsync(20_000);
      expect(list).toHaveBeenCalledTimes(2);
      wrapper.unmount();
    } finally {
      vi.useRealTimers();
    }
  });

  it.each([
    [{ code: 'sourceDisabled' }, 'The source is disabled.'],
    [{ code: 'noFormat' }, 'The source publishes none of the formats a recipe builds.'],
    [{ code: 'architectureNotKept' }, 'The architectures of the source leave this one out.'],
    [{ code: 'noAsset' }, 'No asset of the release matches the pattern.'],
    [{ code: 'noRpmArchitecture' }, 'RPM has no such architecture.'],
    [{ code: 'noArchArchitecture' }, 'Arch Linux has no such architecture.'],
    [{ code: 'noAlpineArchitecture' }, 'Alpine has no such architecture.'],
    [{ code: 'severalAssets', assets: ['a.tar.gz', 'b.tar.gz'] }, 'Several assets match: a.tar.gz, b.tar.gz.'],
    [
      { code: 'invalidRecipe', error: 'packageName "forgeshelf.packages" is reserved' },
      'The recipe no longer passes validation (packageName "forgeshelf.packages" is reserved): nothing is built until it is fixed or removed.',
    ],
  ] as const)('explains a skipped build: %j', async (reason, expected) => {
    vi.spyOn(client, 'listBuilds').mockResolvedValue([
      { ...base, format: 'rpm', input: null, status: 'skipped', reason: reason as never },
    ]);
    const wrapper = await mountBuilds();
    expect(wrapper.get('[data-test="build-skipped"]').text()).toContain(expected);
  });

  it('explains the new skip reasons in French', async () => {
    vi.spyOn(client, 'listBuilds').mockResolvedValue([
      { ...base, architecture: 'mips', format: 'arch', input: null, status: 'skipped', reason: { code: 'noArchArchitecture' } },
      { ...base, architecture: 'mips', format: 'alpine', input: null, status: 'skipped', reason: { code: 'noAlpineArchitecture' } },
      { ...base, architecture: '', format: null, input: null, status: 'skipped', reason: { code: 'invalidRecipe', error: 'reserved' } },
    ]);
    i18n.global.locale.value = 'fr';
    try {
      const wrapper = await mountBuilds();
      const text = wrapper.get('[data-test="builds"]').text();
      expect(text).toContain("Arch Linux n'a pas cette architecture.");
      expect(text).toContain("Alpine n'a pas cette architecture.");
      expect(text).toContain("La recette n'est plus valide (reserved) : rien n'est construit tant qu'elle n'est pas corrigée ou retirée.");
    } finally {
      i18n.global.locale.value = 'en';
    }
  });

  it('lists Arch Linux and Alpine packages', async () => {
    vi.spyOn(client, 'listBuilds').mockResolvedValue([
      { ...base, format: 'arch', status: 'built', name: 'tool-1.2.0-1-x86_64.pkg.tar.zst' },
      { ...base, format: 'alpine', status: 'built', name: 'tool-1.2.0-r0.apk' },
    ]);
    const wrapper = await mountBuilds();
    const rows = wrapper.findAll('[data-test="build-built"]').map((r) => r.text());
    expect(rows[0]).toContain('arch');
    expect(rows[0]).toContain('tool-1.2.0-1-x86_64.pkg.tar.zst');
    expect(rows[1]).toContain('alpine');
    expect(rows[1]).toContain('tool-1.2.0-r0.apk');
  });

  it('lists the input of each format when a pattern is scoped, and a skip of one format', async () => {
    vi.spyOn(client, 'listBuilds').mockResolvedValue([
      { ...base, format: 'deb', status: 'built', name: 'tool_1.2.0-1_amd64.deb' },
      { ...base, format: 'alpine', input: 'tool_linux_amd64_musl.tar.gz', status: 'built', name: 'tool-1.2.0-r0.apk' },
      { ...base, architecture: 'arm64', format: 'deb', input: 'tool_linux_arm64.tar.gz', status: 'pending' },
      { ...base, architecture: 'arm64', format: 'alpine', input: null, status: 'skipped', reason: { code: 'noAsset' } },
    ]);
    const wrapper = await mountBuilds();
    const rows = wrapper.findAll('tbody tr').map((r) => r.text());
    expect(rows).toHaveLength(4);
    expect(rows[0]).toContain('deb');
    expect(rows[0]).toContain('tool_linux_amd64.tar.gz');
    expect(rows[1]).toContain('alpine');
    expect(rows[1]).toContain('tool_linux_amd64_musl.tar.gz');
    expect(rows[1]).toContain('tool-1.2.0-r0.apk');
    expect(rows[2]).toContain('arm64');
    expect(rows[2]).toContain('tool_linux_arm64.tar.gz');
    const skipped = wrapper.get('[data-test="build-skipped"]').text();
    expect(skipped).toContain('arm64');
    expect(skipped).toContain('alpine');
    expect(skipped).not.toContain('Whole release');
    expect(skipped).toContain('No asset of the release matches the pattern.');
  });

  it('lists skipped builds instead of saying there is none yet', async () => {
    vi.spyOn(client, 'listBuilds').mockResolvedValue([
      { ...base, format: 'deb', input: null, status: 'skipped', reason: { code: 'architectureNotKept' } },
      { ...base, architecture: 'arm64', format: 'deb', input: null, status: 'skipped', reason: { code: 'architectureNotKept' } },
    ]);
    const wrapper = await mountBuilds();
    expect(wrapper.find('[data-test="no-builds"]').exists()).toBe(false);
    expect(wrapper.findAll('[data-test="build-skipped"]')).toHaveLength(2);
  });

  it('shows the empty state only for an empty list', async () => {
    vi.spyOn(client, 'listBuilds').mockResolvedValue([]);
    const wrapper = await mountBuilds();
    expect(wrapper.get('[data-test="no-builds"]').text()).toContain('No build yet');
  });

  it('says so when no failed build was waiting', async () => {
    vi.spyOn(client, 'listBuilds').mockResolvedValue(builds.filter((b) => b.status === 'failed'));
    vi.spyOn(client, 'retryBuilds').mockResolvedValue({ retried: 0 });
    const wrapper = await mountBuilds();
    await wrapper.get('[data-test="retry-builds"]').trigger('click');
    await flushPromises();
    expect(wrapper.emitted('notify')?.[0]).toEqual(['Builds requested again: no failed build was waiting.']);
  });

  it('hides the table when the server builds nothing', async () => {
    vi.spyOn(client, 'listBuilds').mockRejectedValue(new HttpError(503, 'packages are not built by this server'));
    const wrapper = await mountBuilds();
    expect(wrapper.text()).toBe('');
  });
});
