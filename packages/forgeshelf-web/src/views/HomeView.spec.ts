import { flushPromises, mount } from '@vue/test-utils';
import { describe, expect, it, vi } from 'vitest';
import { createVuetify } from 'vuetify';

import i18n from '@/plugins/i18n';
import { client } from '@/services/client';
import HomeView from '@/views/HomeView.vue';

function mountHome() {
  return mount(HomeView, { global: { plugins: [createVuetify(), i18n] } });
}

describe('HomeView', () => {
  it('shows the API version when the backend answers', async () => {
    vi.spyOn(client, 'health').mockResolvedValue({
      status: 'ok',
      version: '1.2.3',
      database: 'up',
    });
    const wrapper = mountHome();
    await flushPromises();
    expect(wrapper.get('[data-test="api-status"]').text()).toContain('Online (v1.2.3)');
  });

  it('reports an unreachable backend', async () => {
    vi.spyOn(client, 'health').mockRejectedValue(new Error('network'));
    const wrapper = mountHome();
    await flushPromises();
    expect(wrapper.get('[data-test="api-status"]').text()).toContain('Unreachable');
  });
});
