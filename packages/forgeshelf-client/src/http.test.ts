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

  it('sends the session cookie and the CSRF header with every request', async () => {
    const fetchImpl = vi
      .fn()
      .mockImplementation(() => Promise.resolve(jsonResponse({ status: 'ok', version: '0', database: 'up' })));
    await new ForgeshelfClient({ fetchImpl }).health();
    const init = fetchImpl.mock.calls[0][1];
    expect((init.headers as Headers).get('X-Forgeshelf-Csrf')).toBe('1');
    expect((init.headers as Headers).has('Authorization')).toBe(false);
    expect(init.credentials).toBe('same-origin');

    await new ForgeshelfClient({ baseUrl: 'https://api.example', fetchImpl }).health();
    expect(fetchImpl.mock.calls[1][1].credentials).toBe('include');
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

  it('posts credentials to the login endpoint as JSON', async () => {
    const response = {
      token: 'jwt',
      expiresAt: '2026-12-15T00:00:00Z',
      user: { id: 'u1', username: 'alice', displayName: 'Alice', role: 'admin' },
    };
    const fetchImpl = vi.fn().mockResolvedValue(jsonResponse(response));
    const client = new ForgeshelfClient({ fetchImpl });

    await expect(client.login('alice', 'pw')).resolves.toEqual(response);
    const [url, init] = fetchImpl.mock.calls[0];
    expect(url).toBe('/api/v1/auth/login');
    expect(init.method).toBe('POST');
    expect(JSON.parse(init.body)).toEqual({ username: 'alice', password: 'pw' });
    expect((init.headers as Headers).get('Content-Type')).toBe('application/json');
  });

  it('reads the current user and closes the session', async () => {
    const user = { id: 'u1', username: 'alice', displayName: 'Alice', role: 'user' };
    const fetchImpl = vi
      .fn()
      .mockResolvedValueOnce(jsonResponse(user))
      .mockResolvedValueOnce(new Response(null, { status: 204 }));
    const client = new ForgeshelfClient({ fetchImpl });

    await expect(client.me()).resolves.toEqual(user);
    await client.logout();
    expect(fetchImpl.mock.calls.map((c) => [c[0], c[1].method ?? 'GET'])).toEqual([
      ['/api/v1/auth/me', 'GET'],
      ['/api/v1/auth/logout', 'POST'],
    ]);
  });

  it('manages the recipe of a source', async () => {
    const recipe = { packageName: 'tool', assets: [{ pattern: 'amd64', architecture: 'amd64' }] };
    const stored = { ...recipe, revision: 1, updatedAt: '2026-12-14T00:00:00Z', editable: true, warnings: [] };
    const fetchImpl = vi
      .fn()
      .mockResolvedValueOnce(jsonResponse(stored))
      .mockResolvedValueOnce(jsonResponse(stored))
      .mockResolvedValueOnce(new Response(null, { status: 204 }));
    const client = new ForgeshelfClient({ fetchImpl });

    await expect(client.putRecipe('a/b', recipe)).resolves.toEqual(stored);
    await expect(client.getRecipe('a/b')).resolves.toEqual(stored);
    await expect(client.deleteRecipe('a/b')).resolves.toBeUndefined();

    const calls = fetchImpl.mock.calls.map(([url, init]) => [init.method ?? 'GET', url, init.body]);
    expect(calls).toEqual([
      ['PUT', '/api/v1/sources/a%2Fb/recipe', JSON.stringify(recipe)],
      ['GET', '/api/v1/sources/a%2Fb/recipe', undefined],
      ['DELETE', '/api/v1/sources/a%2Fb/recipe', undefined],
    ]);
  });

  it('reads the recipe access, previews a recipe and reports its validation error', async () => {
    const recipe = { packageName: 'tool', assets: [{ pattern: 'amd64', architecture: 'amd64' }] };
    const preview = {
      recipe,
      tag: 'v1.0.0',
      preview: { architecture: 'amd64', files: [], debControl: 'Package: tool', debScripts: [], rpm: {}, rpmScripts: [] },
      warnings: [
        { code: 'distributionPackage', name: 'tool' },
        { code: 'otherSources', name: 'tool', sources: ['acme/a'], hidden: 2 },
      ],
    };
    const fetchImpl = vi
      .fn()
      .mockResolvedValueOnce(jsonResponse({ editable: true }))
      .mockResolvedValueOnce(jsonResponse(preview))
      .mockResolvedValueOnce(jsonResponse({ error: 'packageName must not be empty' }, 400));
    const client = new ForgeshelfClient({ fetchImpl });

    await expect(client.getRecipeAccess('a/b')).resolves.toEqual({ editable: true });
    await expect(client.previewRecipe('a/b', recipe)).resolves.toEqual(preview);
    const error = await client.previewRecipe('a/b', { ...recipe, packageName: '' }).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(HttpError);
    expect((error as HttpError).status).toBe(400);
    expect((error as HttpError).serverMessage).toBe('packageName must not be empty');

    const calls = fetchImpl.mock.calls.map(([url, init]) => [init.method ?? 'GET', url, init.body]);
    expect(calls).toEqual([
      ['GET', '/api/v1/sources/a%2Fb/recipe/access', undefined],
      ['POST', '/api/v1/sources/a%2Fb/recipe/preview', JSON.stringify(recipe)],
      ['POST', '/api/v1/sources/a%2Fb/recipe/preview', JSON.stringify({ ...recipe, packageName: '' })],
    ]);
  });

  it('lists the builds of a source and retries the failed ones', async () => {
    const builds = [
      { releaseId: 'r1', tag: 'v1', architecture: 'amd64', format: 'deb', input: 'tool.tar.gz', status: 'built', name: 'tool_1-1_amd64.deb' },
      { releaseId: 'r1', tag: 'v1', architecture: '', format: null, input: null, status: 'skipped', reason: { code: 'versionAgain', version: '1.0', newer: 'v1.0' } },
    ];
    const fetchImpl = vi
      .fn()
      .mockResolvedValueOnce(jsonResponse(builds))
      .mockResolvedValueOnce(jsonResponse({ retried: 2 }, 202))
      .mockResolvedValueOnce(jsonResponse({ error: 'packages are not built by this server' }, 503));
    const client = new ForgeshelfClient({ fetchImpl });

    await expect(client.listBuilds('a/b')).resolves.toEqual(builds);
    await expect(client.retryBuilds('a/b')).resolves.toEqual({ retried: 2 });
    const error = await client.listBuilds('a/b').catch((e: unknown) => e);
    expect((error as HttpError).status).toBe(503);

    const calls = fetchImpl.mock.calls.map(([url, init]) => [init.method ?? 'GET', url]);
    expect(calls).toEqual([
      ['GET', '/api/v1/sources/a%2Fb/builds'],
      ['POST', '/api/v1/sources/a%2Fb/builds/retry'],
      ['GET', '/api/v1/sources/a%2Fb/builds'],
    ]);
  });

  it('manages sources through the REST endpoints', async () => {
    const source = { id: 'a/b', owner: 'neovim', repo: 'neovim', formats: ['deb'] };
    const fetchImpl = vi
      .fn()
      .mockResolvedValueOnce(jsonResponse(source, 201))
      .mockResolvedValueOnce(jsonResponse(source))
      .mockResolvedValueOnce(new Response(null, { status: 204 }))
      .mockResolvedValueOnce(jsonResponse({ queued: true }, 202))
      .mockResolvedValueOnce(jsonResponse([]));
    const client = new ForgeshelfClient({ fetchImpl });
    const input = { owner: 'neovim', repo: 'neovim', formats: ['deb' as const] };

    await expect(client.createSource(input)).resolves.toEqual(source);
    await client.updateSource('a/b', input);
    await expect(client.deleteSource('a/b')).resolves.toBeUndefined();
    await expect(client.pollSource('a/b')).resolves.toEqual({ queued: true });
    await expect(client.listReleases('a/b')).resolves.toEqual([]);

    const calls = fetchImpl.mock.calls.map(([url, init]) => [init.method ?? 'GET', url]);
    expect(calls).toEqual([
      ['POST', '/api/v1/sources'],
      ['PUT', '/api/v1/sources/a%2Fb'],
      ['DELETE', '/api/v1/sources/a%2Fb'],
      ['POST', '/api/v1/sources/a%2Fb/poll'],
      ['GET', '/api/v1/sources/a%2Fb/releases'],
    ]);
  });

  it('reads the activity feed with an optional limit', async () => {
    const fetchImpl = vi.fn().mockImplementation(() => Promise.resolve(jsonResponse([])));
    const client = new ForgeshelfClient({ fetchImpl });

    await client.listEvents();
    await client.listEvents(10);
    expect(fetchImpl.mock.calls.map(([url]) => url)).toEqual([
      '/api/v1/events',
      '/api/v1/events?limit=10',
    ]);
  });

  it('reads the activity summary', async () => {
    const fetchImpl = vi.fn().mockResolvedValue(jsonResponse({ days: 7, since: '', releasesPublished: 30 }));
    const client = new ForgeshelfClient({ fetchImpl });
    await expect(client.eventsSummary()).resolves.toMatchObject({ releasesPublished: 30 });
    expect(fetchImpl.mock.calls[0][0]).toBe('/api/v1/events/summary?days=7');
  });

  it('lists the shelves and reads the signing key', async () => {
    const fetchImpl = vi.fn().mockImplementation(() => Promise.resolve(jsonResponse([])));
    const client = new ForgeshelfClient({ fetchImpl });
    await client.listShelves();
    await client.getSigningKey();
    expect(fetchImpl.mock.calls.map((c) => c[0])).toEqual(['/api/v1/shelves', '/api/v1/signing-key']);
  });

  it('manages API tokens', async () => {
    const fetchImpl = vi.fn().mockImplementation(() => Promise.resolve(jsonResponse({})));
    const client = new ForgeshelfClient({ fetchImpl });
    const scopes = [{ object: 'source' as const, id: 's1', level: 'maintain' as const }];
    await client.createApiToken('ci-ansible', scopes, 30);
    await client.listApiTokens();
    await client.revokeApiToken('t1');
    const calls = fetchImpl.mock.calls.map((c) => [c[0], c[1].method ?? 'GET', c[1].body]);
    expect(calls).toEqual([
      [
        '/api/v1/api-tokens',
        'POST',
        JSON.stringify({ name: 'ci-ansible', scopes, expiresInDays: 30 }),
      ],
      ['/api/v1/api-tokens', 'GET', undefined],
      ['/api/v1/api-tokens/t1', 'DELETE', undefined],
    ]);
  });

  it('manages read tokens and shelf visibility', async () => {
    const fetchImpl = vi.fn().mockImplementation(() => Promise.resolve(jsonResponse({})));
    const client = new ForgeshelfClient({ fetchImpl });
    await client.createReadToken('ci', 30);
    await client.listReadTokens();
    await client.revokeReadToken('t1');
    await client.setShelfVisibility('s1', 'private');
    const calls = fetchImpl.mock.calls.map((c) => [c[0], c[1].method ?? 'GET', c[1].body]);
    expect(calls).toEqual([
      ['/api/v1/read-tokens', 'POST', JSON.stringify({ name: 'ci', expiresInDays: 30, shelfIds: [] })],
      ['/api/v1/read-tokens', 'GET', undefined],
      ['/api/v1/read-tokens/t1', 'DELETE', undefined],
      ['/api/v1/shelves/s1/visibility', 'PUT', JSON.stringify({ visibility: 'private' })],
    ]);
  });

  it('searches repositories and previews a release', async () => {
    const fetchImpl = vi.fn().mockImplementation(() => Promise.resolve(jsonResponse([])));
    const client = new ForgeshelfClient({ fetchImpl });
    await client.searchRepositories('cli/g h');
    await client.previewRelease('cli', 'cli');
    await client.searchRepositories('tool', 'codeberg');
    await client.previewRelease('acme', 'tool', 'codeberg');
    await client.listForges();
    expect(fetchImpl.mock.calls.map((c) => c[0])).toEqual([
      '/api/v1/forge/repositories?q=cli%2Fg%20h',
      '/api/v1/forge/preview?owner=cli&repo=cli',
      '/api/v1/forge/repositories?q=tool&forge=codeberg',
      '/api/v1/forge/preview?owner=acme&repo=tool&forge=codeberg',
      '/api/v1/forges',
    ]);
  });

  it('lists tasks and reads one with its logs', async () => {
    const fetchImpl = vi.fn().mockImplementation(() => Promise.resolve(jsonResponse({})));
    const client = new ForgeshelfClient({ fetchImpl });
    await client.listTasks();
    await client.getTask('t1');
    await client.getCacheStats();
    expect(fetchImpl.mock.calls.map((c) => c[0])).toEqual(['/api/v1/tasks', '/api/v1/tasks/t1', '/api/v1/cache']);
  });

  it('builds icon addresses', () => {
    expect(new ForgeshelfClient({}).iconUrl('ab')).toBe('/api/v1/assets/ab/icon');
    expect(new ForgeshelfClient({ baseUrl: 'https://x/' }).iconUrl('ab')).toBe('https://x/api/v1/assets/ab/icon');
  });

  it('manages notification channels', async () => {
    const fetchImpl = vi.fn().mockImplementation(() => Promise.resolve(jsonResponse({})));
    const client = new ForgeshelfClient({ fetchImpl });
    const input = {
      name: 'ci',
      target: { kind: 'webhook' as const, url: 'https://ci.example' },
      enabled: true,
      includePrereleases: false,
      sourceIds: [],
    };
    await client.listNotifications();
    await client.createNotification(input);
    await client.updateNotification('n1', input);
    await client.testNotification('n1');
    await client.deleteNotification('n1');
    const calls = fetchImpl.mock.calls.map((c) => [c[0], c[1].method ?? 'GET']);
    expect(calls).toEqual([
      ['/api/v1/notifications', 'GET'],
      ['/api/v1/notifications', 'POST'],
      ['/api/v1/notifications/n1', 'PUT'],
      ['/api/v1/notifications/n1/test', 'POST'],
      ['/api/v1/notifications/n1', 'DELETE'],
    ]);
  });

  it('manages shelves', async () => {
    const fetchImpl = vi.fn().mockImplementation(() => Promise.resolve(jsonResponse({})));
    const client = new ForgeshelfClient({ fetchImpl });
    const input = { name: 'Team', visibility: 'public' as const, autoInclude: true, sourceIds: [] };
    await client.createShelf({ ...input, format: 'apt', slug: 'team' });
    await client.updateShelf('s1', input);
    await client.deleteShelf('s1');
    await client.createShelfKey('s1');
    await client.deleteShelfKey('s1');
    const calls = fetchImpl.mock.calls.map((c) => [c[0], c[1].method ?? 'GET']);
    expect(calls).toEqual([
      ['/api/v1/shelves', 'POST'],
      ['/api/v1/shelves/s1', 'PUT'],
      ['/api/v1/shelves/s1', 'DELETE'],
      ['/api/v1/shelves/s1/signing-key', 'POST'],
      ['/api/v1/shelves/s1/signing-key', 'DELETE'],
    ]);
  });

  it('manages environments', async () => {
    const fetchImpl = vi.fn().mockImplementation(() => Promise.resolve(jsonResponse({})));
    const client = new ForgeshelfClient({ fetchImpl });
    await client.listEnvironments('s1');
    await client.createEnvironment('s1', 'prod', 'stable');
    await client.promoteEnvironment('e1');
    await client.rollbackEnvironment('e1');
    await client.deleteEnvironment('e1');
    const calls = fetchImpl.mock.calls.map((c) => [c[0], c[1].method ?? 'GET', c[1].body]);
    expect(calls).toEqual([
      ['/api/v1/shelves/s1/environments', 'GET', undefined],
      ['/api/v1/shelves/s1/environments', 'POST', JSON.stringify({ name: 'prod', channel: 'stable' })],
      ['/api/v1/environments/e1/promote', 'POST', undefined],
      ['/api/v1/environments/e1/rollback', 'POST', undefined],
      ['/api/v1/environments/e1', 'DELETE', undefined],
    ]);
  });

  it('manages users and their grants', async () => {
    const fetchImpl = vi.fn().mockImplementation(() => Promise.resolve(jsonResponse({})));
    const client = new ForgeshelfClient({ fetchImpl });
    await client.listUsers();
    await client.createUser({ username: 'bob', password: 'long enough', role: 'user' });
    await client.updateUser('u1', { displayName: 'Bob', role: 'user', disabled: true });
    await client.setUserGrants('u1', [{ object: 'instance', level: 'read' }]);
    const calls = fetchImpl.mock.calls.map((c) => [c[0], c[1].method ?? 'GET', c[1].body]);
    expect(calls).toEqual([
      ['/api/v1/users', 'GET', undefined],
      ['/api/v1/users', 'POST', JSON.stringify({ username: 'bob', password: 'long enough', role: 'user' })],
      ['/api/v1/users/u1', 'PUT', JSON.stringify({ displayName: 'Bob', role: 'user', disabled: true })],
      ['/api/v1/users/u1/grants', 'PUT', JSON.stringify([{ object: 'instance', level: 'read' }])],
    ]);
  });

  it('reads the session and the sign-in providers, and links identities', async () => {
    const fetchImpl = vi.fn().mockImplementation(() => Promise.resolve(jsonResponse({})));
    const client = new ForgeshelfClient({ fetchImpl });
    await client.session();
    await client.authProviders();
    await client.linkIdentity('u1', 'oidc', 'sub-1');
    await client.unlinkIdentity('u1');
    await client.unlockUser('u1');
    const calls = fetchImpl.mock.calls.map((c) => [c[0], c[1].method ?? 'GET', c[1].body]);
    expect(calls).toEqual([
      ['/api/v1/auth/session', 'GET', undefined],
      ['/api/v1/auth/providers', 'GET', undefined],
      ['/api/v1/users/u1/identity', 'PUT', JSON.stringify({ provider: 'oidc', subject: 'sub-1' })],
      ['/api/v1/users/u1/identity', 'DELETE', undefined],
      ['/api/v1/users/u1/unlock', 'POST', undefined],
    ]);
  });

  it('manages group rules', async () => {
    const fetchImpl = vi.fn().mockImplementation(() => Promise.resolve(jsonResponse({})));
    const client = new ForgeshelfClient({ fetchImpl });
    await client.listGroupRules();
    await client.createGroupRule({ provider: 'oidc', group: 'admins', role: 'admin' });
    await client.deleteGroupRule('r1');
    const calls = fetchImpl.mock.calls.map((c) => [c[0], c[1].method ?? 'GET', c[1].body]);
    expect(calls).toEqual([
      ['/api/v1/group-rules', 'GET', undefined],
      ['/api/v1/group-rules', 'POST', JSON.stringify({ provider: 'oidc', group: 'admins', role: 'admin' })],
      ['/api/v1/group-rules/r1', 'DELETE', undefined],
    ]);
  });

  it('returns the health of a degraded backend instead of failing', async () => {
    const degraded = { status: 'degraded', version: '0.1.0', database: 'down' };
    const fetchImpl = vi.fn().mockResolvedValue(jsonResponse(degraded, 503));
    await expect(new ForgeshelfClient({ fetchImpl }).health()).resolves.toEqual(degraded);

    const down = vi.fn().mockResolvedValue(new Response('bad gateway', { status: 502 }));
    await expect(new ForgeshelfClient({ fetchImpl: down }).health()).rejects.toBeInstanceOf(HttpError);
  });

  it('falls back to the status text when the body is not JSON', async () => {
    const fetchImpl = vi
      .fn()
      .mockResolvedValue(new Response('oops', { status: 502, statusText: 'Bad Gateway' }));
    const client = new ForgeshelfClient({ fetchImpl });

    await expect(client.health()).rejects.toThrow('HTTP 502: Bad Gateway');
  });
});
