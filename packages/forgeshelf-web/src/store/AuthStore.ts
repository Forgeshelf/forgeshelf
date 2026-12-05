import type { User } from '@forgeshelf/client';
import { defineStore } from 'pinia';

import { client } from '@/services/client';

interface AuthState {
  token: string | null;
  /** RFC 3339 expiry of the token. */
  expiresAt: string | null;
  user: User | null;
}

/** Signed-in session, persisted in localStorage. */
export default defineStore('auth', {
  state: (): AuthState => ({ token: null, expiresAt: null, user: null }),
  getters: {
    isAuthenticated(state): boolean {
      return (
        state.token !== null &&
        state.expiresAt !== null &&
        new Date(state.expiresAt).getTime() > Date.now()
      );
    },
    isAdmin(state): boolean {
      return state.user?.role === 'admin';
    },
  },
  actions: {
    async login(username: string, password: string): Promise<void> {
      const session = await client.login(username, password);
      this.token = session.token;
      this.expiresAt = session.expiresAt;
      this.user = session.user;
    },
    /** Reload the user (role or name may have changed). A 401 logs out
     *  through the client's unauthorized handler. */
    async refresh(): Promise<void> {
      if (!this.isAuthenticated) return;
      this.user = await client.me();
    },
    logout(): void {
      this.token = null;
      this.expiresAt = null;
      this.user = null;
    },
  },
  persist: true,
});
