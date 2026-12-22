# Package clients

How to install packages from Forgeshelf with apt, dnf and F-Droid. The Repositories page of the web interface generates these commands for each repository, with the right address, channel and access: copy them from there when you can.

The examples use `https://packages.example.org`. Replace it with your server's address.

## Channels, shelves and environments

Each format has a **default shelf** that gathers every public source publishing that format (private sources are only in the shelves that list them). It has two **channels**:

- `stable`: releases;
- `prerelease`: releases, plus the prereleases of the sources that accept them.

| Format | Stable | Prereleases | An environment named `prod` |
|---|---|---|---|
| APT | suite `stable` of `/apt` | suite `prerelease` | suite `prod` |
| RPM | `/rpm/stable` | `/rpm/prerelease` | `/rpm/prod` |
| F-Droid | `/fdroid/repo` | `/fdroid/prerelease/repo` | `/fdroid/prod/repo` |

Each public source also has **a repository of its own**, holding only its packages: `/gh/{owner}/{repo}/apt` (suites `stable`, `prerelease`), `/gh/{owner}/{repo}/rpm/stable`, `/gh/{owner}/{repo}/fdroid/repo`. Its address is on the source page.

An **environment** keeps serving the state it was promoted to until an administrator promotes it again, or rolls it back. Point production machines at an environment, and test machines at a channel.

## APT (Debian, Ubuntu)

```bash
sudo install -d -m 0755 /etc/apt/keyrings
curl -fsSL https://packages.example.org/apt/public.key | sudo tee /etc/apt/keyrings/forgeshelf.asc > /dev/null
sudo tee /etc/apt/sources.list.d/forgeshelf.sources > /dev/null <<'EOF'
Types: deb
URIs: https://packages.example.org/apt
Suites: stable
Components: main
Signed-By: /etc/apt/keyrings/forgeshelf.asc
EOF
sudo apt update
sudo apt install gh
```

Check the key you downloaded against the fingerprint on the Repositories page:

```bash
gpg --show-keys /etc/apt/keyrings/forgeshelf.asc
```

The older one-line format works too:

```text
deb [signed-by=/etc/apt/keyrings/forgeshelf.asc] https://packages.example.org/apt stable main
```

### With a read token (private repository)

apt reads credentials from `/etc/apt/auth.conf.d/`. The user name is ignored; the token is the password.

```bash
sudo tee /etc/apt/auth.conf.d/forgeshelf.conf > /dev/null <<'EOF'
machine packages.example.org
login token
password fsr_…
EOF
sudo chmod 600 /etc/apt/auth.conf.d/forgeshelf.conf
```

Over plain HTTP, apt sends these credentials only when the `machine` line names the scheme: `machine http://packages.example.org`.

## dnf (Fedora, RHEL, Rocky, Alma)

```bash
sudo tee /etc/yum.repos.d/forgeshelf.repo > /dev/null <<'EOF'
[forgeshelf]
name=Forgeshelf (stable)
baseurl=https://packages.example.org/rpm/stable
enabled=1
repo_gpgcheck=1
gpgcheck=0
gpgkey=https://packages.example.org/rpm/public.key
EOF
sudo dnf makecache
sudo dnf install gh
```

Forgeshelf signs the repository metadata (`repomd.xml`), which lists every package with its SHA-256. It does not sign the packages themselves: it serves them as the projects published them. Hence `repo_gpgcheck=1` and `gpgcheck=0`.

### With a read token

Add the credentials to the `.repo` file, and make it readable by root only:

```ini
username=token
password=fsr_…
```

```bash
sudo chmod 600 /etc/yum.repos.d/forgeshelf.repo
```

## F-Droid (Android)

In the F-Droid client, open **Settings → Repositories → Add repository**, then paste the address from the Repositories page, or scan its QR code:

```text
https://packages.example.org/fdroid/repo?fingerprint=AB12…
```

The fingerprint identifies the key signing the index: the client refuses the repository if it does not match, now and at every update. Clients based on the F-Droid index work the same way, such as Droid-ify or Neo Store.

### With a read token

Either add the address with the credentials in it:

```text
https://token:fsr_…@packages.example.org/fdroid/repo?fingerprint=AB12…
```

or add the plain address and enter `token` as user name and the read token as password when the client asks.

## apk (Alpine Linux)

The default Alpine, Arch and AppImage shelves start private: an admin makes them public from the Shelves page, or clients use a read token.

Alpine packages are the `.apk` files named `<name>-<version>-r<N>.apk` (other `.apk` files are Android applications). The index of each architecture is signed with the instance's RSA key, the one signing F-Droid indexes; apk names the key after its fingerprint:

```sh
KEY=forgeshelf-<first 8 hex digits of the F-Droid key fingerprint>
wget -qO /etc/apk/keys/$KEY.rsa.pub https://packages.example.org/alpine/$KEY.rsa.pub
echo 'https://packages.example.org/alpine/stable' >> /etc/apk/repositories
apk update
```

The Repositories page shows this snippet with the right key name. Packages are trusted through the signed index: apk checks each package's control checksum against it, so packages need no signature of their own. `x86_64` and `aarch64` always have an index, empty when no package targets them.

### With a read token

Put the token in the repository URL: `https://token:<TOKEN>@packages.example.org/alpine/stable`.

## pacman (Arch Linux)

`.pkg.tar.zst` and `.pkg.tar.xz` assets make a pacman repository (packages compressed with a window or dictionary over 64 MiB are left out; makepkg's settings stay below). Its database is signed with the instance's OpenPGP key, the one signing apt and rpm metadata; packages are served as published, without signatures of their own:

```sh
curl -fsSL https://packages.example.org/arch/public.key | sudo pacman-key --add -
sudo pacman-key --lsign-key <fingerprint of the signing key>
sudo tee -a /etc/pacman.conf > /dev/null <<'END'

[forgeshelf]
SigLevel = PackageNever DatabaseRequired
Server = https://packages.example.org/arch/stable/$arch
END
sudo pacman -Sy
```

`any` packages are listed under every architecture; `x86_64` and `aarch64` always have a database. With a read token: `Server = https://token:<TOKEN>@packages.example.org/arch/stable/$arch`.

## AppImage

AppImages have no repository protocol. Each channel publishes `index.json`, listing every AppImage with its name, version, architecture and SHA-256, and a stable address for the newest AppImage of each application and architecture:

```sh
curl -fsSL https://packages.example.org/appimage/stable/index.json
curl -fL -o ~/Applications/Tool.AppImage https://packages.example.org/appimage/stable/latest/Tool-x86_64.AppImage
chmod +x ~/Applications/Tool.AppImage
```

Name and version come from the file name (`<Name>-<version>-<arch>.AppImage`), the version from the release tag when the name has none; the architecture from the file's ELF header. With a read token, add `-u token:<TOKEN>` to curl.

## Read tokens

Maintainers create read tokens on the **Read tokens** page (or `POST /api/v1/read-tokens`). A token:

- is shown once, then only its SHA-256 is kept;
- can expire, and can be revoked at any time;
- reads every private shelf of the instance, or only the shelves chosen at its creation;
- stops working when the account that created it is disabled.

Public shelves need no token. The public keys (`/apt/public.key`, `/rpm/public.key`) stay public even for private shelves, because dnf fetches them without credentials.

## Troubleshooting

| Symptom | Cause |
|---|---|
| `503` with `Retry-After` on the metadata | The channel has not been published yet: the packages are still being indexed. |
| `401` | A private shelf, without credentials or with a revoked or expired token. |
| `502` on a package file | The forge no longer has that file, or could not be reached. |
| apt: `NO_PUBKEY` | The key file is missing or not the server's: download `public.key` again and check its fingerprint. |
| F-Droid: the repository is refused | The fingerprint in the address is not the one on the Repositories page. |
| F-Droid: downloads fail | The server's `FORGESHELF_PUBLIC_URL` is unset or wrong: clients download from the address the index announces. |
