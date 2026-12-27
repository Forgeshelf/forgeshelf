import { HttpError, type IndexStatus, type Release, type Source } from '@forgeshelf/client';
import { flushPromises, mount } from '@vue/test-utils';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { defineComponent, h } from 'vue';
import { createMemoryHistory, createRouter } from 'vue-router';
import { createVuetify } from 'vuetify';

import i18n from '@/plugins/i18n';
import { signInAs } from '@/test/session';
import { routes } from '@/router';
import { client } from '@/services/client';
import SourceDetailView from '@/views/SourceDetailView.vue';

const Inline = defineComponent({
  setup: (_, { slots }) => () => h('div', [slots.activator?.({ props: {} }), slots.default?.()]),
});

const source: Source = {
  id: 's1',
  forgeId: 'f',
  owner: 'sharkdp',
  repo: 'bat',
  enabled: true,
  private: false,
  formats: ['deb'],
  architectures: ['amd64'],
  includePattern: null,
  excludePattern: 'musl',
  keepReleases: 5,
  includePrereleases: true,
  pollIntervalSecs: 3600,
  lastPolledAt: new Date(Date.now() - 60_000).toISOString(),
  lastError: null,
  createdAt: '',
  updatedAt: '',
};

function release(tag: string, assets: number, prerelease = false, index: IndexStatus = { status: 'pending' }): Release {
  return {
    id: tag,
    tag,
    name: `bat ${tag}`,
    prerelease,
    publishedAt: new Date(Date.now() - 86_400_000).toISOString(),
    assets: Array.from({ length: assets }, (_, i) => ({
      id: `${tag}-${i}`,
      name: `bat_${tag}_${i}_amd64.deb`,
      format: 'deb' as const,
      size: 1536 * 1024,
      sha256: 'ab'.repeat(32),
      downloadUrl: `https://github.com/sharkdp/bat/releases/download/${tag}/bat_${i}.deb`,
      built: false,
      index,
    })),
  };
}

async function mountDetail() {
  const router = createRouter({ history: createMemoryHistory(), routes });
  await router.push('/sources/s1');
  const wrapper = mount(SourceDetailView, {
    props: { id: 's1' },
    global: {
      plugins: [createVuetify(), i18n, router],
      stubs: { VDialog: Inline, VSnackbar: Inline, VTooltip: Inline },
    },
  });
  await flushPromises();
  return wrapper;
}

describe('SourceDetailView', () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    vi.spyOn(client, 'listShelves').mockResolvedValue([]);
    vi.spyOn(client, 'getRecipe').mockRejectedValue(new HttpError(404, 'this source has no recipe'));
    vi.spyOn(client, 'getRecipeAccess').mockResolvedValue({ editable: false });
    signInAs();
  });

  it('shows the source, its rules and its releases with packages', async () => {
    vi.spyOn(client, 'getSource').mockResolvedValue(source);
    vi.spyOn(client, 'listReleases').mockResolvedValue([
      release('v0.27.0-rc1', 2, true, { status: 'indexed', package: 'bat', version: '0.27.0~rc1', arch: 'amd64' }),
      release('v0.26.1', 1, false, { status: 'failed', error: 'not an ar archive', retryAt: null }),
      release('v0.24.0', 0),
    ]);
    const wrapper = await mountDetail();
    const text = wrapper.text();

    expect(wrapper.get('[data-test="source-title"]').text()).toBe('sharkdp/bat');
    expect(text).toContain('3 releases, 3 packages stored');
    expect(text).toContain('amd64');
    expect(text).toContain('musl');
    expect(text).toContain('prerelease');
    expect(text).toContain('2 packages');
    expect(text).toContain('no package');

    // Panels render their content when opened.
    for (const title of wrapper.findAll('.v-expansion-panel-title')) await title.trigger('click');
    await flushPromises();
    const opened = wrapper.text();
    expect(opened).toContain('bat_v0.26.1_0_amd64.deb');
    expect(opened).toContain('1.5 MiB');
    expect(opened).toContain('abababababab…');
    expect(opened).toContain('No verifiable package');

    // Header indexing: per package, and summed up in the status card.
    expect(wrapper.get('[data-test="index-summary"]').text()).toMatch(/2 indexed\s*1 failed/);
    const states = wrapper.findAll('[data-test="index-status"]').map((c) => c.text());
    expect(states[0]).toContain('indexed');
    expect(states[0]).toContain('0.27.0~rc1 · amd64');
    expect(states[2]).toContain('failed');
    expect(states[2]).toContain('not an ar archive');
  });

  it('refreshes the list while headers are pending', async () => {
    vi.useFakeTimers();
    try {
      vi.spyOn(client, 'getSource').mockResolvedValue(source);
      const list = vi
        .spyOn(client, 'listReleases')
        .mockResolvedValueOnce([release('v1', 1)])
        .mockResolvedValue([release('v1', 1, false, { status: 'indexed', package: 'bat', version: '1', arch: 'amd64' })]);
      const wrapper = await mountDetail();
      expect(wrapper.get('[data-test="index-summary"]').text()).toContain('1 pending');

      await vi.advanceTimersByTimeAsync(5000);
      expect(list).toHaveBeenCalledTimes(2);
      expect(wrapper.get('[data-test="index-summary"]').text()).not.toContain('pending');

      // Nothing pending any more: no further refresh.
      await vi.advanceTimersByTimeAsync(20_000);
      expect(list).toHaveBeenCalledTimes(2);
      wrapper.unmount();
    } finally {
      vi.useRealTimers();
    }
  });

  it('stops refreshing when left while a request is in flight', async () => {
    vi.useFakeTimers();
    try {
      vi.spyOn(client, 'getSource').mockResolvedValue(source);
      let answer: (r: Release[]) => void = () => {};
      const list = vi
        .spyOn(client, 'listReleases')
        .mockResolvedValueOnce([release('v1', 1)])
        .mockImplementationOnce(() => new Promise((resolve) => (answer = resolve)))
        .mockResolvedValue([release('v1', 1)]);
      const wrapper = await mountDetail();

      // The refresh request is pending when the page is left.
      await vi.advanceTimersByTimeAsync(5000);
      expect(list).toHaveBeenCalledTimes(2);
      wrapper.unmount();
      answer([release('v1', 1)]);
      await vi.advanceTimersByTimeAsync(30_000);
      expect(list).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it('shows the result of "Check now" once the poll has run', async () => {
    vi.useFakeTimers();
    try {
      const polledAt = new Date().toISOString();
      vi.spyOn(client, 'getSource')
        .mockResolvedValueOnce(source)
        .mockResolvedValueOnce(source) // not polled yet
        .mockResolvedValue({ ...source, lastPolledAt: polledAt });
      const list = vi
        .spyOn(client, 'listReleases')
        .mockResolvedValueOnce([])
        .mockResolvedValue([release('v2', 1, false, { status: 'indexed', package: 'bat', version: '2', arch: 'amd64' })]);
      vi.spyOn(client, 'pollSource').mockResolvedValue({ queued: true });
      const wrapper = await mountDetail();
      await wrapper.get('[data-test="poll-source"]').trigger('click');
      await vi.advanceTimersByTimeAsync(2000);
      expect(list).toHaveBeenCalledTimes(1);
      await vi.advanceTimersByTimeAsync(2000);
      expect(list).toHaveBeenCalledTimes(2);
      expect(wrapper.text()).toContain('v2');
      wrapper.unmount();
    } finally {
      vi.useRealTimers();
    }
  });

  it('shows the icon of indexed Android packages, and hides a missing one', async () => {
    vi.spyOn(client, 'getSource').mockResolvedValue(source);
    const indexed: IndexStatus = { status: 'indexed', package: 'org.example', version: '1', arch: 'all' };
    const r = release('v1', 2, false, indexed);
    r.assets[0] = { ...r.assets[0], name: 'app.apk', format: 'apk', sha256: 'cd'.repeat(32) };
    vi.spyOn(client, 'listReleases').mockResolvedValue([r]);
    const wrapper = await mountDetail();
    for (const title of wrapper.findAll('.v-expansion-panel-title')) await title.trigger('click');
    await flushPromises();
    const icons = wrapper.findAll('[data-test="apk-icon"]');
    expect(icons).toHaveLength(1);
    expect(icons[0].attributes('src')).toBe(`/api/v1/assets/${'cd'.repeat(32)}/icon`);
    await icons[0].trigger('error');
    expect(wrapper.find('[data-test="apk-icon"]').exists()).toBe(false);
  });

  it('marks built packages and offers no forge download for them', async () => {
    vi.spyOn(client, 'getSource').mockResolvedValue(source);
    const r = release('v1', 3);
    r.assets[0] = { ...r.assets[0], name: 'bat_1.0_linux_amd64.tar.gz', format: 'raw' };
    r.assets[1] = { ...r.assets[1], name: 'bat_1.0-1_amd64.deb', built: true, downloadUrl: 'built:built/ab/x' };
    vi.spyOn(client, 'listReleases').mockResolvedValue([r]);
    const wrapper = await mountDetail();
    for (const title of wrapper.findAll('.v-expansion-panel-title')) await title.trigger('click');
    await flushPromises();
    const rows = wrapper.findAll('tbody tr').filter((row) => row.text().includes('bat_'));
    const built = rows.find((row) => row.text().includes('bat_1.0-1_amd64.deb'))!;
    expect(built.find('[data-test="built"]').exists()).toBe(true);
    expect(built.find('.mdi-download').exists()).toBe(false);
    const raw = rows.find((row) => row.text().includes('linux_amd64.tar.gz'))!;
    expect(raw.text()).toContain('raw');
    expect(raw.find('[data-test="built"]').exists()).toBe(false);
    expect(raw.find('.mdi-download').exists()).toBe(true);
  });

  it('links only to http(s) downloads', async () => {
    vi.spyOn(client, 'getSource').mockResolvedValue(source);
    const r = release('v1', 2);
    r.assets[1] = { ...r.assets[1], name: 'bat_evil_amd64.deb', downloadUrl: 'javascript:alert(1)' };
    vi.spyOn(client, 'listReleases').mockResolvedValue([r]);
    const wrapper = await mountDetail();
    for (const title of wrapper.findAll('.v-expansion-panel-title')) await title.trigger('click');
    await flushPromises();
    const links = wrapper.findAll('[data-test="download"]');
    expect(links).toHaveLength(1);
    expect(links[0].attributes('href')).toBe(r.assets[0].downloadUrl);
  });

  it('shows the recipe of the source and its builds', async () => {
    vi.spyOn(client, 'getSource').mockResolvedValue(source);
    vi.spyOn(client, 'listReleases').mockResolvedValue([]);
    vi.spyOn(client, 'getRecipe').mockResolvedValue({
      packageName: 'bat',
      assets: [{ pattern: 'amd64', architecture: 'amd64' }],
      revision: 2,
      updatedAt: new Date().toISOString(),
      editable: true,
      warnings: [],
    });
    vi.spyOn(client, 'listBuilds').mockResolvedValue([
      { releaseId: 'r', tag: 'v1', architecture: 'amd64', format: 'deb', input: 'bat.tar.gz', status: 'built', name: 'bat_1-2_amd64.deb' },
    ]);
    const wrapper = await mountDetail();
    expect(wrapper.get('[data-test="recipe-summary"]').text()).toContain('/usr/bin/bat');
    expect(wrapper.get('[data-test="builds"]').text()).toContain('bat_1-2_amd64.deb');
  });

  it("lists the source's own repositories", async () => {
    vi.spyOn(client, 'getSource').mockResolvedValue(source);
    vi.spyOn(client, 'listReleases').mockResolvedValue([]);
    vi.spyOn(client, 'listShelves').mockResolvedValue([
      { id: 'a', format: 'apt', slug: 'gh-sharkdp-bat', sourceId: 's1', visibility: 'public' } as never,
      { id: 'r', format: 'rpm', slug: 'gh-sharkdp-bat', sourceId: 's1', visibility: 'private' } as never,
      { id: 'd', format: 'apt', slug: 'default', sourceId: null, visibility: 'public' } as never,
    ]);
    const wrapper = await mountDetail();
    expect(wrapper.get('[data-test="own-apt"]').text()).toContain(`${window.location.origin}/gh/sharkdp/bat/apt`);
    expect(wrapper.get('[data-test="own-rpm"]').text()).toContain('/gh/sharkdp/bat/rpm/stable');
    expect(wrapper.get('[data-test="own-rpm"]').text()).toContain('Private');
    // The table and its two rows.
    expect(wrapper.findAll('[data-test^="own-"]').length).toBe(3);
  });

  it('explains an empty list before the first check', async () => {
    vi.spyOn(client, 'getSource').mockResolvedValue({ ...source, lastPolledAt: null });
    vi.spyOn(client, 'listReleases').mockResolvedValue([]);
    const wrapper = await mountDetail();
    expect(wrapper.get('[data-test="no-releases"]').text()).toContain('Not checked yet');
  });

  it('shows the last error of the source', async () => {
    vi.spyOn(client, 'getSource').mockResolvedValue({
      ...source,
      lastError: 'repository not found or not accessible',
    });
    vi.spyOn(client, 'listReleases').mockResolvedValue([]);
    const wrapper = await mountDetail();
    expect(wrapper.get('[data-test="last-error"]').text()).toContain('repository not found');
  });

  it('reports a missing source', async () => {
    vi.spyOn(client, 'getSource').mockRejectedValue(new HttpError(404, 'source not found'));
    vi.spyOn(client, 'listReleases').mockRejectedValue(new HttpError(404, 'source not found'));
    const wrapper = await mountDetail();
    expect(wrapper.text()).toContain('This source no longer exists.');
  });
});
