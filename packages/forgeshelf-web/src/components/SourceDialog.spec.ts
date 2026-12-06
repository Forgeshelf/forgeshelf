import type { Source, SourceInput } from '@forgeshelf/client';
import { mount } from '@vue/test-utils';
import { describe, expect, it } from 'vitest';
import { defineComponent, h } from 'vue';
import { createVuetify } from 'vuetify';

import SourceDialog from '@/components/SourceDialog.vue';
import i18n from '@/plugins/i18n';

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
    expect(wrapper.text()).toContain('Expected owner/repo or a GitHub URL');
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
});
