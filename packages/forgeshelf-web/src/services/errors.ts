import { HttpError } from '@forgeshelf/client';

import i18n from '@/plugins/i18n';

type Translate = (key: string, named?: Record<string, unknown>) => string;

/** Messages the backend sends, and their translation keys. */
const KNOWN: Record<string, string> = {
  'invalid username or password': 'errors.server.invalidCredentials',
  'too many failed sign-in attempts, retry later': 'errors.server.tooManyAttempts',
  'authentication required': 'errors.server.authRequired',
  'this repository is already watched': 'errors.server.alreadyWatched',
  'background polling is disabled': 'errors.server.pollingDisabled',
  'the source is disabled': 'errors.server.sourceDisabled',
  'source not found': 'errors.server.sourceNotFound',
  'the source was changed meanwhile, reload and retry': 'errors.server.sourceChanged',
  'the source was made private or public meanwhile, reload and retry': 'errors.server.sourceChanged',
  'resource not found': 'errors.server.notFound',
  'not found': 'errors.server.notFound',
  'owner is not a valid name': 'errors.server.invalidOwner',
  'repo is not a valid name': 'errors.server.invalidRepo',
  'select at least one package format': 'errors.server.noFormat',
  'name must be 1 to 100 characters': 'errors.server.tokenName',
  'visibility must be public or private': 'errors.server.invalidVisibility',
};

/** Messages with a variable part. */
const PATTERNS: [RegExp, string][] = [
  [/^keepReleases must be between 1 and (?<max>\d+)$/, 'errors.server.keepReleases'],
  [/^pollIntervalSecs must be between (?<min>\d+) and (?<max>\d+)$/, 'errors.server.pollInterval'],
  [/^expiresInDays must be/, 'errors.server.tokenExpiry'],
  [/^(?<field>\w+) is not a valid regex: (?<detail>[\s\S]*)$/, 'errors.server.invalidRegex'],
  [/^(?<field>\w+) must not be empty$/, 'errors.server.emptyField'],
];

const STATUSES = [400, 401, 403, 404, 409, 429, 503];

/** Message for the user, in their language: a known server message is
 *  translated; otherwise a translated explanation of the status, with the
 *  server's own words as detail when they are not in the user's language. */
export function errorMessage(e: unknown, t: Translate): string {
  if (!(e instanceof HttpError)) return t('common.failed');
  const server = e.serverMessage;
  if (KNOWN[server]) return t(KNOWN[server]);
  for (const [pattern, key] of PATTERNS) {
    const match = pattern.exec(server);
    if (match) return t(key, match.groups ?? {});
  }
  if (e.status === 403) return t('common.forbidden');
  const generic = STATUSES.includes(e.status) ? t(`errors.status.${e.status}`) : t('common.failed');
  if (!server || i18n.global.locale.value === 'en') return server || generic;
  return `${generic} (${server})`;
}
