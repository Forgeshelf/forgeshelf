import type { Source, SourceInput } from '@forgeshelf/client';
import { HttpError } from '@forgeshelf/client';
import { flushPromises, mount } from '@vue/test-utils';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { defineComponent, h } from 'vue';
import { createVuetify } from 'vuetify';

import SourceDialog from '@/components/SourceDialog.vue';
import i18n from '@/plugins/i18n';
import { client } from '@/services/client';

// The overlay needs browser APIs happy-dom lacks; the form is what we test.
const InlineDialog = defineComponent({
  setup: (_, { slots }) => () => h('div', slots.default?.()),
});

function mountDialog(source: Source | null = null) {
  return mount(SourceDialog, {
    props: { modelValue: true, source, error: null, saving: false },
    global: { plugins: [createVuetify(), i18n], stubs: { VDialog: InlineDialog } },
  });
}

function submitted(wrapper: ReturnType<typeof mountDialog>): SourceInput {
  const events = wrapper.emitted('submit') as unknown as [SourceInput][];
  return events[0][0];
}

describe('SourceDialog', () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    vi.spyOn(client, 'searchRepositories').mockResolvedValue([]);
    vi.spyOn(client, 'previewRelease').mockRejectedValue(new HttpError(404, 'no release'));
  });
  afterEach(() => vi.useRealTimers());

  it('suggests repositories while typing and previews the picked one', async () => {
    vi.useFakeTimers();
    const search = vi.spyOn(client, 'searchRepositories').mockResolvedValue([
      { owner: 'cli', repo: 'cli', description: 'GitHub on the command line', stars: 40000, private: false },
    ]);
    const preview = vi.spyOn(client, 'previewRelease').mockResolvedValue({
      tag: 'v2.0.0',
      name: null,
      prerelease: false,
      publishedAt: new Date().toISOString(),
      assets: [
        { name: 'gh_2_amd64.deb', size: 1, format: 'deb', verifiable: true },
        { name: 'gh_2_x86_64.rpm', size: 1, format: 'rpm', verifiable: true },
        { name: 'gh_2_arm.rpm', size: 1, format: 'rpm', verifiable: false },
        { name: 'checksums.txt', size: 1, format: null, verifiable: true },
      ],
    });
    const wrapper = mountDialog();
    await wrapper.get('[data-test="repository"] input').setValue('cli');
    await vi.advanceTimersByTimeAsync(400);
    await flushPromises();
    expect(search).toHaveBeenCalledWith('cli', undefined);
    await wrapper.get('[data-test="suggestion-cli-cli"]').trigger('click');
    expect((wrapper.get('[data-test="repository"] input').element as HTMLInputElement).value).toBe('cli/cli');
    expect(wrapper.find('[data-test="suggestions"]').exists()).toBe(false);

    await vi.advanceTimersByTimeAsync(400);
    await flushPromises();
    expect(preview).toHaveBeenCalledWith('cli', 'cli', undefined);
    expect(wrapper.get('[data-test="preview"]').text()).toContain('Latest release v2.0.0');
    expect(wrapper.get('[data-test="detected-rpm"]').text()).toContain('1 served · 1 without SHA-256, ignored');
    await wrapper.get('[data-test="use-detected"]').trigger('click');
    await wrapper.get('form').trigger('submit');
    expect(submitted(wrapper).formats).toEqual(['deb', 'rpm']);
  });

  it('says when a repository has no release yet', async () => {
    vi.useFakeTimers();
    const wrapper = mountDialog();
    await wrapper.get('[data-test="repository"] input').setValue('o/r');
    await vi.advanceTimersByTimeAsync(400);
    await flushPromises();
    expect(wrapper.get('[data-test="preview"]').text()).toContain('No published release yet.');
  });

  it('turns a GitHub URL and the chosen formats into a source input', async () => {
    const wrapper = mountDialog();
    await wrapper.get('[data-test="repository"] input').setValue('https://github.com/sharkdp/bat');
    await wrapper.get('[data-test="format-rpm"]').trigger('click');
    await wrapper.get('form').trigger('submit');

    expect(submitted(wrapper)).toMatchObject({
      owner: 'sharkdp',
      repo: 'bat',
      formats: ['deb', 'rpm'],
      keepReleases: 10,
      includePattern: null,
      enabled: true,
    });
  });

  it('refuses 0 or out-of-range releases kept, and sends an empty field as no limit', async () => {
    const wrapper = mountDialog();
    await wrapper.get('[data-test="repository"] input').setValue('sharkdp/bat');
    const keep = wrapper.get('[data-test="keep-releases"] input');
    for (const bad of ['0', '-5', '1001', '2.5']) {
      await keep.setValue(bad);
      expect(wrapper.get('[data-test="save-source"]').attributes('disabled'), bad).toBeDefined();
    }
    await keep.setValue('');
    await wrapper.get('form').trigger('submit');
    expect(submitted(wrapper).keepReleases).toBeNull();
  });

  it('refuses an invalid repository', async () => {
    const wrapper = mountDialog();
    await wrapper.get('[data-test="repository"] input').setValue('not a repo');
    expect(wrapper.text()).toContain('Expected owner/repo or https://github.com/owner/repo');
    expect(wrapper.get('[data-test="save-source"]').attributes('disabled')).toBeDefined();
  });

  it('starts from the edited source', async () => {
    const wrapper = mountDialog({
      id: 's1',
      forgeId: 'f',
      owner: 'neovim',
      repo: 'neovim',
      enabled: false,
      formats: ['apk'],
      architectures: ['arm64'],
      includePattern: 'linux',
      excludePattern: null,
      keepReleases: null,
      includePrereleases: true,
      pollIntervalSecs: 1800,
      lastPolledAt: null,
      lastError: null,
      createdAt: '',
      updatedAt: '',
    });
    expect((wrapper.get('[data-test="repository"] input').element as HTMLInputElement).value).toBe(
      'neovim/neovim'
    );
    await wrapper.get('form').trigger('submit');
    expect(submitted(wrapper)).toMatchObject({
      formats: ['apk'],
      architectures: ['arm64'],
      includePattern: 'linux',
      keepReleases: null,
      includePrereleases: true,
      pollIntervalSecs: 1800,
      enabled: false,
    });
  });

  it('picks the forge of a pasted URL and refuses a host no forge serves', async () => {
    vi.useFakeTimers();
    vi.spyOn(client, 'listForges').mockResolvedValue([
      { id: 'f1', name: 'GitHub', kind: 'github', webUrl: 'https://github.com' },
      { id: 'f2', name: 'codeberg', kind: 'forgejo', webUrl: 'https://codeberg.org' },
    ]);
    const preview = vi.spyOn(client, 'previewRelease').mockRejectedValue(new HttpError(404, 'no release'));
    const wrapper = mountDialog();
    await flushPromises();
    expect(wrapper.find('[data-test="forge"]').exists()).toBe(true);
    await wrapper.get('[data-test="repository"] input').setValue('https://codeberg.org/acme/tool');
    await vi.advanceTimersByTimeAsync(400);
    await flushPromises();
    expect(preview).toHaveBeenCalledWith('acme', 'tool', 'codeberg');
    await wrapper.get('form').trigger('submit');
    expect(submitted(wrapper)).toMatchObject({ forge: 'codeberg', owner: 'acme', repo: 'tool' });
    // The field names the chosen forge, and takes its address without the scheme.
    expect(wrapper.text()).toContain('Repository on codeberg.org');
    expect(wrapper.text()).toContain('owner/repo, or https://codeberg.org/owner/repo');
    await wrapper.get('[data-test="repository"] input').setValue('codeberg.org/acme/other');
    await wrapper.get('form').trigger('submit');
    const events = wrapper.emitted('submit') as unknown as [SourceInput][];
    expect(events.at(-1)?.[0]).toMatchObject({ forge: 'codeberg', owner: 'acme', repo: 'other' });

    await wrapper.get('[data-test="repository"] input').setValue('https://example.org/acme/tool');
    expect(wrapper.text()).toContain('No configured forge serves this address.');
  });
});
