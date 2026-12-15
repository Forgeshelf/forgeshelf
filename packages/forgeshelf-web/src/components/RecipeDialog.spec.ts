import { HttpError, type Recipe, type RecipePreviewResult } from '@forgeshelf/client';
import { flushPromises, mount } from '@vue/test-utils';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { defineComponent, h } from 'vue';
import { createVuetify } from 'vuetify';

import RecipeDialog from '@/components/RecipeDialog.vue';
import i18n from '@/plugins/i18n';
import { client } from '@/services/client';

const Inline = defineComponent({
  setup: (_, { slots }) => () => h('div', [slots.activator?.({ props: {} }), slots.default?.()]),
});

const full: Recipe = {
  packageName: 'tool',
  description: 'A tool',
  license: 'MIT',
  homepage: 'https://example.org',
  maintainer: 'Jane <jane@example.org>',
  binaryName: 'toolctl',
  binaryPath: 'tool-*/tool',
  assets: [
    { pattern: 'amd64', architecture: 'amd64' },
    { pattern: 'arm64', architecture: 'arm64' },
  ],
  depends: ['ca-certificates', 'libc6'],
  conflicts: ['tool-legacy'],
  rpmRequires: ['ca-certificates'],
  rpmConflicts: ['tool-legacy'],
  user: { name: 'tool', home: '/var/lib/tool' },
  service: {
    arguments: ['serve', '--config, with comma'],
    environmentFile: '/etc/default/tool',
    workingDirectory: '/var/lib/tool',
    restart: 'always',
    enable: true,
    restartOnUpgrade: false,
  },
  directories: [{ path: '/var/log/tool', mode: '0750' }],
  files: [{ source: 'tool-*/config.toml', destination: '/etc/tool/config.toml', mode: '0644', config: true }],
};

const previewed: RecipePreviewResult = {
  recipe: full,
  tag: 'v1.2.3',
  warnings: [{ code: 'otherSources', name: 'tool', sources: [], hidden: 1 }],
  preview: {
    architecture: 'amd64',
    files: [
      { path: '/usr/bin/toolctl', mode: '0755', config: false, origin: 'binary' },
      { path: '/etc/tool/config.toml', mode: '0644', config: true, origin: 'archive', source: 'tool-*/config.toml' },
      { path: '/usr/lib/systemd/system/tool.service', mode: '0644', config: false, origin: 'generated', content: '[Unit]\nDescription=A tool' },
    ],
    debControl: 'Package: tool\nVersion: 1.2.3-1',
    debScripts: [{ name: 'postinst', body: 'systemctl daemon-reload' }],
    rpm: {
      name: 'tool',
      version: '1.2.3',
      release: '1',
      architecture: 'x86_64',
      license: 'MIT',
      summary: 'A tool',
      packager: 'Forgeshelf',
      requires: ['ca-certificates'],
      conflicts: [],
    },
    rpmScripts: [{ name: '%post', body: 'systemd-sysusers' }],
  },
};

async function mountDialog(recipe: Recipe | null, error: string | null = null) {
  const wrapper = mount(RecipeDialog, {
    props: { modelValue: false, sourceId: 's1', recipe, error, saving: false },
    global: {
      plugins: [createVuetify(), i18n],
      stubs: { VDialog: Inline, VSelect: Inline },
    },
  });
  // Opened: the form takes the recipe.
  await wrapper.setProps({ modelValue: true });
  await flushPromises();
  return wrapper;
}

describe('RecipeDialog', () => {
  beforeEach(() => vi.restoreAllMocks());

  it('gives back every field of the recipe it edits', async () => {
    const wrapper = await mountDialog(full);
    await wrapper.get('[data-test="save-recipe"]').trigger('click');
    expect(wrapper.emitted('submit')?.[0]).toEqual([full]);
  });

  it('builds a recipe from the form, lists split on commas and lines', async () => {
    const wrapper = await mountDialog(null);
    const save = wrapper.get('[data-test="save-recipe"]');
    expect(save.attributes('disabled')).toBeDefined();

    await wrapper.get('[data-test="recipe-package-name"] input').setValue(' tool ');
    await wrapper.get('[data-test="recipe-asset-pattern-0"] input').setValue('linux_amd64');
    await wrapper.get('[data-test="add-asset"]').trigger('click');
    await wrapper.get('[data-test="recipe-asset-pattern-1"] input').setValue('linux_arm64');
    await wrapper.get('[data-test="recipe-asset-arch-1"] input').setValue('arm64');
    await wrapper.get('[data-test="recipe-depends"] textarea').setValue('ca-certificates, libc6\ncurl');
    await wrapper.get('[data-test="recipe-user"] input').setValue(true);
    await wrapper.get('[data-test="recipe-user-name"] input').setValue('tool');
    await wrapper.get('[data-test="recipe-service"] input').setValue(true);
    await wrapper.get('[data-test="recipe-arguments"] textarea').setValue('serve\n--listen=:80, :443');
    await wrapper.get('[data-test="recipe-enable"] input').setValue(true);
    await wrapper.get('[data-test="add-directory"]').trigger('click');
    await wrapper.get('[data-test="recipe-directory-path-0"] input').setValue('/var/lib/tool');
    await wrapper.get('[data-test="add-file"]').trigger('click');
    await wrapper.get('[data-test="recipe-file-source-0"] input').setValue('LICENSE');
    await wrapper.get('[data-test="recipe-file-destination-0"] input').setValue('/usr/share/licenses/tool/LICENSE');
    await save.trigger('click');

    expect(wrapper.emitted('submit')?.[0]).toEqual([
      {
        packageName: 'tool',
        assets: [
          { pattern: 'linux_amd64', architecture: 'amd64' },
          { pattern: 'linux_arm64', architecture: 'arm64' },
        ],
        depends: ['ca-certificates', 'libc6', 'curl'],
        user: { name: 'tool' },
        service: { arguments: ['serve', '--listen=:80, :443'], restart: 'on-failure', enable: true, restartOnUpgrade: true },
        directories: [{ path: '/var/lib/tool' }],
        files: [{ source: 'LICENSE', destination: '/usr/share/licenses/tool/LICENSE', config: false }],
      },
    ]);
  });

  it('previews what the recipe builds', async () => {
    const preview = vi.spyOn(client, 'previewRecipe').mockResolvedValue(previewed);
    const wrapper = await mountDialog(full);

    await wrapper.get('[data-test="preview-recipe"]').trigger('click');
    await flushPromises();

    expect(preview).toHaveBeenCalledWith('s1', full);
    const text = wrapper.get('[data-test="recipe-preview"]').text();
    expect(text).toContain('Versions from release v1.2.3, files for amd64.');
    expect(wrapper.get('[data-test="preview-warnings"]').text()).toContain('Another source also publishes a package named tool');
    const files = wrapper.get('[data-test="preview-files"]').text();
    expect(files).toContain('/usr/bin/toolctl');
    expect(files).toContain('0755');
    expect(files).toContain('Archive (tool-*/config.toml)');
    expect(wrapper.get('[data-test="preview-generated"]').text()).toContain('[Unit]');
    expect(wrapper.get('[data-test="preview-control"]').text()).toContain('Version: 1.2.3-1');
    const rpm = wrapper.get('[data-test="preview-rpm"]').text();
    expect(rpm).toContain('1.2.3-1');
    expect(rpm).toContain('x86_64');
    const scripts = wrapper.get('[data-test="preview-scripts"]');
    expect(scripts.text()).toContain('Debian · postinst');
    expect(scripts.text()).toContain('RPM · %post');
    for (const title of scripts.findAll('.v-expansion-panel-title')) await title.trigger('click');
    await flushPromises();
    expect(scripts.text()).toContain('systemctl daemon-reload');

    // Previewing again asks the server again.
    await wrapper.get('[data-test="preview-recipe"]').trigger('click');
    await flushPromises();
    expect(preview).toHaveBeenCalledTimes(2);
  });

  it('shows why a recipe is refused', async () => {
    vi.spyOn(client, 'previewRecipe').mockRejectedValue(new HttpError(400, 'a service needs a user'));
    const wrapper = await mountDialog(full);
    await wrapper.get('[data-test="recipe-tab-preview"]').trigger('click');
    await flushPromises();
    expect(wrapper.get('[data-test="recipe-error"]').text()).toContain('a service needs a user');
    expect(wrapper.find('[data-test="preview-files"]').exists()).toBe(false);
  });

  it('flags half-filled rows instead of dropping them, and ignores empty ones', async () => {
    const wrapper = await mountDialog({ packageName: 'tool', assets: [{ pattern: 'amd64', architecture: 'amd64' }] });
    const save = wrapper.get('[data-test="save-recipe"]');
    const preview = wrapper.get('[data-test="preview-recipe"]');
    expect(save.attributes('disabled')).toBeUndefined();

    // Empty rows are fine.
    await wrapper.get('[data-test="add-asset"]').trigger('click');
    await wrapper.get('[data-test="add-directory"]').trigger('click');
    await wrapper.get('[data-test="add-file"]').trigger('click');
    expect(save.attributes('disabled')).toBeUndefined();

    // An asset with a pattern but no architecture.
    await wrapper.get('[data-test="recipe-asset-pattern-1"] input').setValue('arm64');
    expect(wrapper.get('[data-test="recipe-asset-arch-1"]').text()).toContain('Required, or empty the row');
    expect(save.attributes('disabled')).toBeDefined();
    expect(preview.attributes('disabled')).toBeDefined();
    await wrapper.get('[data-test="recipe-asset-arch-1"] input').setValue('arm64');
    expect(save.attributes('disabled')).toBeUndefined();

    // A file with a source but no destination.
    await wrapper.get('[data-test="recipe-file-source-0"] input').setValue('LICENSE');
    expect(wrapper.get('[data-test="recipe-file-destination-0"]').text()).toContain('Required, or empty the row');
    expect(wrapper.get('[data-test="recipe-file-source-0"]').text()).not.toContain('Required');
    expect(save.attributes('disabled')).toBeDefined();
    await wrapper.get('[data-test="recipe-file-source-0"] input').setValue('');
    expect(save.attributes('disabled')).toBeUndefined();

    // A directory with a mode but no path.
    const mode = wrapper.findAll('input').find((i) => i.attributes('placeholder') === '0750')!;
    await mode.setValue('0700');
    expect(wrapper.get('[data-test="recipe-directory-path-0"]').text()).toContain('Required, or empty the row');
    expect(save.attributes('disabled')).toBeDefined();
    await wrapper.get('[data-test="recipe-directory-path-0"] input').setValue('/var/lib/tool');

    await save.trigger('click');
    expect(wrapper.emitted('submit')?.[0]).toEqual([
      {
        packageName: 'tool',
        assets: [
          { pattern: 'amd64', architecture: 'amd64' },
          { pattern: 'arm64', architecture: 'arm64' },
        ],
        directories: [{ path: '/var/lib/tool', mode: '0700' }],
      },
    ]);
  });

  it('drops a stale preview error when the form is edited again', async () => {
    vi.spyOn(client, 'previewRecipe').mockRejectedValue(new HttpError(400, 'a service needs a user'));
    const wrapper = await mountDialog(full);
    await wrapper.get('[data-test="recipe-tab-preview"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-test="recipe-error"]').exists()).toBe(true);

    // Back to the form.
    await wrapper.get('[data-test="recipe-tab-edit"]').trigger('click');
    expect(wrapper.find('[data-test="recipe-error"]').exists()).toBe(false);

    // Or a change of the form.
    await wrapper.get('[data-test="preview-recipe"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-test="recipe-error"]').exists()).toBe(true);
    await wrapper.get('[data-test="recipe-package-name"] input').setValue('tool2');
    expect(wrapper.find('[data-test="recipe-error"]').exists()).toBe(false);
  });

  it('flags a field of a new row only once the user edited the row', async () => {
    const wrapper = await mountDialog(null);
    // The new row holds a default architecture and no pattern: not flagged yet.
    expect(wrapper.get('[data-test="recipe-asset-pattern-0"]').text()).not.toContain('Required');
    await wrapper.get('[data-test="recipe-package-name"] input').setValue('tool');
    expect(wrapper.get('[data-test="save-recipe"]').attributes('disabled')).toBeDefined();
    expect(wrapper.get('[data-test="preview-recipe"]').attributes('disabled')).toBeDefined();

    await wrapper.get('[data-test="recipe-asset-pattern-0"] input').setValue('amd64');
    await wrapper.get('[data-test="recipe-asset-pattern-0"] input').setValue('');
    expect(wrapper.get('[data-test="recipe-asset-pattern-0"]').text()).toContain('Required, or empty the row');
  });

  it('shows only the answer of the latest preview', async () => {
    const answers: ((r: RecipePreviewResult) => void)[] = [];
    vi.spyOn(client, 'previewRecipe').mockImplementation(() => new Promise((resolve) => answers.push(resolve)));
    const wrapper = await mountDialog(full);
    await wrapper.get('[data-test="preview-recipe"]').trigger('click');
    await wrapper.get('[data-test="preview-recipe"]').trigger('click');
    expect(answers).toHaveLength(2);

    answers[1]({ ...previewed, tag: 'v2.0.0' });
    await flushPromises();
    answers[0]({ ...previewed, tag: 'v1.0.0' });
    await flushPromises();
    expect(wrapper.get('[data-test="recipe-preview"]').text()).toContain('Versions from release v2.0.0');
  });

  it('ignores a preview error arriving after the user went back to the form', async () => {
    let fail: (e: unknown) => void = () => {};
    vi.spyOn(client, 'previewRecipe').mockImplementation(() => new Promise((_, reject) => (fail = reject)));
    const wrapper = await mountDialog(full);
    await wrapper.get('[data-test="recipe-tab-preview"]').trigger('click');
    await wrapper.get('[data-test="recipe-tab-edit"]').trigger('click');
    fail(new HttpError(400, 'a service needs a user'));
    await flushPromises();
    expect(wrapper.find('[data-test="recipe-error"]').exists()).toBe(false);
  });

  it('shows the error of the last save', async () => {
    const wrapper = await mountDialog(full, 'packageName is reserved');
    expect(wrapper.get('[data-test="recipe-error"]').text()).toContain('packageName is reserved');
  });
});
