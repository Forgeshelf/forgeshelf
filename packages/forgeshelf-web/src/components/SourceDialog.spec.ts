import type { Recipe, Source, SourceInput } from '@forgeshelf/client';
import { HttpError } from '@forgeshelf/client';
import { flushPromises, mount, type VueWrapper } from '@vue/test-utils';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { defineComponent, h } from 'vue';
import { createVuetify } from 'vuetify';

import SourceDialog from '@/components/SourceDialog.vue';
import i18n from '@/plugins/i18n';
import { CATALOG } from '@/services/catalog';
import { client } from '@/services/client';

// The overlay needs browser APIs happy-dom lacks; the form is what we test.
const InlineDialog = defineComponent({
  setup: (_, { slots }) => () => h('div', slots.default?.()),
});

function mountDialog(source: Source | null = null, catalog = false, lockRepository = false) {
  return mount(SourceDialog, {
    props: { modelValue: true, source, error: null, saving: false, catalog, lockRepository },
    global: { plugins: [createVuetify(), i18n], stubs: { VDialog: InlineDialog } },
  });
}

function submitted(wrapper: ReturnType<typeof mountDialog>): SourceInput {
  return submission(wrapper)[0];
}

function submission(wrapper: ReturnType<typeof mountDialog>): [SourceInput, Recipe | null] {
  const events = wrapper.emitted('submit') as unknown as [SourceInput, Recipe | null][];
  return events[0];
}

/** Pick `id` in the catalog field, as selecting its option does. */
async function choose(wrapper: ReturnType<typeof mountDialog>, id: string | null) {
  (wrapper.getComponent('[data-test="catalog"]') as VueWrapper).vm.$emit('update:modelValue', id);
  await flushPromises();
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
    expect(submitted(wrapper)).not.toHaveProperty('updatedAt');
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
      private: false,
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
      updatedAt: '2026-12-30T10:00:00.123456Z',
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
      updatedAt: '2026-12-30T10:00:00.123456Z',
    });

    // Refreshed while the form is open (a poll seen by the detail page):
    // the save still names the version the form was filled from.
    await wrapper.setProps({
      source: { ...wrapper.props('source')!, lastPolledAt: '2026-12-30T11:00:00Z', updatedAt: '2026-12-30T11:00:00Z' },
    });
    await wrapper.get('form').trigger('submit');
    const events = wrapper.emitted('submit') as unknown as [SourceInput][];
    expect(events[1][0].updatedAt).toBe('2026-12-30T10:00:00.123456Z');
  });

  it('keeps the repository of a source the caller may not point elsewhere', async () => {
    const wrapper = mountDialog(
      {
        id: 's1',
        forgeId: 'f',
        owner: 'neovim',
        repo: 'neovim',
        enabled: true,
        private: false,
        formats: ['deb'],
        architectures: [],
        includePattern: null,
        excludePattern: null,
        keepReleases: 10,
        includePrereleases: false,
        pollIntervalSecs: 3600,
        lastPolledAt: null,
        lastError: null,
        createdAt: '',
        updatedAt: '',
      },
      false,
      true
    );
    const input = wrapper.get('[data-test="repository"] input').element as HTMLInputElement;
    expect(input.disabled).toBe(true);
    expect((wrapper.get('[data-test="source-private-switch"] input').element as HTMLInputElement).disabled).toBe(true);
    expect(wrapper.text()).toContain('Only instance maintainers point a source at another repository.');
    await wrapper.get('form').trigger('submit');
    expect(submitted(wrapper)).toMatchObject({ owner: 'neovim', repo: 'neovim' });
  });

  it('makes the source of a private repository private unless told otherwise', async () => {
    vi.useFakeTimers();
    vi.spyOn(client, 'searchRepositories').mockResolvedValue([
      { owner: 'acme', repo: 'secret', description: null, stars: 0, private: true },
    ]);
    const preview = vi.spyOn(client, 'previewRelease').mockResolvedValue({
      tag: 'v1',
      name: null,
      prerelease: false,
      publishedAt: new Date().toISOString(),
      assets: [],
      private: true,
    });
    const wrapper = mountDialog();
    await wrapper.get('[data-test="repository"] input').setValue('acme/sec');
    await vi.advanceTimersByTimeAsync(400);
    await flushPromises();
    await wrapper.get('[data-test="suggestion-acme-secret"]').trigger('click');
    await vi.advanceTimersByTimeAsync(400);
    await flushPromises();
    expect(preview).toHaveBeenCalled();
    await wrapper.get('form').trigger('submit');
    expect(submitted(wrapper)).toMatchObject({ owner: 'acme', repo: 'secret', private: true });

    // Turned off by hand, it stays off for this repository only.
    await wrapper.get('[data-test="source-private-switch"] input').setValue(false);
    await wrapper.get('form').trigger('submit');
    await wrapper.get('[data-test="repository"] input').setValue('acme/secret2');
    await vi.advanceTimersByTimeAsync(400);
    await flushPromises();
    await wrapper.get('form').trigger('submit');
    const events = wrapper.emitted('submit') as unknown as [SourceInput][];
    expect(events[1][0]).toMatchObject({ repo: 'secret', private: false });
    expect(events[2][0]).toMatchObject({ repo: 'secret2', private: true });
  });

  it('makes public only the source of a repository the forge reports public', async () => {
    vi.useFakeTimers();
    const preview = vi.spyOn(client, 'previewRelease').mockResolvedValue({
      tag: 'v1',
      name: null,
      prerelease: false,
      publishedAt: new Date().toISOString(),
      assets: [],
      private: false,
    });
    const wrapper = mountDialog();
    await wrapper.get('[data-test="repository"] input').setValue('acme/open');
    await wrapper.get('form').trigger('submit');
    expect(submitted(wrapper)).toMatchObject({ private: true });

    await vi.advanceTimersByTimeAsync(400);
    await flushPromises();
    await wrapper.get('form').trigger('submit');
    const events = wrapper.emitted('submit') as unknown as [SourceInput][];
    expect(events[1][0]).toMatchObject({ private: false });

    // No answer for another repository: private again.
    preview.mockRejectedValue(new HttpError(404, 'no release'));
    await wrapper.get('[data-test="repository"] input').setValue('acme/new');
    await vi.advanceTimersByTimeAsync(400);
    await flushPromises();
    await wrapper.get('form').trigger('submit');
    expect((wrapper.emitted('submit') as unknown as [SourceInput][])[2][0]).toMatchObject({ private: true });
  });

  it('shows what the server will decide when a public source moves', async () => {
    vi.useFakeTimers();
    const preview = vi.spyOn(client, 'previewRelease').mockResolvedValue({
      tag: 'v1',
      name: null,
      prerelease: false,
      publishedAt: new Date().toISOString(),
      assets: [],
      private: false,
    });
    const source: Source = {
      id: 's1',
      forgeId: 'f',
      owner: 'acme',
      repo: 'tool',
      enabled: true,
      private: false,
      formats: ['deb'],
      architectures: [],
      includePattern: null,
      excludePattern: null,
      keepReleases: 10,
      includePrereleases: false,
      pollIntervalSecs: 3600,
      lastPolledAt: null,
      lastError: null,
      createdAt: '',
      updatedAt: '',
    };
    const wrapper = mountDialog(source);
    await vi.advanceTimersByTimeAsync(400);
    await flushPromises();
    const checked = () => (wrapper.get('[data-test="source-private-switch"] input').element as HTMLInputElement).checked;
    expect(checked()).toBe(false);

    preview.mockResolvedValue({ tag: 'v1', name: null, prerelease: false, publishedAt: '', assets: [], private: true });
    // Another case is the same repository: no move, the source stays public.
    await wrapper.get('[data-test="repository"] input').setValue('ACME/Tool');
    await vi.advanceTimersByTimeAsync(400);
    await flushPromises();
    expect(checked()).toBe(false);

    await wrapper.get('[data-test="repository"] input').setValue('acme/secret');
    expect(checked()).toBe(true);
    await vi.advanceTimersByTimeAsync(400);
    await flushPromises();
    expect(checked()).toBe(true);

    preview.mockResolvedValue({ tag: 'v1', name: null, prerelease: false, publishedAt: '', assets: [], private: false });
    await wrapper.get('[data-test="repository"] input').setValue('acme/open');
    expect(checked()).toBe(true);
    await vi.advanceTimersByTimeAsync(400);
    await flushPromises();
    expect(checked()).toBe(false);
    await wrapper.get('form').trigger('submit');
    expect(submitted(wrapper)).not.toHaveProperty('private');
  });

  it('leaves privacy to the server when editing, unless switched by hand', async () => {
    const source: Source = {
      id: 's1',
      forgeId: 'f',
      owner: 'acme',
      repo: 'tool',
      enabled: true,
      private: false,
      formats: ['deb'],
      architectures: [],
      includePattern: null,
      excludePattern: null,
      keepReleases: 10,
      includePrereleases: false,
      pollIntervalSecs: 3600,
      lastPolledAt: null,
      lastError: null,
      createdAt: '',
      updatedAt: '',
    };
    const wrapper = mountDialog(source);
    await wrapper.get('[data-test="repository"] input').setValue('acme/other');
    await wrapper.get('form').trigger('submit');
    expect(submitted(wrapper)).not.toHaveProperty('private');

    await wrapper.get('[data-test="source-private-switch"] input').setValue(false);
    await wrapper.get('form').trigger('submit');
    const events = wrapper.emitted('submit') as unknown as [SourceInput][];
    expect(events[1][0]).toMatchObject({ private: false });
  });

  it('lets a new source be typed even when existing ones are locked', () => {
    const wrapper = mountDialog(null, false, true);
    const input = wrapper.get('[data-test="repository"] input').element as HTMLInputElement;
    expect(input.disabled).toBe(false);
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
  describe('catalog', () => {
    const entry = CATALOG[0];

    it('is offered only to create a source, when the caller may write recipes', async () => {
      expect(mountDialog(null, false).find('[data-test="catalog"]').exists()).toBe(false);
      expect(mountDialog(null, true).find('[data-test="catalog"]').exists()).toBe(true);
      const editing = mountDialog(
        {
          id: 's1',
          forgeId: 'f',
          owner: 'a',
          repo: 'b',
          enabled: true,
          private: false,
          formats: ['deb'],
          architectures: [],
          includePattern: null,
          excludePattern: null,
          keepReleases: 5,
          includePrereleases: false,
          pollIntervalSecs: 3600,
          lastPolledAt: null,
          lastError: null,
          createdAt: '',
          updatedAt: '',
        },
        true
      );
      expect(editing.find('[data-test="catalog"]').exists()).toBe(false);
    });

    it('fills the form from the entry picked and sends its recipe', async () => {
      const wrapper = mountDialog(null, true);
      await flushPromises();
      await choose(wrapper, entry.id);
      expect((wrapper.get('[data-test="repository"] input').element as HTMLInputElement).value).toBe(entry.id);
      expect((wrapper.get('[data-test="keep-releases"] input').element as HTMLInputElement).value).toBe(
        String(entry.source.keepReleases ?? '')
      );
      expect(wrapper.get('[data-test="catalog-review"]').text()).toContain(entry.recipe.packageName);
      expect((wrapper.get('[data-test="catalog-yaml"] textarea').element as HTMLTextAreaElement).value).toBe(entry.yaml);

      await wrapper.get('form').trigger('submit');
      const [input, recipe] = submission(wrapper);
      expect(input).toMatchObject({
        owner: entry.owner,
        repo: entry.repo,
        formats: entry.source.formats,
        architectures: entry.source.architectures,
        keepReleases: entry.source.keepReleases,
      });
      expect(input.forge).toBeUndefined();
      expect(recipe).toEqual(entry.recipe);
    });

    it('sends no recipe once the choice is cleared or the repository changed', async () => {
      const wrapper = mountDialog(null, true);
      await choose(wrapper, entry.id);
      await wrapper.get('[data-test="catalog-clear"]').trigger('click');
      expect(wrapper.find('[data-test="catalog-yaml"]').exists()).toBe(false);
      // The form keeps what the entry filled in.
      expect((wrapper.get('[data-test="repository"] input').element as HTMLInputElement).value).toBe(entry.id);
      await wrapper.get('form').trigger('submit');
      expect(submission(wrapper)[1]).toBeNull();

      const other = mountDialog(null, true);
      await choose(other, entry.id);
      await other.get('[data-test="repository"] input').setValue('someone/else');
      await flushPromises();
      expect(other.find('[data-test="catalog-yaml"]').exists()).toBe(false);
      await other.get('form').trigger('submit');
      expect(submission(other)).toEqual([expect.objectContaining({ owner: 'someone', repo: 'else' }), null]);
    });

    it('picks GitHub among several forges', async () => {
      vi.spyOn(client, 'listForges').mockResolvedValue([
        { id: 'f', name: 'GitHub', kind: 'github', webUrl: 'https://github.com' },
        { id: 'f2', name: 'gitlab', kind: 'gitlab', webUrl: 'https://gitlab.com' },
      ]);
      const wrapper = mountDialog(null, true);
      await flushPromises();
      (wrapper.getComponent('[data-test="forge"]') as VueWrapper).vm.$emit('update:modelValue', 'gitlab');
      await flushPromises();
      await choose(wrapper, entry.id);
      await wrapper.get('form').trigger('submit');
      expect(submitted(wrapper).forge).toBeUndefined();
      expect(submission(wrapper)[1]).toEqual(entry.recipe);

      // The recipe is for the GitHub repository: another forge drops it.
      (wrapper.getComponent('[data-test="forge"]') as VueWrapper).vm.$emit('update:modelValue', 'gitlab');
      await flushPromises();
      expect(wrapper.find('[data-test="catalog-yaml"]').exists()).toBe(false);
    });
  });
});
