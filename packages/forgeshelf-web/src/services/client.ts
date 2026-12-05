import { ForgeshelfClient } from '@forgeshelf/client';

type TokenGetter = () => string | null;

let tokenGetter: TokenGetter = () => null;
let onUnauthorized: () => void = () => {};

/** Shared API client. Same origin by default: Caddy (prod) or Vite (dev)
 *  proxies the backend. `VITE_API_BASE_URL` points elsewhere if needed.
 *  The session is bound later by `bindSession`, which avoids an import
 *  cycle between the client and the auth store. */
export const client = new ForgeshelfClient({
  baseUrl: import.meta.env.VITE_API_BASE_URL ?? '',
  tokenGetter: () => tokenGetter(),
  onUnauthorized: () => onUnauthorized(),
});

/** Plug the auth store into the client: token source and 401 handler. */
export function bindSession(getToken: TokenGetter, unauthorized: () => void): void {
  tokenGetter = getToken;
  onUnauthorized = unauthorized;
}
