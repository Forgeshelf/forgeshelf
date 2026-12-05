/** Error raised for any non-2xx response. `status` is the HTTP status code. */
export class HttpError extends Error {
  readonly status: number;

  constructor(status: number, message: string) {
    super(`HTTP ${status}: ${message}`);
    this.name = 'HttpError';
    this.status = status;
  }
}

function statusOf(error: unknown): number | null {
  return error instanceof HttpError ? error.status : null;
}

/** The caller is not signed in, or the session expired (HTTP 401). */
export function isUnauthorizedError(error: unknown): boolean {
  return statusOf(error) === 401;
}

/** The caller lacks the rights the request needs (HTTP 403). The server also
 *  answers 403 for objects that do not exist, so it never leaks existence. */
export function isForbiddenError(error: unknown): boolean {
  return statusOf(error) === 403;
}

/** The row changed since it was read (HTTP 409). */
export function isConflictError(error: unknown): boolean {
  return statusOf(error) === 409;
}
