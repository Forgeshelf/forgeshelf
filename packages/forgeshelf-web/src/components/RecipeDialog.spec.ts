import { HttpError, type Recipe, type RecipePreviewResult } from '@forgeshelf/client';
import { flushPromises, mount } from '@vue/test-utils';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { defineComponent, h } from 'vue';
import { createVuetify } from 'vuetify';

import RecipeDialog from '@/components/RecipeDialog.vue';
import i18n from '@/plugins/i18n';
import { client } from '@/services/client';
import { recipeToYaml } from '@/services/recipeYaml';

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
    { pattern: 'amd64_musl', architecture: 'amd64', formats: ['alpine'] },
  ],
  depends: ['ca-certificates', 'libc6'],
  conflicts: ['tool-legacy'],
  rpmRequires: ['ca-certificates'],
  rpmConflicts: ['tool-legacy'],
  archDepends: ['glibc'],
  archConflicts: ['tool-git'],
  alpineDepends: ['musl >= 1.2'],
  alpineConflicts: ['tool-edge'],
  verify: {
    checksums: '^SHA256SUMS$',
    minisignKey: `RW${'Q'.repeat(54)}`,
    minisignTag: true,
    cosignKey: '-----BEGIN PUBLIC KEY-----\nMFkw\n-----END PUBLIC KEY-----',
  },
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

/** `selects`: real Vuetify selects instead of stubs, for the asset formats. */
async function mountDialog(
  recipe: Recipe | null,
  error: string | null = null,
  selects = false,
  source: { repository?: string; forgeKind?: 'github' | 'forgejo' | 'gitlab' } = {}
) {
  const wrapper = mount(RecipeDialog, {
    props: { modelValue: false, sourceId: 's1', recipe, error, saving: false, ...source },
    global: {
      plugins: [createVuetify(), i18n],
      stubs: selects ? { VDialog: Inline } : { VDialog: Inline, VSelect: Inline },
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
    await wrapper.get('[data-test="recipe-archDepends"] textarea').setValue('glibc, openssl >= 3');
    await wrapper.get('[data-test="recipe-alpineConflicts"] textarea').setValue('tool-edge');
    await wrapper.get('[data-test="recipe-checksums"] input').setValue(' ^checksums\\.txt$ ');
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
        archDepends: ['glibc', 'openssl >= 3'],
        alpineConflicts: ['tool-edge'],
        verify: { checksums: '^checksums\\.txt$' },
        user: { name: 'tool' },
        service: { arguments: ['serve', '--listen=:80, :443'], restart: 'on-failure', enable: true, restartOnUpgrade: true },
        directories: [{ path: '/var/lib/tool' }],
        files: [{ source: 'LICENSE', destination: '/usr/share/licenses/tool/LICENSE', config: false }],
      },
    ]);
  });

  it('explains the checksum file template with a literal placeholder', () => {
    for (const locale of ['en', 'fr'] as const) {
      const hint = i18n.global.t('recipe.checksumsHint', {}, { locale });
      expect(hint).toContain('{asset}.sha256sum');
      expect(hint).toContain('{stem}.sha256sum');
      expect(hint).toContain('^SHA256SUMS$');
    }
  });

  it('gives back the keyless and attestation checks, an attestation of only a workflow included', async () => {
    const keyless: Recipe = {
      packageName: 'tool',
      assets: [{ pattern: 'amd64', architecture: 'amd64' }],
      verify: {
        checksums: '{asset}.sha256',
        sigstore: { bundle: '{asset}.sigstore.json', identity: 'jane@example.org', issuer: 'https://accounts.google.com' },
        attestation: { repository: 'acme/tool', workflow: '.github/workflows/release.yml', ref: 'refs/tags/{tag}' },
      },
    };
    const wrapper = await mountDialog(keyless);
    expect(wrapper.get<HTMLInputElement>('[data-test="recipe-sigstore-identity"] input').element.value).toBe('jane@example.org');
    expect(wrapper.get<HTMLInputElement>('[data-test="recipe-attestation-workflow"] input').element.value).toBe('.github/workflows/release.yml');
    await wrapper.get('[data-test="save-recipe"]').trigger('click');
    expect(wrapper.emitted('submit')?.[0]).toEqual([keyless]);

    // Only the workflow: by the source's own repository, on any ref.
    const workflowOnly: Recipe = {
      packageName: 'tool',
      assets: keyless.assets,
      verify: { attestation: { workflow: '.github/workflows/release.yml' } },
    };
    const other = await mountDialog(workflowOnly);
    expect(other.get<HTMLInputElement>('[data-test="recipe-attestation"] input').element.checked).toBe(true);
    await other.get('[data-test="save-recipe"]').trigger('click');
    const [sent] = other.emitted('submit')![0] as [Recipe];
    expect(JSON.parse(JSON.stringify(sent))).toEqual(workflowOnly);
  });

  it('adds an attestation, the source\'s repository as placeholder, and a keyless signature', async () => {
    const wrapper = await mountDialog({ packageName: 'tool', assets: [{ pattern: 'amd64', architecture: 'amd64' }] }, null, false, {
      repository: 'acme/tool',
      forgeKind: 'github',
    });
    expect(wrapper.find('[data-test="recipe-attestation-repository"]').exists()).toBe(false);
    await wrapper.get('[data-test="recipe-attestation"] input').setValue(true);
    expect(wrapper.get('[data-test="recipe-attestation-repository"] input').attributes('placeholder')).toBe('acme/tool');
    expect(wrapper.get('[data-test="recipe-sigstore-identity"] input').attributes('placeholder')).toBe(
      'https://github.com/acme/tool/.github/workflows/release.yml@refs/tags/v1.0.0'
    );
    await wrapper.get('[data-test="recipe-attestation-ref"] input').setValue(' refs/heads/main ');
    // The workflow is required.
    expect(wrapper.get('[data-test="recipe-attestation-workflow"]').text()).toContain('Required: without it, any workflow');
    expect(wrapper.get('[data-test="save-recipe"]').attributes('disabled')).toBeDefined();
    await wrapper.get('[data-test="recipe-attestation-workflow"] input').setValue(' .github/workflows/release.yml ');
    await wrapper.get('[data-test="recipe-sigstore-bundle"] input').setValue('{stem}.bundle');
    await wrapper
      .get('[data-test="recipe-sigstore-identity"] input')
      .setValue('https://github.com/acme/tool/.github/workflows/release.yml@refs/tags/{tag}');
    await wrapper.get('[data-test="save-recipe"]').trigger('click');
    const [sent] = wrapper.emitted('submit')![0] as [Recipe];
    expect(JSON.parse(JSON.stringify(sent.verify))).toEqual({
      sigstore: { bundle: '{stem}.bundle', identity: 'https://github.com/acme/tool/.github/workflows/release.yml@refs/tags/{tag}' },
      attestation: { workflow: '.github/workflows/release.yml', ref: 'refs/heads/main' },
    });
  });

  it('refuses a keyless signature without an identity, and malformed checks', async () => {
    const wrapper = await mountDialog({ packageName: 'tool', assets: [{ pattern: 'amd64', architecture: 'amd64' }] });
    const save = wrapper.get('[data-test="save-recipe"]');
    const field = (name: string) => wrapper.get(`[data-test="recipe-${name}"]`);

    await field('sigstore-bundle').get('input').setValue('{asset}.sigstore.json');
    expect(field('sigstore-identity').text()).toContain('without an identity, a keyless signature proves nothing');
    expect(save.attributes('disabled')).toBeDefined();
    await field('sigstore-identity').get('input').setValue('not an identity');
    expect(field('sigstore-identity').text()).toContain('A URI (https://…) or an email address');
    // `{tag}` once at most, and no other placeholder.
    for (const identity of ['https://x.test/{tag}/{tag}', 'https://x.test/{version}', 'https://x.test/{tag', '{tag}']) {
      await field('sigstore-identity').get('input').setValue(identity);
      expect(field('sigstore-identity').text(), identity).toContain('at most one {tag}');
    }
    // An email needs its issuer, an https:// one.
    await field('sigstore-identity').get('input').setValue('jane@example.org');
    expect(field('sigstore-issuer').text()).toContain('Required with an email identity');
    await field('sigstore-issuer').get('input').setValue('http://accounts.google.com');
    expect(field('sigstore-issuer').text()).toContain('An https:// URL');
    await field('sigstore-issuer').get('input').setValue('https://accounts.google.com');
    expect(save.attributes('disabled')).toBeUndefined();
    for (const bundle of ['sigstore.json', '{asset}/{stem}.json', 'dir/{asset}.json', '{asset}.sig', '{asset}.tar.gz', '{asset}']) {
      await field('sigstore-bundle').get('input').setValue(bundle);
      expect(save.attributes('disabled'), bundle).toBeDefined();
    }
    // Emptied: no keyless check, nothing to fix.
    for (const name of ['sigstore-bundle', 'sigstore-identity', 'sigstore-issuer']) await field(name).get('input').setValue('');
    expect(save.attributes('disabled')).toBeUndefined();

    await field('attestation').get('input').setValue(true);
    expect(field('attestation-workflow').text()).toContain('Required: without it, any workflow');
    expect(save.attributes('disabled')).toBeDefined();
    const cases = [
      ['attestation-workflow', 'release.yml', 'A file under .github/workflows/', '.github/workflows/release.yaml'],
      ['attestation-repository', 'acme', 'owner/repo', 'acme/tool'],
      ['attestation-ref', 'main', 'A full ref starting with refs/, like refs/tags/{tag}', 'refs/tags/{tag}'],
    ];
    for (const [name, bad, message, good] of cases) {
      await field(name).get('input').setValue(bad);
      expect(field(name).text()).toContain(message);
      expect(save.attributes('disabled'), name).toBeDefined();
      await field(name).get('input').setValue(good);
      expect(save.attributes('disabled'), name).toBeUndefined();
    }
  });

  it('offers attestations only on GitHub, but lets an existing one be turned off', async () => {
    const plain = { packageName: 'tool', assets: [{ pattern: 'amd64', architecture: 'amd64' }] };
    const forgejo = await mountDialog(plain, null, false, { forgeKind: 'forgejo' });
    expect(forgejo.get('[data-test="recipe-attestation"] input').attributes('disabled')).toBeDefined();
    expect(forgejo.get('[data-test="recipe-attestation"]').text()).toContain('Only for sources on GitHub.');
    const attested = await mountDialog({ ...plain, verify: { attestation: { workflow: '.github/workflows/release.yml' } } }, null, false, {
      forgeKind: 'forgejo',
    });
    expect(attested.get('[data-test="recipe-attestation"] input').attributes('disabled')).toBeUndefined();
  });

  it('explains what keyless checks prove, in both languages', () => {
    for (const locale of ['en', 'fr'] as const) {
      const tr = (key: string) => i18n.global.t(key, {}, { locale });
      expect(tr('recipe.sigstoreBundleHint')).toContain('{asset}.sigstore.json');
      expect(tr('recipe.sigstoreIdentityHint')).toContain('release.yml@refs/tags/{tag}');
      expect(tr('recipe.attestationRefHint')).toContain('refs/tags/{tag}');
      expect(tr('recipe.attestationWorkflowHint')).toContain('.github/workflows/release.yml');
      expect(tr('recipe.verifyError.ref')).toContain('refs/tags/{tag}');
    }
    expect(i18n.global.t('recipe.sigstoreHint', {}, { locale: 'en' })).toContain('only the identity proves who signed');
    expect(i18n.global.t('recipe.attestationHint', {}, { locale: 'en' })).toContain('not that its code is safe');
  });

  it('scopes an asset pattern to formats, empty meaning every format', async () => {
    const wrapper = await mountDialog({ packageName: 'tool', assets: [{ pattern: 'gnu', architecture: 'amd64' }] }, null, true);
    const save = wrapper.get('[data-test="save-recipe"]');
    expect(wrapper.get('[data-test="recipe-asset-formats-hint"]').text()).toContain('musl build for Alpine');
    expect(wrapper.get('[data-test="recipe-asset-formats-0"] input').attributes('placeholder')).toBe('All formats');

    // A second unscoped pattern for amd64 is refused.
    await wrapper.get('[data-test="add-asset"]').trigger('click');
    await wrapper.get('[data-test="recipe-asset-pattern-1"] input').setValue('musl');
    await wrapper.get('[data-test="recipe-asset-arch-1"] input').setValue('amd64');
    expect(wrapper.get('[data-test="recipe-asset-formats-1"]').text()).toContain('already has a pattern for these formats');
    expect(save.attributes('disabled')).toBeDefined();

    // Scoped to Alpine, it replaces the unscoped one for that format only.
    await wrapper.findAllComponents({ name: 'VSelect' })[1].setValue(['alpine']);
    expect(wrapper.get('[data-test="recipe-asset-formats-1"]').text()).toContain('Alpine');
    expect(wrapper.get('[data-test="recipe-asset-formats-1"]').text()).not.toContain('already has a pattern');
    expect(save.attributes('disabled')).toBeUndefined();

    // A second pattern for amd64 and Alpine is refused, for another format it is fine.
    await wrapper.get('[data-test="add-asset"]').trigger('click');
    await wrapper.get('[data-test="recipe-asset-pattern-2"] input').setValue('static');
    await wrapper.get('[data-test="recipe-asset-arch-2"] input').setValue('amd64');
    const third = wrapper.findAllComponents({ name: 'VSelect' })[2];
    await third.setValue(['rpm', 'alpine']);
    expect(wrapper.get('[data-test="recipe-asset-formats-2"]').text()).toContain('already has a pattern');
    expect(save.attributes('disabled')).toBeDefined();
    await third.setValue(['rpm']);
    expect(save.attributes('disabled')).toBeUndefined();

    await save.trigger('click');
    expect(wrapper.emitted('submit')?.[0]).toEqual([
      {
        packageName: 'tool',
        assets: [
          { pattern: 'gnu', architecture: 'amd64' },
          { pattern: 'musl', architecture: 'amd64', formats: ['alpine'] },
          { pattern: 'static', architecture: 'amd64', formats: ['rpm'] },
        ],
      },
    ]);
  });

  it('shows the formats of a scoped pattern it edits, and drops emptied ones', async () => {
    const wrapper = await mountDialog(
      { packageName: 'tool', assets: [{ pattern: 'musl', architecture: 'amd64', formats: ['alpine'] }] },
      null,
      true
    );
    expect(wrapper.get('[data-test="recipe-asset-formats-0"]').text()).toContain('Alpine');
    await wrapper.findAllComponents({ name: 'VSelect' })[0].setValue([]);
    await wrapper.get('[data-test="save-recipe"]').trigger('click');
    expect(wrapper.emitted('submit')?.[0]).toEqual([{ packageName: 'tool', assets: [{ pattern: 'musl', architecture: 'amd64' }] }]);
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

  it('points to a musl pattern scoped to Alpine', async () => {
    const wrapper = await mountDialog(null);
    expect(wrapper.get('[data-test="recipe-alpine-musl"]').text()).toContain('scoped to Alpine');
  });

  it('exports the form as YAML', async () => {
    const wrapper = await mountDialog(full);
    await wrapper.get('[data-test="recipe-package-name"] input').setValue('tool2');
    await wrapper.get('[data-test="recipe-export-yaml"]').trigger('click');
    const text = wrapper.get('[data-test="recipe-yaml-text"] textarea').element as HTMLTextAreaElement;
    // What the form holds now, not the recipe it was opened with.
    expect(text.value).toBe(recipeToYaml({ ...full, packageName: 'tool2' }));
    expect(text.readOnly).toBe(true);
    expect(wrapper.find('[data-test="recipe-yaml-apply"]').exists()).toBe(false);
  });

  it('fills the form from an imported YAML recipe', async () => {
    const wrapper = await mountDialog(null);
    await wrapper.get('[data-test="recipe-import-yaml"]').trigger('click');
    await wrapper.get('[data-test="recipe-yaml-text"] textarea').setValue(recipeToYaml(full));
    await wrapper.get('[data-test="recipe-yaml-apply"]').trigger('click');

    expect((wrapper.get('[data-test="recipe-package-name"] input').element as HTMLInputElement).value).toBe('tool');
    await wrapper.get('[data-test="save-recipe"]').trigger('click');
    expect(wrapper.emitted('submit')?.[0]).toEqual([full]);
  });

  it('imports a YAML file', async () => {
    const wrapper = await mountDialog(null);
    await wrapper.get('[data-test="recipe-import-yaml"]').trigger('click');
    const input = wrapper.get('[data-test="recipe-yaml-file"] input');
    const file = new File([recipeToYaml(full)], 'tool.recipe.yaml', { type: 'application/yaml' });
    Object.defineProperty(input.element, 'files', { value: [file] });
    await input.trigger('change');
    await flushPromises();
    expect((wrapper.get('[data-test="recipe-yaml-text"] textarea').element as HTMLTextAreaElement).value).toContain(
      'packageName: "tool"'
    );
  });

  it.each([
    ['packageName: [', 'Invalid YAML'],
    ['packageName: "x"\nassets: []\nrevision: 3', 'Unknown key: revision.'],
    ['packageName: "x"\nassets: []\ndirectories:\n  - path: "/x"\n    mode: 0750', 'directories[0].mode must be a string (quote values such as 0750).'],
    ['- x', 'The document must be a mapping of recipe keys.'],
    [
      'packageName: "x"\nassets:\n  - pattern: "a"\n    architecture: "amd64"\n    formats: ["musl"]',
      'assets[0].formats[0] must be one of deb, rpm, arch, alpine.',
    ],
  ])('refuses %j and leaves the form as it was', async (yaml, message) => {
    const wrapper = await mountDialog(full);
    await wrapper.get('[data-test="recipe-import-yaml"]').trigger('click');
    await wrapper.get('[data-test="recipe-yaml-text"] textarea').setValue(yaml);
    await wrapper.get('[data-test="recipe-yaml-apply"]').trigger('click');

    expect(wrapper.get('[data-test="recipe-yaml-error"]').text()).toContain(message);
    await wrapper.get('[data-test="save-recipe"]').trigger('click');
    expect(wrapper.emitted('submit')?.[0]).toEqual([full]);
  });

  it('shows the error of the last save', async () => {
    const wrapper = await mountDialog(full, 'packageName is reserved');
    expect(wrapper.get('[data-test="recipe-error"]').text()).toContain('packageName is reserved');
  });
});
