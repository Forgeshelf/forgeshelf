/** Human-readable relative time ("3 minutes ago"), in the UI locale. */
export function relativeTime(iso: string, locale: string, now: Date = new Date()): string {
  const seconds = Math.round((new Date(iso).getTime() - now.getTime()) / 1000);
  const units: [Intl.RelativeTimeFormatUnit, number][] = [
    ['year', 365 * 24 * 3600],
    ['month', 30 * 24 * 3600],
    ['day', 24 * 3600],
    ['hour', 3600],
    ['minute', 60],
  ];
  const rtf = new Intl.RelativeTimeFormat(locale, { numeric: 'auto' });
  for (const [unit, size] of units) {
    if (Math.abs(seconds) >= size) return rtf.format(Math.round(seconds / size), unit);
  }
  return rtf.format(seconds, 'second');
}

/** `owner/repo` from user input: `owner/repo`, a web URL (with or without
 *  its scheme) or a clone URL; `host` is the forge's host when the input
 *  names one. */
export function parseRepository(input: string): { owner: string; repo: string; host?: string } | null {
  let text = input.trim();
  let host: string | undefined;
  const ssh = /^git@([^:/]+):(.*)$/.exec(text);
  const web = /^https?:\/\/([^/]+)\/(.*)$/.exec(text);
  // `codeberg.org/owner/repo`: a first segment with a dot is a host, as
  // owners and groups seldom hold one.
  const bare = /^([A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+(?::\d+)?)\/([^/]+\/.+)$/.exec(text);
  if (ssh) [, host, text] = ssh;
  else if (web) [, host, text] = web;
  else if (bare) [, host, text] = bare;
  // GitLab pages (`/-/releases`) and subgroups (`group/sub/project`).
  text = text.replace(/\/-\/.*$/, '').replace(/\.git$/, '').replace(/\/+$/, '');
  const match = /^((?:[A-Za-z0-9][A-Za-z0-9._-]*\/)*[A-Za-z0-9][A-Za-z0-9._-]*)\/([A-Za-z0-9][A-Za-z0-9._-]*)$/.exec(text);
  if (!match) return null;
  const found = { owner: match[1], repo: match[2] };
  return host ? { ...found, host: host.toLowerCase().replace(/^www\./, '') } : found;
}

/** The host of a forge's web address. */
export function forgeHost(webUrl: string): string {
  try {
    return new URL(webUrl).host.toLowerCase().replace(/^www\./, '');
  } catch {
    return '';
  }
}

/** `url` if it is an http(s) address, for an `href` taking data from a
 *  forge; undefined otherwise (`javascript:`, `data:`…). */
export function safeHref(url: string | null | undefined): string | undefined {
  if (!url) return undefined;
  try {
    const { protocol } = new URL(url);
    return protocol === 'https:' || protocol === 'http:' ? url : undefined;
  } catch {
    return undefined;
  }
}

/** Icon of a forge kind. */
export function forgeIcon(kind: string | undefined): string {
  return kind === 'gitlab' ? 'mdi-gitlab' : kind === 'forgejo' ? 'mdi-git' : 'mdi-github';
}

/** File size with binary units ("1.5 MiB"), in the UI locale. */
export function formatBytes(bytes: number, locale: string): string {
  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  const digits = unit === 0 || value >= 100 ? 0 : 1;
  return `${new Intl.NumberFormat(locale, { maximumFractionDigits: digits }).format(value)} ${units[unit]}`;
}

const INTERVAL_LABELS: Record<number, string> = {
  900: 'sources.every15m',
  3600: 'sources.everyHour',
  21600: 'sources.every6h',
  86400: 'sources.everyDay',
};

/** "Every hour", or "Every 45 minutes" for a custom interval. */
export function intervalLabel(
  secs: number,
  t: (key: string, values?: Record<string, unknown>) => string
): string {
  const key = INTERVAL_LABELS[secs];
  return key ? t(key) : t('sources.everyMinutes', { n: Math.round(secs / 60) });
}
