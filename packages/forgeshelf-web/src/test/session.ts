import type { Permissions } from '@forgeshelf/client';
import { createPinia, setActivePinia } from 'pinia';

import useAuth from '@/store/AuthStore';

/** A fresh store with a signed-in user: an administrator by default. */
export function signInAs(permissions: Partial<Permissions> = { instance: 'admin' }) {
  setActivePinia(createPinia());
  const auth = useAuth();
  auth.$patch({
    expiresAt: new Date(Date.now() + 3_600_000).toISOString(),
    user: {
      id: 'u1',
      username: 'alice',
      displayName: 'Alice',
      role: permissions.instance === 'admin' ? 'admin' : 'user',
      permissions: { instance: null, shelves: {}, sources: {}, ...permissions },
      provider: null,
      tokenMaxDays: null,
    },
  });
  return auth;
}
