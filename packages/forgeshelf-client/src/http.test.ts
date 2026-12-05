import { describe, expect, it, vi } from 'vitest';

import { HttpError } from './errors';
import { ForgeshelfClient } from './http';

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });
}

describe('ForgeshelfClient', () => {
  it('calls /health on the base URL, without a trailing slash', async () => {
    const health = { status: 'ok', version: '0.1.0', database: 'up' };
    const fetchImpl = vi.fn().mockResolvedValue(jsonResponse(health));
    const client = new ForgeshelfClient({ baseUrl: 'http://api/', fetchImpl });

    await expect(client.health()).resolves.toEqual(health);
    expect(fetchImpl.mock.calls[0][0]).toBe('http://api/health');
  });

  it('sends the bearer token when signed in', async () => {
    const fetchImpl = vi
      .fn()
      .mockResolvedValue(jsonResponse({ status: 'ok', version: '0', database: 'up' }));
    const client = new ForgeshelfClient({ tokenGetter: () => 'tok', fetchImpl });

    await client.health();
    const headers = fetchImpl.mock.calls[0][1].headers as Headers;
    expect(headers.get('Authorization')).toBe('Bearer tok');
  });

  it('raises HttpError with the server message and reports 401', async () => {
    const onUnauthorized = vi.fn();
    const fetchImpl = vi.fn().mockResolvedValue(jsonResponse({ error: 'invalid token' }, 401));
    const client = new ForgeshelfClient({ onUnauthorized, fetchImpl });

    const error = await client.health().catch((e: unknown) => e);
    expect(error).toBeInstanceOf(HttpError);
    expect((error as HttpError).status).toBe(401);
    expect((error as HttpError).message).toBe('HTTP 401: invalid token');
    expect(onUnauthorized).toHaveBeenCalledOnce();
  });

  it('falls back to the status text when the body is not JSON', async () => {
    const fetchImpl = vi
      .fn()
      .mockResolvedValue(new Response('oops', { status: 502, statusText: 'Bad Gateway' }));
    const client = new ForgeshelfClient({ fetchImpl });

    await expect(client.health()).rejects.toThrow('HTTP 502: Bad Gateway');
  });
});
