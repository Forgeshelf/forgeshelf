import { ForgeshelfClient } from '@forgeshelf/client';

/** Shared API client. Same origin by default: Caddy (prod) or Vite (dev)
 *  proxies the backend. `VITE_API_BASE_URL` points elsewhere if needed. */
export const client = new ForgeshelfClient({
  baseUrl: import.meta.env.VITE_API_BASE_URL ?? '',
});
