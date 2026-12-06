import type { PackageFormat, ShelfFormat } from '@forgeshelf/client';

/** One colour per package format, everywhere: red for Debian, indigo for
 *  RPM, green for Android. */
export const FORMAT_COLORS: Record<PackageFormat, string> = { deb: 'error', rpm: 'info', apk: 'success' };

/** Package format a repository of each kind publishes. */
export const SHELF_PACKAGE_FORMAT: Record<ShelfFormat, PackageFormat> = { apt: 'deb', rpm: 'rpm', fdroid: 'apk' };
