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

  it('outlines the tile with the same rounded corners when asked', () => {
    expect(mount(AppLogo).find('[data-test="logo-outline"]').exists()).toBe(false);
    const outline = mount(AppLogo, { props: { outlined: true, size: 32 } }).get('[data-test="logo-outline"]');
    // 1px at 32px is 2 viewBox units; the path is inset by half of it, so the stroke
    // fills the tile edge exactly, with the tile's own corner (rx 12).
    expect(outline.attributes('stroke-width')).toBe('2');
    expect(outline.attributes('x')).toBe('1');
    expect(outline.attributes('width')).toBe('62');
    expect(Number(outline.attributes('rx')) + Number(outline.attributes('x'))).toBe(12);
  });
});
