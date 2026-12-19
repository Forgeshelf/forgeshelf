import type { PackageFormat, ShelfFormat } from '@forgeshelf/client';

/** One colour per package format, everywhere: red for Debian, indigo for
 *  RPM, green for Android, blue-grey for Alpine, cyan for Arch, amber for
 *  AppImages. */
export const FORMAT_COLORS: Record<PackageFormat, string> = {
  deb: 'error',
  rpm: 'info',
  apk: 'success',
  alpine: 'blue-grey',
  arch: 'cyan',
  appimage: 'amber',
};

/** Every package format a source may serve. */
export const PACKAGE_FORMATS = Object.keys(FORMAT_COLORS) as PackageFormat[];

/** Package format a repository of each kind publishes. */
export const SHELF_PACKAGE_FORMAT: Record<ShelfFormat, PackageFormat> = {
  apt: 'deb',
  rpm: 'rpm',
  fdroid: 'apk',
  alpine: 'alpine',
  arch: 'arch',
  appimage: 'appimage',
};

/** The name Alpine clients give the RSA key (`/etc/apk/keys/<name>.rsa.pub`),
 *  from its certificate fingerprint, as the server signs with it. */
export function alpineKeyName(fingerprint: string): string {
  return `forgeshelf-${fingerprint.slice(0, 8)}`;
}
