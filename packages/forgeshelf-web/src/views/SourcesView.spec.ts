import { HttpError, type Source } from '@forgeshelf/client';
import { flushPromises, mount } from '@vue/test-utils';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { defineComponent, h } from 'vue';
import { createVuetify } from 'vuetify';

import i18n from '@/plugins/i18n';
import { signInAs } from '@/test/session';
import { client } from '@/services/client';
import SourcesView from '@/views/SourcesView.vue';

// Overlays need browser APIs happy-dom lacks: render their content inline.
const Inline = defineComponent({
  setup: (_, { slots }) => () => h('div', [slots.activator?.({ props: {} }), slots.default?.()]),
});

function source(over: Partial<Source>): Source {
  return {
    id: 's1',
    forgeId: 'f',
    owner: 'sharkdp',
    repo: 'bat',
    enabled: true,
    formats: ['deb'],
    architectures: [],
    includePattern: null,
    excludePattern: null,
    keepReleases: 5,
    includePrereleases: false,
    pollIntervalSecs: 3600,
    lastPolledAt: new Date(Date.now() - 120_000).toISOString(),
    lastError: null,
    createdAt: '',
    updatedAt: '',
    ...over,
  };
}

async function mountView() {
  const wrapper = mount(SourcesView, {
    global: {
      plugins: [createVuetify(), i18n],
      stubs: { VDialog: Inline, VSnackbar: Inline, VTooltip: Inline },
    },
  });
  await flushPromises();
  return wrapper;
}

describe('SourcesView', () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    signInAs();
  });

  it('lists sources with their formats and status', async () => {
    vi.spyOn(client, 'listSources').mockResolvedValue([
      source({}),
      source({ id: 's2', repo: 'broken', lastError: 'repository not found or not accessible' }),
      source({ id: 's3', repo: 'fresh', lastPolledAt: null, formats: ['rpm', 'apk'] }),
    ]);
    const wrapper = await mountView();
    const text = wrapper.get('[data-test="sources-table"]').text();
    expect(text).toContain('sharkdp/bat');
    expect(text).toContain('2 minutes ago');
    expect(text).toContain('Up to date');
    expect(text).toContain('Error');
    expect(text).toContain('Pending');
    expect(text).toContain('apk');
  });

  it('shows the icon of the forge of each source', async () => {
    vi.spyOn(client, 'listSources').mockResolvedValue([
      source({}),
      source({ id: 's2', forgeId: 'f2', owner: 'acme', repo: 'tool' }),
    ]);
    vi.spyOn(client, 'listForges').mockResolvedValue([
      { id: 'f', name: 'GitHub', kind: 'github', webUrl: 'https://github.com' },
      { id: 'f2', name: 'gitlab', kind: 'gitlab', webUrl: 'https://gitlab.com' },
    ]);
    const wrapper = await mountView();
    const icons = wrapper.findAll('[data-test="source-forge-icon"]').map((i) => i.classes());
    expect(icons[0]).toContain('mdi-github');
    expect(icons[1]).toContain('mdi-gitlab');
  });

  it('shows the server message when polling is unavailable', async () => {
    vi.spyOn(client, 'listSources').mockResolvedValue([source({})]);
    vi.spyOn(client, 'pollSource').mockRejectedValue(
      new HttpError(503, 'background polling is disabled')
    );
    const wrapper = await mountView();
    await wrapper.get('[data-test="poll-source"]').trigger('click');
    await flushPromises();
    expect(wrapper.get('[data-test="snackbar"]').text()).toContain('Background polling is disabled on this server.');
  });

  it('deletes a source after confirmation', async () => {
    const list = vi
      .spyOn(client, 'listSources')
      .mockResolvedValueOnce([source({})])
      .mockResolvedValueOnce([]);
    const del = vi.spyOn(client, 'deleteSource').mockResolvedValue();
    const wrapper = await mountView();
    await wrapper.get('[data-test="delete-source"]').trigger('click');
    expect(del).not.toHaveBeenCalled();
    await wrapper.get('[data-test="confirm"]').trigger('click');
    await flushPromises();
    expect(del).toHaveBeenCalledWith('s1');
    expect(list).toHaveBeenCalledTimes(2);
    expect(wrapper.text()).toContain('No source yet');
  });

  it('says so when the user lacks the rights', async () => {
    vi.spyOn(client, 'listSources').mockRejectedValue(new HttpError(403, 'forbidden'));
    const wrapper = await mountView();
    expect(wrapper.text()).toContain('You do not have the rights for this action.');
  });

  it('shows only the actions the user may take', async () => {
    signInAs({ instance: 'read', sources: { s2: 'maintain' } });
    vi.spyOn(client, 'listSources').mockResolvedValue([
      source({ id: 's1', repo: 'one' }),
      source({ id: 's2', repo: 'two' }),
    ]);
    const wrapper = await mountView();
    expect(wrapper.find('[data-test="add-source"]').exists()).toBe(false);
    const rows = wrapper.findAll('tbody tr');
    expect(rows[0].find('[data-test="edit-source"]').exists()).toBe(false);
    expect(rows[1].find('[data-test="edit-source"]').exists()).toBe(true);
  });
});
