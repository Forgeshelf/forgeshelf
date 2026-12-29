import type { Permissions, User } from '@forgeshelf/client';
import { createPinia, setActivePinia } from 'pinia';

import useAuth from '@/store/AuthStore';

/** A fresh store with a signed-in user: an administrator by default. The
 *  role follows the instance grant unless given. */
export function signInAs(
  permissions: Partial<Permissions> = { instance: 'admin' },
  role: User['role'] = permissions.instance === 'admin' ? 'admin' : 'user',
) {
  setActivePinia(createPinia());
  const auth = useAuth();
  auth.$patch({
    expiresAt: new Date(Date.now() + 3_600_000).toISOString(),
    user: {
      id: 'u1',
      username: 'alice',
      displayName: 'Alice',
      role,
      permissions: { instance: null, shelves: {}, sources: {}, ...permissions },
      provider: null,
      tokenMaxDays: null,
    },
  });
  return auth;
}
