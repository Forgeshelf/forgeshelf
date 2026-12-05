import { describe, expect, it } from 'vitest';

import { HttpError, isConflictError, isForbiddenError, isUnauthorizedError } from './errors';

describe('error helpers', () => {
  it('classify HttpError by status', () => {
    expect(isUnauthorizedError(new HttpError(401, 'x'))).toBe(true);
    expect(isForbiddenError(new HttpError(403, 'x'))).toBe(true);
    expect(isConflictError(new HttpError(409, 'x'))).toBe(true);
    expect(isForbiddenError(new HttpError(404, 'x'))).toBe(false);
  });

  it('ignore errors that are not HttpError', () => {
    expect(isForbiddenError(new Error('HTTP 403: x'))).toBe(false);
    expect(isConflictError('409')).toBe(false);
  });

  it('keep the status in the message', () => {
    expect(new HttpError(500, 'boom').message).toBe('HTTP 500: boom');
  });
});
