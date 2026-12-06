import { ForgeshelfClient } from '@forgeshelf/client';

let onUnauthorized: () => void = () => {};

/** Shared API client. Same origin by default: Caddy (prod) or Vite (dev)
 *  proxies the backend. `VITE_API_BASE_URL` points elsewhere if needed.
 *  The session is an httpOnly cookie the browser sends by itself; the 401
 *  handler is bound later by `bindSession`, which avoids an import cycle
 *  between the client and the auth store. */
export const client = new ForgeshelfClient({
  baseUrl: import.meta.env.VITE_API_BASE_URL ?? '',
  onUnauthorized: () => onUnauthorized(),
});

/** Plug the auth store into the client: what to do on a 401. */
export function bindSession(unauthorized: () => void): void {
  onUnauthorized = unauthorized;
}
