import { HttpError, isForbiddenError } from '@forgeshelf/client';

type Translate = (key: string) => string;

/** Message for the user: the server's explanation when there is one. */
export function errorMessage(e: unknown, t: Translate): string {
  if (isForbiddenError(e)) return t('common.forbidden');
  return e instanceof HttpError ? e.message.replace(/^HTTP \d+: /, '') : t('common.failed');
}
