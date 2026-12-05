/** `GET /health` response. The server answers 503 with `degraded` when
 *  the database does not respond. */
export interface Health {
  status: 'ok' | 'degraded';
  version: string;
  database: 'up' | 'down';
}
