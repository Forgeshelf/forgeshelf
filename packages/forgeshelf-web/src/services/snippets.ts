/** Installation snippets of the repositories, ready to paste in a shell. */

export type Channel = 'stable' | 'prerelease';

export interface SnippetTarget {
  /** Root of the shelf for its format, e.g. `https://host/apt` or
   *  `https://host/s/team/rpm`. */
  root: string;
  channel: Channel;
  /** Name of the files written (`forgeshelf`, or `forgeshelf-<slug>`). */
  name: string;
  /** Read token placeholder; null for anonymous access. */
  token: string | null;
}

/** Placeholder shown instead of a secret: tokens are shown only once. */
export const TOKEN_PLACEHOLDER = '<TOKEN>';

/** apt `auth.conf` machine: apt sends credentials over plain http only
 *  when the line names the scheme (apt_auth.conf(5)). */
function aptMachine(root: string): string {
  const url = new URL(root);
  return url.protocol === 'http:' ? `http://${url.host}` : url.host;
}

/** Debian and Ubuntu: deb822 `.sources` file, key in /etc/apt/keyrings. */
export function aptSnippet({ root, channel, name, token }: SnippetTarget): string {
  const keyring = `/etc/apt/keyrings/${name}.asc`;
  const lines = [
    'sudo install -d -m 0755 /etc/apt/keyrings',
    `curl -fsSL ${root}/public.key | sudo tee ${keyring} > /dev/null`,
    `sudo tee /etc/apt/sources.list.d/${name}.sources > /dev/null <<'EOF'`,
    'Types: deb',
    `URIs: ${root}`,
    `Suites: ${channel}`,
    'Components: main',
    `Signed-By: ${keyring}`,
    'EOF',
  ];
  if (token) {
    lines.push(
      `sudo tee /etc/apt/auth.conf.d/${name}.conf > /dev/null <<'EOF'`,
      `machine ${aptMachine(root)}`,
      'login token',
      `password ${token}`,
      'EOF',
      `sudo chmod 600 /etc/apt/auth.conf.d/${name}.conf`
    );
  }
  lines.push('sudo apt update');
  return lines.join('\n');
}

/** Fedora, RHEL and derivatives: a `.repo` file; the metadata is signed,
 *  the packages themselves are not. */
export function rpmSnippet({ root, channel, name, token }: SnippetTarget): string {
  const file = `/etc/yum.repos.d/${name}.repo`;
  const lines = [
    `sudo tee ${file} > /dev/null <<'EOF'`,
    `[${name}]`,
    `name=Forgeshelf (${channel})`,
    `baseurl=${root}/${channel}`,
    'enabled=1',
    'repo_gpgcheck=1',
    'gpgcheck=0',
    `gpgkey=${root}/public.key`,
  ];
  if (token) lines.push('username=token', `password=${token}`);
  lines.push('EOF');
  // The token is a secret: only root may read the file.
  if (token) lines.push(`sudo chmod 600 ${file}`);
  lines.push('sudo dnf makecache');
  return lines.join('\n');
}

/** Alpine: the key in /etc/apk/keys, the repository in /etc/apk/repositories
 *  (with the token in its URL for a private shelf). */
export function alpineSnippet({ root, channel, token }: SnippetTarget, keyName: string): string {
  const url = new URL(`${root}/${channel}`);
  if (token) {
    url.username = 'token';
    url.password = token;
  }
  // URL encodes the placeholder's brackets: keep it readable.
  const repository = url.toString().replace(encodeURIComponent(TOKEN_PLACEHOLDER), TOKEN_PLACEHOLDER);
  return [
    `wget -qO /etc/apk/keys/${keyName}.rsa.pub ${root}/${keyName}.rsa.pub`,
    `echo '${repository}' >> /etc/apk/repositories`,
    'apk update',
  ].join('\n');
}

/** Arch Linux: the instance key trusted by pacman-key, the repository in
 *  pacman.conf; the database is signed, the packages are not. */
export function archSnippet({ root, channel, name, token }: SnippetTarget, fingerprint: string): string {
  const url = new URL(`${root}/${channel}`);
  if (token) {
    url.username = 'token';
    url.password = token;
  }
  const server = url.toString().replace(encodeURIComponent(TOKEN_PLACEHOLDER), TOKEN_PLACEHOLDER);
  return [
    `curl -fsSL ${root}/public.key | sudo pacman-key --add -`,
    `sudo pacman-key --lsign-key ${fingerprint}`,
    "sudo tee -a /etc/pacman.conf > /dev/null <<'EOF'",
    '',
    `[${name}]`,
    'SigLevel = PackageNever DatabaseRequired',
    `Server = ${server}/$arch`,
    'EOF',
    'sudo pacman -Sy',
  ].join('\n');
}

/** AppImages: the channel's index, and the stable address of the newest
 *  AppImage of an application (`latest/<name>-<arch>.AppImage`). */
export function appimageSnippet({ root, channel, token }: SnippetTarget): string {
  const auth = token ? ` -u token:${token}` : '';
  return [
    `curl -fsSL${auth} ${root}/${channel}/index.json`,
    '# The newest version of an application, by name and architecture:',
    `curl -fL${auth} -o ~/Applications/<Name>.AppImage ${root}/${channel}/latest/<Name>-x86_64.AppImage`,
    'chmod +x ~/Applications/<Name>.AppImage',
  ].join('\n');
}
