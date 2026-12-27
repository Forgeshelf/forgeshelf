import type { Router } from 'vue-router';

const KEY = 'forgeshelf:chunk-reload';

/** A lazy page that failed to load: after an upgrade, the chunks of the
 *  build still open are gone from the server. */
export function isChunkLoadError(error: unknown): boolean {
  const message = error instanceof Error ? error.message : String(error);
  return /dynamically imported module|Importing a module script failed|Unable to preload CSS/i.test(message);
}

/** Load the page again from the server once when a lazy page fails to
 *  load, to pick up the new build; not again for the same page if the
 *  reload did not help. */
export function reloadOnChunkError(
  router: Router,
  storage: Storage = window.sessionStorage,
  reload: (path: string) => void = (path) => window.location.assign(path)
): void {
  router.onError((error, to) => {
    if (!isChunkLoadError(error) || storage.getItem(KEY) === to.fullPath) return;
    storage.setItem(KEY, to.fullPath);
    reload(to.fullPath);
  });
  router.afterEach((_to, _from, failure) => {
    if (!failure) storage.removeItem(KEY);
  });
}
