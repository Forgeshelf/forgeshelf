import { createPinia, setActivePinia } from 'pinia';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { client } from '@/services/client';
import useAuth from '@/store/AuthStore';

const user = {
  id: 'u1',
  username: 'alice',
  displayName: 'Alice',
  role: 'admin' as const,
  permissions: { instance: 'admin' as const, shelves: {}, sources: {} },
  provider: null,
  tokenMaxDays: null,
};

function inHours(h: number): string {
  return new Date(Date.now() + h * 3600_000).toISOString();
}

describe('AuthStore', () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    vi.restoreAllMocks();
  });

  it('stores the session on login', async () => {
    vi.spyOn(client, 'login').mockResolvedValue({ expiresAt: inHours(1), user });
    const auth = useAuth();
    await auth.login('alice', 'pw');
    expect(client.login).toHaveBeenCalledWith('alice', 'pw');
    expect(auth.isAuthenticated).toBe(true);
    expect(auth.isAdmin).toBe(true);
  });

  it('takes up a session opened through a provider', async () => {
    vi.spyOn(client, 'session').mockResolvedValue({ expiresAt: inHours(8), user: { ...user, provider: 'oidc' } });
    const auth = useAuth();
    await auth.resume();
    expect(auth.isAuthenticated).toBe(true);
    expect(auth.user?.provider).toBe('oidc');
  });

  it('treats an expired token as signed out', () => {
    const auth = useAuth();
    auth.$patch({ expiresAt: inHours(-1), user });
    expect(auth.isAuthenticated).toBe(false);
  });

  it('logs out on the server, and locally even if the server is unreachable', async () => {
    const logout = vi.spyOn(client, 'logout').mockRejectedValue(new Error('offline'));
    const auth = useAuth();
    auth.$patch({ expiresAt: inHours(1), user });
    await auth.logout();
    expect(logout).toHaveBeenCalled();
    expect(auth.isAuthenticated).toBe(false);
    expect(auth.user).toBeNull();
  });

  it('keeps no session secret in the persisted state', async () => {
    vi.spyOn(client, 'login').mockResolvedValue({ expiresAt: inHours(1), user });
    const auth = useAuth();
    await auth.login('alice', 'pw');
    expect(Object.keys(auth.$state).sort()).toEqual(['expiresAt', 'user']);
  });

  it('derives what the user may do from their permissions', () => {
    const auth = useAuth();
    auth.$patch({
      expiresAt: inHours(1),
      user: {
        ...user,
        role: 'user',
        permissions: { instance: 'read', shelves: { sh1: 'admin' }, sources: { s1: 'maintain' } },
      },
    });
    expect(auth.canMaintainInstance).toBe(false);
    expect(auth.canAdminInstance).toBe(false);
    expect(auth.canMaintainSource('s1')).toBe(true);
    expect(auth.canMaintainSource('s2')).toBe(false);
    expect(auth.canAdminShelf('sh1')).toBe(true);
    expect(auth.canAdminShelf('sh2')).toBe(false);    expect(auth.canWriteRecipes).toBe(false);
    auth.$patch({ user: { ...user, permissions: { instance: 'maintain', shelves: {}, sources: {} } } });
    expect(auth.canWriteRecipes).toBe(false);
    auth.$patch({ user: { ...user, role: 'user', permissions: { instance: 'admin', shelves: {}, sources: {} } } });
    expect(auth.canWriteRecipes).toBe(true);
    expect(auth.canAdminInstance).toBe(true);
    expect(auth.isAdmin).toBe(false);
  });

  it('refreshes the user only when signed in', async () => {
    const me = vi.spyOn(client, 'me').mockResolvedValue({ ...user, displayName: 'Alice B.' });
    const auth = useAuth();
    await auth.refresh();
    expect(me).not.toHaveBeenCalled();

    auth.$patch({ expiresAt: inHours(1), user });
    await auth.refresh();
    expect(auth.user?.displayName).toBe('Alice B.');
  });
});
