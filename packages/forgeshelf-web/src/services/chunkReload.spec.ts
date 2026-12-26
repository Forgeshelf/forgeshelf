import { describe, expect, it, vi } from 'vitest';
import { createMemoryHistory, createRouter } from 'vue-router';

import { isChunkLoadError, reloadOnChunkError } from '@/services/chunkReload';

function memoryStorage(): Storage {
  const items = new Map<string, string>();
  return {
    get length() {
      return items.size;
    },
    clear: () => items.clear(),
    getItem: (k) => items.get(k) ?? null,
    key: (i) => [...items.keys()][i] ?? null,
    removeItem: (k) => void items.delete(k),
    setItem: (k, v) => void items.set(k, v),
  };
}

describe('isChunkLoadError', () => {
  it('recognizes the browsers’ messages for a missing chunk', () => {
    expect(isChunkLoadError(new TypeError('Failed to fetch dynamically imported module: /assets/a.js'))).toBe(true);
    expect(isChunkLoadError(new TypeError('error loading dynamically imported module: /assets/a.js'))).toBe(true);
    expect(isChunkLoadError(new TypeError('Importing a module script failed.'))).toBe(true);
    expect(isChunkLoadError(new Error('Unable to preload CSS for /assets/a.css'))).toBe(true);
    expect(isChunkLoadError(new Error('HTTP 500'))).toBe(false);
  });
});

describe('reloadOnChunkError', () => {
  function setup(storage: Storage) {
    const missing = () => Promise.reject(new TypeError('Failed to fetch dynamically imported module: /assets/x.js'));
    const router = createRouter({
      history: createMemoryHistory(),
      routes: [
        { path: '/', component: { render: () => null } },
        { path: '/tasks', component: missing },
      ],
    });
    const reload = vi.fn();
    reloadOnChunkError(router, storage, reload);
    return { router, reload };
  }

  it('reloads once on a missing chunk, and again after a page loaded', async () => {
    const storage = memoryStorage();
    const first = setup(storage);
    await first.router.push('/tasks').catch(() => {});
    expect(first.reload).toHaveBeenCalledWith('/tasks');

    // The reloaded build still misses it: no reload loop.
    const second = setup(storage);
    await second.router.push('/tasks').catch(() => {});
    expect(second.reload).not.toHaveBeenCalled();

    await second.router.push('/');
    await second.router.push('/tasks').catch(() => {});
    expect(second.reload).toHaveBeenCalledOnce();
  });
});
