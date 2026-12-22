import type { ActivityEvent, Source } from '@forgeshelf/client';
import { HttpError } from '@forgeshelf/client';
import { flushPromises, mount } from '@vue/test-utils';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { createMemoryHistory, createRouter } from 'vue-router';
import { createVuetify } from 'vuetify';

import i18n from '@/plugins/i18n';
import { routes } from '@/router';
import { client } from '@/services/client';
import DashboardView from '@/views/DashboardView.vue';

function source(over: Partial<Source>): Source {
  return {
    id: 's1',
    forgeId: 'f',
    owner: 'sharkdp',
    repo: 'bat',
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
    ...over,
  };
}

function event(tag: string, daysAgo: number, prerelease = false): ActivityEvent {
  const at = new Date(Date.now() - daysAgo * 86_400_000).toISOString();
  return {
    id: tag,
    kind: 'release_published',
    sourceId: 's1',
    createdAt: at,
    owner: 'sharkdp',
    repo: 'bat',
    tag,
    name: null,
    prerelease,
    publishedAt: at,
    packages: 8,
  };
}

async function mountDashboard() {
  const router = createRouter({ history: createMemoryHistory(), routes });
  await router.push('/');
  const wrapper = mount(DashboardView, { global: { plugins: [createVuetify(), i18n, router] } });
  await flushPromises();
  return wrapper;
}

describe('DashboardView', () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    vi.spyOn(client, 'health').mockResolvedValue({ status: 'ok', version: '1.2.3', database: 'up' });
    vi.spyOn(client, 'eventsSummary').mockResolvedValue({ days: 7, since: '', releasesPublished: 0 });
  });

  it('summarizes sources, failures and recent releases', async () => {
    vi.spyOn(client, 'listSources').mockResolvedValue([
      source({}),
      source({ id: 's2', repo: 'gone', lastError: 'repository not found or not accessible' }),
      source({ id: 's3', repo: 'off', enabled: false, lastError: 'old error' }),
    ]);
    vi.spyOn(client, 'listEvents').mockResolvedValue([
      event('v0.27.0', 1),
      event('v0.27.0-rc1', 3, true),
      event('v0.26.0', 30),
    ]);
    // 30 releases this week: more than the feed holds.
    vi.spyOn(client, 'eventsSummary').mockResolvedValue({ days: 7, since: '', releasesPublished: 30 });
    const wrapper = await mountDashboard();

    expect(wrapper.get('[data-test="kpi-sources"]').text()).toContain('3');
    expect(wrapper.get('[data-test="kpi-sources"]').text()).toContain('2 enabled');
    expect(wrapper.get('[data-test="kpi-failing"]').text()).toContain('1');
    expect(wrapper.get('[data-test="kpi-releases"]').text()).toContain('30');
    expect(wrapper.get('[data-test="failing"]').text()).toContain('sharkdp/gone');
    expect(wrapper.get('[data-test="failing"]').text()).not.toContain('sharkdp/off');
    const activity = wrapper.get('[data-test="activity"]').text();
    expect(activity).toContain('v0.27.0');
    expect(activity).toContain('prerelease');
    expect(activity).toContain('8 packages');
    expect(wrapper.get('[data-test="api-status"]').text()).toContain('Online (v1.2.3)');
  });

  it('counts enabled sources with French plural forms', async () => {
    i18n.global.locale.value = 'fr';
    try {
      vi.spyOn(client, 'listSources').mockResolvedValue([source({}), source({ id: 's2', enabled: false })]);
      vi.spyOn(client, 'listEvents').mockResolvedValue([]);
      const wrapper = await mountDashboard();
      expect(wrapper.get('[data-test="kpi-sources"]').text()).toContain('1 activée');
      expect(wrapper.get('[data-test="kpi-sources"]').text()).not.toContain('activées');
    } finally {
      i18n.global.locale.value = 'en';
    }
  });

  it('explains the empty states', async () => {
    vi.spyOn(client, 'listSources').mockResolvedValue([]);
    vi.spyOn(client, 'listEvents').mockResolvedValue([]);
    const wrapper = await mountDashboard();
    expect(wrapper.get('[data-test="no-activity"]').text()).toContain('first check of a source');
    expect(wrapper.get('[data-test="no-failing"]').text()).toContain('No source yet');
  });

  it('tells a degraded backend from an unreachable one', async () => {
    vi.spyOn(client, 'health').mockResolvedValue({ status: 'degraded', version: '1.2.3', database: 'down' });
    vi.spyOn(client, 'listSources').mockResolvedValue([]);
    vi.spyOn(client, 'listEvents').mockResolvedValue([]);
    const wrapper = await mountDashboard();
    expect(wrapper.get('[data-test="api-status"]').text()).toContain('Degraded: database unavailable (v1.2.3)');
  });

  it('reports an unreachable backend and a refused feed', async () => {
    vi.spyOn(client, 'health').mockRejectedValue(new Error('network'));
    vi.spyOn(client, 'listSources').mockResolvedValue([]);
    vi.spyOn(client, 'listEvents').mockRejectedValue(new HttpError(403, 'forbidden'));
    const wrapper = await mountDashboard();
    expect(wrapper.get('[data-test="api-status"]').text()).toContain('Unreachable');
    expect(wrapper.text()).toContain('You do not have the rights for this action.');
  });
});
