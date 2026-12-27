import type { GrantLevel, User } from '@forgeshelf/client';
import { defineStore } from 'pinia';

import { client } from '@/services/client';

const RANK: Record<GrantLevel, number> = { read: 1, maintain: 2, admin: 3 };

function atLeast(level: GrantLevel | null | undefined, wanted: GrantLevel): boolean {
  return level !== null && level !== undefined && RANK[level] >= RANK[wanted];
}

interface AuthState {
  /** RFC 3339 expiry of the session (the session itself is an httpOnly
   *  cookie, out of reach of scripts). */
  expiresAt: string | null;
  user: User | null;
}

/** Who is signed in, and until when; persisted in localStorage. */
export default defineStore('auth', {
  state: (): AuthState => ({ expiresAt: null, user: null }),
  getters: {
    isAuthenticated(state): boolean {
      return (
        state.user !== null &&
        state.expiresAt !== null &&
        new Date(state.expiresAt).getTime() > Date.now()
      );
    },
    isAdmin(state): boolean {
      return state.user?.role === 'admin';
    },
    /** See sources and background tasks. */
    canReadInstance(state): boolean {
      return atLeast(state.user?.permissions?.instance, 'read');
    },
    /** Add sources, manage read tokens. */
    canMaintainInstance(state): boolean {
      return atLeast(state.user?.permissions?.instance, 'maintain');
    },
    /** Edit, check or delete this source. */
    canMaintainSource(state): (id: string) => boolean {
      return (id) =>
        atLeast(state.user?.permissions?.instance, 'maintain') ||
        atLeast(state.user?.permissions?.sources[id], 'maintain');
    },
    /** Manage accounts and grants: the admin role, or `admin` granted on
     *  the instance. */
    canAdminInstance(state): boolean {
      return atLeast(state.user?.permissions?.instance, 'admin');
    },
    /** Write the recipe of any new source: an instance administrator. With
     *  `FORGESHELF_RECIPES=maintainers` the maintainers of a source may too,
     *  but the front does not know that setting before a source exists (the
     *  server tells per source, `GET …/recipe/access`): it offers recipes
     *  at creation to those always allowed only. */
    canWriteRecipes(state): boolean {
      return atLeast(state.user?.permissions?.instance, 'admin');
    },
    /** Change this shelf's visibility. */
    canAdminShelf(state): (id: string) => boolean {
      return (id) =>
        atLeast(state.user?.permissions?.instance, 'admin') ||
        atLeast(state.user?.permissions?.shelves[id], 'admin');
    },
  },
  actions: {
    async login(username: string, password: string): Promise<void> {
      const session = await client.login(username, password);
      this.expiresAt = session.expiresAt;
      this.user = session.user;
    },
    /** Take up the session a provider sign-in opened (the cookie is set). */
    async resume(): Promise<void> {
      const session = await client.session();
      this.expiresAt = session.expiresAt;
      this.user = session.user;
    },
    /** Reload the user (role or name may have changed). A 401 logs out
     *  through the client's unauthorized handler. */
    async refresh(): Promise<void> {
      if (!this.isAuthenticated) return;
      this.user = await client.me();
    },
    /** Forget the session locally (expired, or the server said 401). */
    clear(): void {
      this.expiresAt = null;
      this.user = null;
    },
    /** Sign out: the server clears the cookie, then the session is forgotten. */
    async logout(): Promise<void> {
      try {
        await client.logout();
      } catch {
        // Signed out locally anyway; the cookie expires on its own.
      }
      this.clear();
    },
  },
  persist: true,
});
