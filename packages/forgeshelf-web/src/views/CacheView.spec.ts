import type { CacheStats } from '@forgeshelf/client';
import { flushPromises, mount } from '@vue/test-utils';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { createMemoryHistory, createRouter } from 'vue-router';
import { createVuetify } from 'vuetify';

import i18n from '@/plugins/i18n';
import { routes } from '@/router';
import { client } from '@/services/client';
import CacheView from '@/views/CacheView.vue';

function stats(overrides: Partial<CacheStats> = {}): CacheStats {
  return {
    files: 0,
    bytes: 0,
    maxBytes: null,
    maxIdleDays: null,
    downloadsInFlight: 0,
    sinceStart: { hits: 0, downloads: 0, joined: 0, hitRate: null },
    packages: [],
    ...overrides,
  };
}

async function mountView(value: CacheStats) {
  vi.spyOn(client, 'getCacheStats').mockResolvedValue(value);
  const router = createRouter({ history: createMemoryHistory(), routes });
  await router.push('/cache');
  const wrapper = mount(CacheView, { global: { plugins: [createVuetify(), i18n, router] } });
  await flushPromises();
  return wrapper;
}

describe('CacheView', () => {
  beforeEach(() => vi.restoreAllMocks());

  it('shows an empty cache without limits', async () => {
    const wrapper = await mountView(stats());
    expect(wrapper.get('[data-test="usage"]').text()).toContain('no file · no size limit');
    expect(wrapper.get('[data-test="usage"]').text()).toContain('Unused files are kept.');
    expect(wrapper.get('[data-test="hit-rate"]').text()).toContain('—');
    expect(wrapper.find('[data-test="no-packages"]').exists()).toBe(true);
  });

  it('shows usage against the limits, the hit rate and the packages', async () => {
    const wrapper = await mountView(
      stats({
        files: 2,
        bytes: 3 * 1024 * 1024,
        maxBytes: 10 * 1024 * 1024,
        maxIdleDays: 90,
        sinceStart: { hits: 3, downloads: 1, joined: 0, hitRate: 0.75 },
        packages: [
          {
            sha256: 'a'.repeat(64),
            name: 'gh_2_amd64.deb',
            source: { id: 's1', owner: 'cli', repo: 'cli' },
            size: 2 * 1024 * 1024,
            hits: 3,
            cachedAt: new Date(Date.now() - 3_600_000).toISOString(),
            lastAccessAt: new Date(Date.now() - 60_000).toISOString(),
          },
          {
            sha256: 'b'.repeat(64),
            name: null,
            source: null,
            size: 1024 * 1024,
            hits: 0,
            cachedAt: new Date().toISOString(),
            lastAccessAt: new Date().toISOString(),
          },
        ],
      })
    );
    const usage = wrapper.get('[data-test="usage"]').text();
    expect(usage).toContain('3 MiB');
    expect(usage).toContain('2 files · limit 10 MiB');
    expect(usage).toContain('unused for 90 days');
    expect(wrapper.get('[data-test="hit-rate"]').text()).toContain('75%');
    expect(wrapper.get('[data-test="hit-rate"]').text()).toContain('4 requests');
    const gh = wrapper.get(`[data-test="package-${'a'.repeat(12)}"]`).text();
    expect(gh).toContain('gh_2_amd64.deb');
    expect(gh).toContain('cli/cli');
    expect(wrapper.get(`[data-test="package-${'b'.repeat(12)}"]`).text()).toContain('No longer listed');
  });
});
