/** `GET /health` response. The server answers 503 with `degraded` when
 *  the database does not respond. */
export interface Health {
  status: 'ok' | 'degraded';
  version: string;
  database: 'up' | 'down';
}

export type Role = 'admin' | 'user';

/** A user account, as returned by `/api/v1/auth/me`. */
export interface User {
  id: string;
  username: string;
  displayName: string;
  role: Role;
}

/** `POST /api/v1/auth/login` response. */
export interface LoginResponse {
  /** Session token, sent back as `Authorization: Bearer <token>`. */
  token: string;
  /** RFC 3339 expiry of the token. */
  expiresAt: string;
  user: User;
}
