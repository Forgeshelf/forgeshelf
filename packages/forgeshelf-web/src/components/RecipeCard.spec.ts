import { HttpError, type RecipeView } from '@forgeshelf/client';
import { flushPromises, mount } from '@vue/test-utils';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { defineComponent, h } from 'vue';
import { createVuetify } from 'vuetify';

import RecipeCard from '@/components/RecipeCard.vue';
import i18n from '@/plugins/i18n';
import { client } from '@/services/client';
import { signInAs } from '@/test/session';

const Inline = defineComponent({
  setup: (_, { slots }) => () => h('div', [slots.activator?.({ props: {} }), slots.default?.()]),
});

const stored: RecipeView = {
  packageName: 'tool',
  binaryName: 'toolctl',
  assets: [
    { pattern: 'linux_amd64\\.tar\\.gz$', architecture: 'amd64' },
    { pattern: 'linux_arm64\\.tar\\.gz$', architecture: 'arm64' },
  ],
  user: { name: 'tool', home: '/var/lib/tool' },
  service: { enable: true },
  revision: 3,
  updatedAt: new Date(Date.now() - 3_600_000).toISOString(),
  editable: true,
  warnings: [
    { code: 'distributionPackage', name: 'tool' },
    { code: 'otherSources', name: 'tool', sources: ['acme/a'], hidden: 2 },
  ],
};

async function mountCard(repository?: string) {
  const wrapper = mount(RecipeCard, {
    props: { sourceId: 's1', repository },
    global: {
      plugins: [createVuetify(), i18n],
      stubs: { VDialog: Inline, VTooltip: Inline, VSelect: Inline },
    },
  });
  await flushPromises();
  return wrapper;
}

describe('RecipeCard', () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    vi.spyOn(client, 'listBuilds').mockResolvedValue([]);
    signInAs();
  });

  it('sums up the recipe, its warnings and its revision', async () => {
    vi.spyOn(client, 'getRecipe').mockResolvedValue(stored);
    const wrapper = await mountCard();

    const summary = wrapper.get('[data-test="recipe-summary"]').text();
    expect(summary).toContain('tool');
    expect(summary).toContain('/usr/bin/toolctl');
    expect(summary).toContain('tool (/var/lib/tool)');
    expect(summary).toContain('tool.service, enabled on install');
    expect(summary).toContain('3 ·');
    const assets = wrapper.get('[data-test="recipe-assets"]').text();
    expect(assets).toContain('amd64');
    expect(assets).toContain('linux_arm64\\.tar\\.gz$');
    const warnings = wrapper.get('[data-test="recipe-warnings"]').text();
    expect(warnings).toContain('Debian, Ubuntu or Fedora ship a package named tool');
    expect(warnings).toContain('acme/a and 2 other sources also publish a package named tool');
    expect(wrapper.find('[data-test="edit-recipe"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="remove-recipe"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="create-recipe"]').exists()).toBe(false);
    // The builds of the recipe are listed under it.
    expect(wrapper.find('[data-test="no-builds"]').exists()).toBe(true);
  });

  it('shows the formats a pattern is scoped to', async () => {
    vi.spyOn(client, 'getRecipe').mockResolvedValue({
      ...stored,
      assets: [
        { pattern: 'linux_amd64\\.tar\\.gz$', architecture: 'amd64' },
        { pattern: 'linux_amd64_musl\\.tar\\.gz$', architecture: 'amd64', formats: ['alpine', 'arch'] },
      ],
    });
    const wrapper = await mountCard();
    const rows = wrapper.findAll('[data-test="recipe-asset"]').map((r) => r.text());
    expect(rows).toHaveLength(2);
    expect(rows[0]).toMatch(/^amd64\s*linux_amd64\\\.tar/);
    expect(rows[1]).toContain('amd64 (alpine, arch)');
    expect(rows[1]).toContain('linux_amd64_musl\\.tar\\.gz$');
  });

  it('sums up the upstream verification', async () => {
    vi.spyOn(client, 'getRecipe').mockResolvedValue({
      ...stored,
      verify: { checksums: '^SHA256SUMS$', minisignKey: `RW${'Q'.repeat(54)}` },
    });
    const wrapper = await mountCard();
    const summary = wrapper.get('[data-test="recipe-summary"]').text();
    expect(summary).toContain('Upstream verification');
    expect(summary).toContain('checksums (^SHA256SUMS$) + minisign');
  });

  it('tells when minisign must name the tag', async () => {
    vi.spyOn(client, 'getRecipe').mockResolvedValue({
      ...stored,
      verify: { minisignKey: `RW${'Q'.repeat(54)}`, minisignTag: true },
    });
    const wrapper = await mountCard();
    expect(wrapper.get('[data-test="recipe-summary"]').text()).toContain('minisign (tag)');
  });

  it('sums up keyless and attestation checks', async () => {
    const identity = 'https://github.com/acme/tool/.github/workflows/release.yml@refs/tags/v1';
    vi.spyOn(client, 'getRecipe').mockResolvedValue({
      ...stored,
      verify: {
        checksums: '{asset}.sha256',
        attestation: { repository: 'acme/tool', workflow: '.github/workflows/release.yml' },
        sigstore: { bundle: '{asset}.sigstore.json', identity },
      },
    });
    const wrapper = await mountCard();
    expect(wrapper.get('[data-test="recipe-summary"]').text()).toContain(
      `checksums ({asset}.sha256) + attestation (acme/tool, release.yml) + sigstore (${identity})`
    );
  });

  it('names the source\'s repository for an attestation without one, when known', async () => {
    const workflow = '.github/workflows/release.yml';
    vi.spyOn(client, 'getRecipe').mockResolvedValue({ ...stored, verify: { attestation: { workflow, ref: 'refs/tags/{tag}' } } });
    const known = await mountCard('acme/tool');
    expect(known.get('[data-test="recipe-summary"]').text()).toContain('attestation (acme/tool, release.yml, refs/tags/{tag})');
    vi.spyOn(client, 'getRecipe').mockResolvedValue({ ...stored, verify: { attestation: { workflow } } });
    const unknown = await mountCard();
    expect(unknown.get('[data-test="recipe-summary"]').text()).toMatch(/Upstream verification\s*attestation \(release\.yml\)/);
  });

  it('shows no verification row without one', async () => {
    vi.spyOn(client, 'getRecipe').mockResolvedValue(stored);
    const wrapper = await mountCard();
    expect(wrapper.get('[data-test="recipe-summary"]').text()).not.toContain('Upstream verification');
  });

  it('exports the recipe as YAML for readers too', async () => {
    vi.spyOn(client, 'getRecipe').mockResolvedValue({ ...stored, editable: false, verify: { cosignKey: 'PEM' } });
    const wrapper = await mountCard();
    await wrapper.get('[data-test="export-recipe"]').trigger('click');
    const text = (wrapper.get('[data-test="recipe-yaml-text"] textarea').element as HTMLTextAreaElement).value;
    expect(text).toContain('packageName: "tool"');
    expect(text).toContain('cosignKey: "PEM"');
    // Only the recipe: no revision, no warnings.
    expect(text).not.toContain('revision');
    expect(text).not.toContain('warnings');

    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal('navigator', { clipboard: { writeText } });
    try {
      await wrapper.get('[data-test="recipe-yaml-copy"]').trigger('click');
      await flushPromises();
      expect(writeText).toHaveBeenCalledWith(text);
      expect(wrapper.get('[data-test="recipe-yaml-copy"]').text()).toContain('Copied');
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it('downloads the exported recipe', async () => {
    // Not editable: the editor and its own YAML dialog are not mounted.
    vi.spyOn(client, 'getRecipe').mockResolvedValue({ ...stored, editable: false });
    const wrapper = await mountCard();
    const createUrl = vi.fn(() => 'blob:recipe');
    const revoke = vi.fn();
    vi.stubGlobal('URL', { createObjectURL: createUrl, revokeObjectURL: revoke });
    const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) {
      expect(this.download).toBe('tool.recipe.yaml');
      expect(this.href).toBe('blob:recipe');
    });
    try {
      await wrapper.get('[data-test="export-recipe"]').trigger('click');
      await wrapper.get('[data-test="recipe-yaml-download"]').trigger('click');
      expect(click).toHaveBeenCalled();
      expect(createUrl).toHaveBeenCalled();
      expect(revoke).toHaveBeenCalledWith('blob:recipe');
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it('offers no edit control when the recipe is not editable', async () => {
    vi.spyOn(client, 'getRecipe').mockResolvedValue({ ...stored, editable: false, warnings: [] });
    const wrapper = await mountCard();

    expect(wrapper.find('[data-test="recipe-summary"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="recipe-warnings"]').exists()).toBe(false);
    expect(wrapper.find('[data-test="edit-recipe"]').exists()).toBe(false);
    expect(wrapper.find('[data-test="remove-recipe"]').exists()).toBe(false);
    expect(wrapper.find('[data-test="save-recipe"]').exists()).toBe(false);
  });

  it('offers to create a recipe to those who may write one', async () => {
    vi.spyOn(client, 'getRecipe').mockRejectedValue(new HttpError(404, 'this source has no recipe'));
    const access = vi.spyOn(client, 'getRecipeAccess').mockResolvedValue({ editable: true });
    const wrapper = await mountCard();

    expect(access).toHaveBeenCalledWith('s1');
    expect(wrapper.get('[data-test="no-recipe"]').text()).toContain('No recipe');
    expect(wrapper.find('[data-test="export-recipe"]').exists()).toBe(false);
    expect(wrapper.find('[data-test="create-recipe"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="builds"]').exists()).toBe(false);
  });

  it('shows nothing without a recipe to those who may not write one', async () => {
    vi.spyOn(client, 'getRecipe').mockRejectedValue(new HttpError(404, 'this source has no recipe'));
    vi.spyOn(client, 'getRecipeAccess').mockResolvedValue({ editable: false });
    const wrapper = await mountCard();
    expect(wrapper.find('[data-test="recipe-card"]').exists()).toBe(false);
  });

  it('saves a recipe through the editor and shows it', async () => {
    vi.spyOn(client, 'getRecipe').mockRejectedValue(new HttpError(404, 'this source has no recipe'));
    vi.spyOn(client, 'getRecipeAccess').mockResolvedValue({ editable: true });
    const put = vi.spyOn(client, 'putRecipe').mockResolvedValue({ ...stored, revision: 1, warnings: [] });
    const wrapper = await mountCard();

    await wrapper.get('[data-test="create-recipe"]').trigger('click');
    await wrapper.get('[data-test="recipe-package-name"] input').setValue('tool');
    await wrapper.get('[data-test="recipe-asset-pattern-0"] input').setValue('amd64');
    await wrapper.get('[data-test="save-recipe"]').trigger('click');
    await flushPromises();

    expect(put).toHaveBeenCalledWith('s1', { packageName: 'tool', assets: [{ pattern: 'amd64', architecture: 'amd64' }] });
    expect(wrapper.get('[data-test="recipe-summary"]').text()).toContain('/usr/bin/toolctl');
    expect(wrapper.emitted('notify')?.[0]?.[0]).toContain('Recipe saved (revision 1)');
  });

  it('shows the validation error of a save', async () => {
    vi.spyOn(client, 'getRecipe').mockResolvedValue(stored);
    vi.spyOn(client, 'putRecipe').mockRejectedValue(new HttpError(400, 'service needs a user'));
    const wrapper = await mountCard();

    await wrapper.get('[data-test="edit-recipe"]').trigger('click');
    await wrapper.get('[data-test="save-recipe"]').trigger('click');
    await flushPromises();
    expect(wrapper.get('[data-test="recipe-error"]').text()).toContain('service needs a user');
  });

  it('removes the recipe after confirmation', async () => {
    vi.spyOn(client, 'getRecipe').mockResolvedValue(stored);
    const remove = vi.spyOn(client, 'deleteRecipe').mockResolvedValue();
    const wrapper = await mountCard();

    await wrapper.get('[data-test="remove-recipe"]').trigger('click');
    expect(remove).not.toHaveBeenCalled();
    await wrapper.get('[data-test="confirm"]').trigger('click');
    await flushPromises();

    expect(remove).toHaveBeenCalledWith('s1');
    expect(wrapper.find('[data-test="recipe-summary"]').exists()).toBe(false);
    expect(wrapper.find('[data-test="create-recipe"]').exists()).toBe(true);
    expect(wrapper.emitted('notify')?.[0]).toEqual(['Recipe removed.']);
  });
});
