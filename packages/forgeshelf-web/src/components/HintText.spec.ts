import { mount } from '@vue/test-utils';
import { describe, expect, it } from 'vitest';
import { defineComponent, h } from 'vue';
import { createVuetify } from 'vuetify';

import HintText from '@/components/HintText.vue';

const Inline = defineComponent({
  setup: (_, { slots }) => () => h('div', [slots.activator?.({ props: {} })]),
});

describe('HintText', () => {
  it('is reachable by keyboard and announces its hint', () => {
    const wrapper = mount(HintText, {
      props: { text: '2 minutes ago', hint: '09/12/2026 10:00' },
      global: { plugins: [createVuetify()], stubs: { VTooltip: Inline } },
    });
    const span = wrapper.get('span');
    expect(span.text()).toBe('2 minutes ago');
    expect(span.attributes('tabindex')).toBe('0');
    expect(span.attributes('aria-label')).toBe('2 minutes ago (09/12/2026 10:00)');
  });
});
