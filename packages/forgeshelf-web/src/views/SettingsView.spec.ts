import { mount } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import { beforeEach, describe, expect, it } from 'vitest';
import { createVuetify } from 'vuetify';

import i18n from '@/plugins/i18n';
import { useConfig } from '@/store';
import SettingsView from '@/views/SettingsView.vue';

function mountSettings() {
  return mount(SettingsView, { global: { plugins: [createVuetify(), i18n] } });
}

describe('SettingsView', () => {
  beforeEach(() => setActivePinia(createPinia()));

  it('offers the browser language first, then each language in its own name', () => {
    const text = mountSettings().get('[data-test="language"]').text();
    expect(text).toMatch(/^Browser language \((English|Français)\)\s*Français\s*English$/);
  });

  it('stores the chosen language and theme', async () => {
    const config = useConfig();
    const wrapper = mountSettings();
    expect(config.locale).toBe('auto');
    await wrapper.get('[data-test="language-fr"] input').setValue(true);
    expect(config.locale).toBe('fr');
    await wrapper.get('[data-test="theme-dark"] input').setValue(true);
    expect(config.theme).toBe('dark');
  });
});
