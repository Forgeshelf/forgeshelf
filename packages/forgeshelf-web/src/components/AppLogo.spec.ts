import { mount } from '@vue/test-utils';
import { describe, expect, it } from 'vitest';

import AppLogo from '@/components/AppLogo.vue';

import favicon from '../../public/favicon.svg?raw';

/** Shapes of an SVG, ignoring attributes that only concern the root. */
function shapes(svg: string): string[] {
  return [...svg.matchAll(/<(rect|path)\b([^>]*?)\/?>/g)].map(([, tag, attrs]) =>
    `${tag} ${attrs.replace(/\s+/g, ' ').trim()}`
  );
}

describe('AppLogo', () => {
  it('draws exactly the favicon', () => {
    const logo = mount(AppLogo).html();
    expect(shapes(logo)).toEqual(shapes(favicon));
    expect(shapes(logo).length).toBeGreaterThan(0);
  });

  it('scales to the requested size', () => {
    const svg = mount(AppLogo, { props: { size: 56 } }).get('svg');
    expect(svg.attributes('width')).toBe('56');
    expect(svg.attributes('height')).toBe('56');
  });
});
