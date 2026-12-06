/** F-Droid repository addresses, as clients add them. */

import { renderSVG } from 'uqr';

export type FdroidChannel = 'stable' | 'prerelease';

/** `https://host/fdroid/repo`, `…/fdroid/prerelease/repo`, under
 *  `/s/{slug}` for other shelves. */
export function fdroidRepoUrl(origin: string, slug: string, channel: FdroidChannel): string {
  const root = slug === 'default' ? '/fdroid' : `/s/${slug}/fdroid`;
  return `${origin}${root}${channel === 'stable' ? '/repo' : '/prerelease/repo'}`;
}

/** The address to add, with the fingerprint the client checks; with a
 *  token as HTTP Basic credentials (user `token`) when given. */
export function fdroidAddUrl(repoUrl: string, fingerprint: string, token: string | null = null): string {
  const url = new URL(repoUrl);
  if (token) {
    url.username = 'token';
    url.password = token;
  }
  url.searchParams.set('fingerprint', fingerprint.toUpperCase());
  // The placeholder of a token stays readable.
  return url.toString().replace(encodeURIComponent('<TOKEN>'), '<TOKEN>');
}

/** A QR code of `text`, as an SVG document. */
export function qrSvg(text: string): string {
  return renderSVG(text, { border: 2 });
}
