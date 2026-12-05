import { createPinia, setActivePinia } from 'pinia';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { client } from '@/services/client';
import useAuth from '@/store/AuthStore';

const user = { id: 'u1', username: 'alice', displayName: 'Alice', role: 'admin' as const };

function inHours(h: number): string {
  return new Date(Date.now() + h * 3600_000).toISOString();
}

describe('AuthStore', () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    vi.restoreAllMocks();
  });

  it('stores the session on login', async () => {
    vi.spyOn(client, 'login').mockResolvedValue({ token: 'jwt', expiresAt: inHours(1), user });
    const auth = useAuth();
    await auth.login('alice', 'pw');
    expect(client.login).toHaveBeenCalledWith('alice', 'pw');
    expect(auth.isAuthenticated).toBe(true);
    expect(auth.isAdmin).toBe(true);
  });

  it('treats an expired token as signed out', () => {
    const auth = useAuth();
    auth.$patch({ token: 'jwt', expiresAt: inHours(-1), user });
    expect(auth.isAuthenticated).toBe(false);
  });

  it('logs out', () => {
    const auth = useAuth();
    auth.$patch({ token: 'jwt', expiresAt: inHours(1), user });
    auth.logout();
    expect(auth.isAuthenticated).toBe(false);
    expect(auth.user).toBeNull();
  });

  it('refreshes the user only when signed in', async () => {
    const me = vi.spyOn(client, 'me').mockResolvedValue({ ...user, displayName: 'Alice B.' });
    const auth = useAuth();
    await auth.refresh();
    expect(me).not.toHaveBeenCalled();

    auth.$patch({ token: 'jwt', expiresAt: inHours(1), user });
    await auth.refresh();
    expect(auth.user?.displayName).toBe('Alice B.');
  });
});
