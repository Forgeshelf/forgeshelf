# Reference

How Forgeshelf works, and its HTTP API. Every endpoint lives under `/api/v1` and answers JSON; the package repositories live at the root (`/apt`, `/rpm`, `/fdroid`, `/s/{shelf}/…`). For installing and configuring a server, see [install.md](install.md) and [configuration.md](configuration.md); for package clients, [clients.md](clients.md).

## Trust model

Forgeshelf is meant for personal or internal use, not for public repositories. A client that adds a shelf trusts the whole instance: its administrators, and whoever may add a source or write a recipe, can make every client install and run code as root, since a package's scripts and binaries run with those rights. That was already true of any `.deb` or `.rpm` a watched project publishes. The checks Forgeshelf makes (published digests, declarative recipes, paths and names limited to the package's own) prevent mistakes; they do not protect clients from a malicious administrator or maintainer. Never add the repositories of an instance whose administrators you do not know and trust.

## Authentication

Authentication: `POST /api/v1/auth/login` with `{"username","password"}` opens a session: a JWT in the `forgeshelf_session` cookie (httpOnly, `SameSite=Strict`, scoped to `/api`, `Secure` when `FORGESHELF_PUBLIC_URL` is `https://` or the request came over HTTPS), never readable by scripts; the body gives its expiry and the user. Requests that change data with that cookie must carry the `X-Forgeshelf-Csrf` header (any value), which a cross-site page cannot add. `POST /api/v1/auth/logout` clears the cookie; `GET /api/v1/auth/me` returns the signed-in user with their effective `permissions` (highest level on the instance, and per shelf and source), so clients show only the actions they may take. API clients may send the JWT as `Authorization: Bearer <jwt>` instead, or an [API token](#api-tokens). Sign-in is throttled per client address over 15 minutes, and answers `429` with `Retry-After` before checking any password: after 20 failed attempts from an address, or 5 on one account from it. An IPv6 client counts as its /64 network, and its /48 network also counts (50 failed attempts in all, 5 on one account). Failures from other addresses never lock an account out of an address that signed in to it in the last 30 days (the latest 8 per account); otherwise, once an account has 5 failures from all addresses, an address that failed on it waits, and past 20 only those known addresses may try. An attempt counts as failed until its password is accepted, so concurrent attempts do not slip past these limits; one that the directory or the database could not answer does not count. Local and directory (LDAP) accounts are throttled alike; for the directory, the entry found is limited as an account too, whatever name (`uid`, email…) reached it, before its password is tried. An administrator lets an account's owner back in with `POST /api/v1/users/{id}/unlock` (**Clear failed sign-ins** in the user's dialog), which forgets the failures on the account, and for an LDAP account on its directory entry and the other names lately typed to reach it (its email, say), from every address. The counters live in the server's memory: a restart clears them too. A user name longer than 256 bytes gets the wrong-credentials answer without being counted. Permissions are checked with [casbin](https://casbin.org) (`crates/shelf-http/casbin/model.conf`).

## Users and permissions

Users: administrators manage accounts from the Users page or the API. `GET`/`POST /api/v1/users` list and create accounts (password of at least 8 characters, role `admin` or `user`). `PUT /api/v1/users/{id}` changes the display name, role, password and disabled state; a disabled user can no longer sign in, and their read tokens stop working. Administrators cannot demote or disable themselves, and the last active administrator stays. `POST /api/v1/users/{id}/unlock` forgets the account's failed sign-ins (see above). `PUT /api/v1/users/{id}/grants` replaces the user's grants: `read`, `maintain` or `admin` on the whole instance, a shelf or a source. A level includes the ones below it, and changes apply at once.

`GET /api/v1/auth/providers` (public) lists the sign-in buttons and `localLogin` (`all` or `admins`); `GET /api/v1/auth/session` returns the current session as the login endpoint does.

Accounts can also come from an identity provider (see [external-auth.md](external-auth.md)). Such an account is linked to the provider's stable subject, has no password, and cannot sign in locally. `GET /api/v1/users` shows `provider` and `hasPassword`. Grants carry an origin: those given by hand are `local`, and `PUT /api/v1/users/{id}/grants` replaces only these. Grants from a provider follow its group rules:

- `GET`, `POST /api/v1/group-rules` and `DELETE /api/v1/group-rules/{id}` (administrators) list, add and remove rules. A rule names a provider (`oidc`, `github` or `ldap`) and a group as the provider sends it, and gives either the `admin` role (`{"role": "admin"}`) or a grant (`{"object": "shelf", "id": "…", "level": "maintain"}`).
- At each sign-in through a provider, the account gets `admin` when one of its groups gives it, else `user`, and its grants from that provider are replaced by those of the rules. Grants given by hand stay.
- `PUT /api/v1/users/{id}/identity` with `{"provider": "oidc", "subject": "…"}` (or `github`, `ldap`) links an existing account to an external identity (the OpenID Connect `sub`, never the email); `DELETE` unlinks it, which is refused for an account without password. When creation at first sign-in is off, the server log names the subject of each refused sign-in, ready to link.
- Accounts linked to a provider get shorter sessions (`FORGESHELF_EXTERNAL_SESSION_HOURS`), and their read tokens must expire within `FORGESHELF_EXTERNAL_TOKEN_MAX_DAYS` (`/api/v1/auth/me` shows the limit as `tokenMaxDays`). Disabling an account on the Users page ends its sessions and tokens at once.
- LDAP accounts sign in with `POST /api/v1/auth/login`; `providers` lists the directory as `directory`. `POST /api/v1/auth/ldap/check` (administrators) runs the daily check now and answers `{"checked": n, "disabled": ["user", …]}`.
- `PUT /api/v1/users/{id}` with `"rolePinned": true` fixes the role by hand: sign-ins leave it alone. The last active administrator never loses the role through rules.

## Sources and releases

Sources: `GET`/`POST /api/v1/sources` and `GET`/`PUT`/`DELETE /api/v1/sources/{id}` manage the watched repositories and their selection rules (formats, architectures, include/exclude regexes, number of releases kept, prereleases, polling interval). Reading needs `read` on the instance or the source, writing needs `maintain`; administrators pass every check. A new source is polled right away; `POST /api/v1/sources/{id}/poll` queues a poll on demand. To help add a source, `GET /api/v1/forge/repositories?q=` searches GitHub repositories (`name`, or `owner/name` within one owner; suggested as you type) and `GET /api/v1/forge/preview?owner=&repo=` lists the assets of the latest release with their detected format, flagging packages without a published SHA-256, which are never served. Both need `maintain` on the instance. Polls send the last ETag (an unchanged repository costs no GitHub quota) and stop before the quota runs out, until it resets.

Each poll stores the published releases (drafts excluded) and their **package assets**: `.deb`, `.rpm` (not `.src.rpm`) and `.apk` files with a SHA-256 published by the forge (GitHub publishes it for assets uploaded since June 2025). An asset whose name holds a control character, a `/` or a `\`, or starts with a dot, is skipped: GitLab and Forgejo take free text there, which would otherwise reach the indexes. A release deleted upstream, or past the number of kept releases, is removed (unless it holds [built packages](#built-packages)). With a recipe, the assets it matches are kept too, as `raw` assets. `GET /api/v1/sources/{id}/releases` lists them.

A new release of an already synchronized source becomes a `release_published` event (the first import of a source emits none): stored for the activity feed, `GET /api/v1/events?limit=50` (counts over a period: `GET /api/v1/events/summary?days=7`), and broadcast in-process for the upcoming notifications. The source rules (formats, patterns, prereleases) apply when repositories are published, so editing them takes effect without a new download.

## Built packages

Some projects only publish a bare binary, or an archive holding one. A **recipe** on the source tells Forgeshelf how to build a Debian, RPM, Arch Linux or Alpine package from it, with a system user and a service if needed (a systemd unit, an OpenRC script on Alpine). `GET`, `PUT` and `DELETE /api/v1/sources/{id}/recipe` read, set and remove it. Reading needs `read` on the source; writing needs an instance administrator, or `maintain` on the source when the instance sets `FORGESHELF_RECIPES=maintainers`. A recipe decides what clients install and run as root: whoever writes one is trusted like an administrator (see [Trust model](#trust-model)).

```json
{
  "packageName": "tool",
  "description": "A tool\n\nLonger description.",
  "license": "MIT",
  "homepage": "https://example.org",
  "binaryName": "tool",
  "binaryPath": "tool-*/tool",
  "assets": [
    { "pattern": "linux_amd64\\.tar\\.gz$", "architecture": "amd64" },
    { "pattern": "linux_arm64\\.tar\\.gz$", "architecture": "arm64" },
    { "pattern": "linux_amd64_musl\\.tar\\.gz$", "architecture": "amd64", "formats": ["alpine"] }
  ],
  "depends": ["ca-certificates"],
  "rpmRequires": ["ca-certificates"],
  "user": { "name": "tool", "home": "/var/lib/tool" },
  "service": {
    "arguments": ["serve", "--config", "/etc/tool/config.toml"],
    "environmentFile": "/etc/default/tool",
    "restart": "on-failure",
    "enable": true
  },
  "directories": [{ "path": "/var/log/tool", "mode": "0750" }],
  "files": [
    { "source": "tool-*/LICENSE", "destination": "/usr/share/licenses/tool/LICENSE" },
    { "source": "tool-*/config.toml", "destination": "/etc/tool/config.toml", "mode": "0644", "config": true }
  ]
}
```

- **Assets**: each regex picks the release asset of one Debian architecture. It can be a bare binary, a compressed one (`.gz`, `.xz`, `.zst`) or an archive (`.tar`, `.tar.gz`, `.tar.xz`, `.tar.zst`, `.zip`). Like packages, an asset needs a SHA-256 published by the forge. When several assets match one architecture, nothing is built for it (for that format, with a scoped pattern) and the build task says so. `formats` scopes a pattern to some formats (`deb`, `rpm`, `arch`, `alpine`): it is their input for its architecture, in place of the architecture's pattern for every format, which the other formats keep. A project publishing glibc and musl builds gives Alpine its musl one this way; the unscoped pattern must then not match the musl build too. Each architecture has at most one unscoped pattern, and each format at most one scoped pattern per architecture; a format without a pattern for an architecture is not built for it. Changing an input rebuilds the packages of the formats it serves, and stops publishing those built from the old one.
- **Binary**: in an archive, the one regular file matching `binaryPath` (`*` within a path segment, `**` across segments), or by default the one named like the installed binary. It must be an ELF file or a script. It is installed as `/usr/bin/<binaryName>` (the package name by default).
- **Package**: version from the tag (`v1.2.3` gives `1.2.3-1`, `1.2.3-rc1` gives `1.2.3~rc1-1`). The package revision is the recipe revision: every change of the recipe raises it, and the kept releases are built again; until a new package is built, the previous one stays published, so a recipe that no longer builds loses nothing; a package for an asset, architecture or format the new recipe no longer maps is withdrawn at once, and removing the recipe withdraws them all. A recipe removed then set again carries on after the last revision built, so a version never comes back with other bytes. `Maintainer` defaults to Forgeshelf. With `license`, the package ships `/usr/share/doc/<name>/copyright`.
- **Relations**: `depends` and `conflicts` use Debian names and syntax; `rpmRequires` and `rpmConflicts`, `archDepends` and `archConflicts`, `alpineDepends` and `alpineConflicts` take the names of those distributions, `name` or `name >= version`.
- **System user**: `user` creates a system user and its group with `systemd-sysusers`, from `/usr/lib/sysusers.d/<package>.conf`. Its name is the package's own (the package name, or starting with it and `-` or `_`), never a reserved one; installing stops if a group of that name already exists without its user, since the service would take its rights. Its `home` is `/` (the default), `/nonexistent`, or below `/var/lib/<package>` (or the user's name), created then. Installing also stops if a user of that name exists without its group. pacman does not stop on a failed install script: on Arch Linux these two checks only print an error.
- **Directories**: `directories` are created with `systemd-tmpfiles`, owned by the system user (root without one; below `/etc`, by root with the user's group, so the service reads its configuration but cannot swap it), mode `0750` by default and never writable by others. Each is the package's own: `/var/lib/<package>`, `/var/log/<package>`, `/var/cache/<package>`, `/run/<package>` or `/etc/<package>` (or the user's name), or below; tmpfiles would otherwise take over an existing system directory at every boot.
- **Service**: `service` needs a `user`: it never runs as root; its package name has no `+`, which systemd refuses in unit names. It installs `/usr/lib/systemd/system/<package>.service`, running `/usr/bin/<binaryName>` with `arguments` (quoted, `%` and `$` escaped: systemd expands nothing), as the system user, with `EnvironmentFile=-` (`/etc/default/<package>` or below `/etc/<package>`) and `WorkingDirectory` (one of the directories the package creates, or the user's home) if set, and `restart` (`no`, `on-failure` by default, `always`). It is hardened: no capabilities, `ProtectSystem=strict`, `NoNewPrivileges`, private `/tmp` and devices, protected kernel, clock and hostname, `SystemCallFilter=@system-service` (a refused call fails with `EPERM`), native system calls only (an `i386` package on an `amd64` host cannot run as a service), Unix, IP and netlink sockets only; the created directories outside `/etc` are writable. `enable` enables it the first time the package brings it (a first install, or an upgrade adding the service), even in an image being built, and starts it when systemd runs (off by default); later upgrades keep the administrator's choice and, with `restartOnUpgrade` (on by default), restart it. A Debian package removed while its service was enabled enables it again when installed again, or when the removal fails. When a recipe drops its service, the next upgrade stops and disables the one installed before.
- **Files**: `files` takes more files from the archive (`source`, as `binaryPath`), owned by root, mode `0644` by default and never writable by others. They go where only this package looks: inside `/etc/<package>/`, `/usr/share/<package>/`, `/usr/lib/<package>/`, `/usr/share/doc/<package>/` or `/usr/share/licenses/<package>/`, at `/etc/default/<package>`, or as the man page or bash, zsh or fish completion of the binary or package name (`tool.1`, `_tool`, `tool.fish`); at most 64 MiB each; never where the system reads instructions (cron, sudo, systemd, udev, PAM…). Below `/etc` nothing is executable, and every file is configuration (`conffiles`, `%config(noreplace)`): upgrades keep the administrator's changes. A service user reads a configuration file only if its mode lets everyone read it.
- **No free-form scripts**: a package script runs as root on every client, so recipes are declarative and an unknown field is refused. The scripts are generated from the fields above: create the user and the directories, reload systemd, enable or restart the service, and disable it on removal; without systemd running (a container), the service is enabled but not started. Without `systemd-sysusers` or `systemd-tmpfiles` (a system without systemd), the user and the directories are not created. Package and user names cannot be reserved ones (system accounts and groups such as `docker`, `shadow` or `systemd-journal`, `*.d` directories, `ld.so…`, `forgeshelf`…; `systemd-exporter` is fine): the paths a recipe may use are those named after its package.

A recipe builds a Debian package when the source publishes the `deb` format and an RPM package (gzip payload, architecture from the Debian one: `amd64` gives `x86_64`, `arm64` gives `aarch64`…) when it publishes `rpm`, both from one download. They are built when the release is detected, not on the first request: the build task downloads the asset, checks its SHA-256, extracts the binary and writes the package, reproducibly (sorted entries, owned by root, dated like the release). The package is **stored, not cached**: the janitor never evicts it, and it is served from the store. It is then indexed and published like any other package, whatever the source's name patterns. A build round makes at most 4 packages and starts none after 5 minutes, each download and packaging within 15 minutes (a round of slow builds may thus hold indexing for up to an hour), so the other sources keep being indexed and published; the rest waits for the next rounds. An archive may hold at most 100,000 entries (a zip's central directory at most 64 MiB) and decompress to at most 2 GiB, and the binary to at most 1 GiB. A failed build is tried again after an hour, or as soon as the asset gets new bytes: a package is tied to the SHA-256 of the asset it comes from, so an asset uploaded again with other content is built again and the older package stops being published. Two tags giving the same version (`v1.0` and `1.0`) would publish two packages under one name: only the newest release is built, and the task says so. In `GET /api/v1/sources/{id}/releases`, built packages carry `"built": true` and the assets they come from the `raw` format.

It also builds an **Arch Linux** package (`.pkg.tar.zst`, zstd, with `.PKGINFO`, `.MTREE` and an `.INSTALL` script; pacman's own hooks create the user and directories) when the source publishes `arch`, and an **Alpine** package (`.apk`, apk-tools v2 format, per-file checksums, trusted through the signed index) when it publishes `alpine`. Alpine has no systemd: there, the package's scripts create the system user and its group (`addgroup -S`, `adduser -S`, after the same checks; apk installs a package whose script failed all the same, so then nothing is set up) and the directories, and the service is an OpenRC script, `/etc/init.d/<package>`, run as the user (by `supervise-daemon`, which restarts it whenever it stops, an exit 0 included, unless `restart` is `no`), added to the `default` runlevel when `enable` is set, restarted on upgrade, stopped and taken out of every runlevel on removal. Its `environmentFile` (a regular file, not a link) is read as `KEY=value` lines and given to the service alone, never run. A directory is set up only when every parent is root's and writable by no one else: one below a directory the user owns (`/var/lib/<package>/cache` under the user's home) is left out, for the service to make itself. Directories below `/run`, emptied at boot, are made again when the service starts. OpenRC gives the service none of the systemd unit's sandboxing. Alpine uses musl: most release binaries, linked with glibc, install there but do not run; build Alpine packages from a static or musl binary, with a pattern scoped to `alpine` (see **Assets**) when the project publishes both. Versions follow each format's rules and keep the Debian order: a pre-release is glued to the release for Arch and becomes an `_alpha`, `_beta`, `_pre` or `_rc` suffix for Alpine (`1.2.3-rc.2` gives `1.2.3rc.2-1` and `1.2.3_rc2-r1`, before `1.2.3`), a post-release (`+build5`, `.post7`) follows it (`1.2.3.0build5`, `1.2.3_p5`). Alpine keeps only the first number of a suffix. Every package is reproducible: the same inputs give the same bytes.

**Upstream checks**, before packaging, with `verify`:

```json
"verify": { "checksums": "^SHA256SUMS$", "minisignKey": "RW…", "cosignKey": "-----BEGIN PUBLIC KEY-----\n…" }
"verify": { "checksums": "{asset}.sha256", "attestation": { "workflow": ".github/workflows/release.yml", "ref": "refs/tags/{tag}" } }
```

- `checksums`: a regex naming the release's checksum file; it must list the input (GNU `sha256sum` or BSD lines) with the SHA-256 the forge publishes. When each asset has its own checksum file, a file name with `{asset}` standing for the input's name instead (`{asset}.sha256sum`, `{asset}.sha256`), or `{stem}` for the name without its archive extension (`{stem}.sha256sum` names `tool.sha256sum` for `tool.tar.gz`): that file may also hold the bare hash (or name the file `-`, as `sha256sum < file` writes), or list only the binary inside the input (a build path like `target/release/tool`, its name matching the last segment of `binaryPath`, or else the installed binary's), whose SHA-256 is then checked once extracted; the recipe may then take no other file from the input, which nothing would vouch for.
- `minisignKey`: the project's minisign public key; the signed file must come with `<file>.minisig` (both kinds of minisign signatures, the trusted comment included). When the trusted comment names a file (`file:<name>`, minisign's default), it must be the signed file's name: a project that signs a file then uploads it under another name fails the check.
- `cosignKey`: the project's cosign public key (PEM, ECDSA P-256); the signed file must come with `<file>.sig`, as `cosign sign-blob --output-signature` writes it.
- `sigstore`: a keyless cosign signature (Sigstore), `{ "bundle": "{asset}.sigstore.json", "identity": "…", "issuer": "…" }`. `bundle` names the release asset holding the bundle `cosign sign-blob --bundle` writes, `{asset}` (or `{stem}`) standing for the signed file's name. `identity` is required and matched exactly: the subject of the signing certificate, a URI (`https://github.com/owner/repo/.github/workflows/release.yml@refs/tags/{tag}` for a GitHub Actions workflow run on the release's tag) or an email address; `{tag}`, at most once and the only placeholder, stands for the release's tag at each build. `issuer` is the OIDC issuer of that identity, GitHub Actions' (`https://token.actions.githubusercontent.com`) by default, and required with an email (`https://accounts.google.com`…). The bundle must hold a signature of the file (not an attestation), by a Fulcio certificate for that identity and issuer, logged in Rekor.
- `attestation`: a GitHub artifact attestation (`actions/attest-build-provenance`), `{ "repository": "owner/repo", "workflow": ".github/workflows/release.yml", "ref": "refs/tags/{tag}" }`. `workflow` is required: without it, any workflow of the repository, on any branch anyone able to push one can create, could attest a malicious file. `repository` and `ref` are optional. Forgeshelf asks the GitHub attestations API for the input's SHA-256 (then the checksum file's, for projects that attest that instead), and accepts the build if one of the attestations verifies: SLSA v1 build provenance (`https://slsa.dev/provenance/v1`) naming the file among its subjects, signed by a GitHub Actions certificate of `workflow` in `repository` (the source's own by default; the certificate's source repository and the provenance must name it too), run on `ref` when it is set. `ref` is exact and may hold `{tag}`, the release's tag (`refs/tags/{tag}`). Only a tag ref ties the attestation to this release; a branch ref (`refs/heads/main`, as many projects attest from a branch) ties it only to that branch, any run of the workflow there included, and without `ref` the workflow may have run on any branch or tag. There is no default, since a tag would refuse every project that releases from a branch. Only for GitHub sources.

Keys are checked when the recipe is saved, and so is the forge of a source with `attestation`.

Keyless checks (`sigstore`, `attestation`) are verified in Rust (the `sigstore-verify` crate) against Sigstore's public-good trust root: the Fulcio certificate chain and its validity at the time Rekor logged the signature, the certificate transparency timestamp, and the Rekor inclusion proof and signed entry. The trust root embedded in the build is refreshed with TUF at startup and every day (`FORGESHELF_SIGSTORE_TUF`, see [Configuration](configuration.md)); when the TUF repository cannot be reached, its verified cache, else the current root, is used. Attestations GitHub makes itself (immutable releases, `initiator: github`) are signed by its private Sigstore instance, which is not trusted: they are ignored. Attestations cost a request to the GitHub API per input built (one more when the project attests its checksum file instead), with `FORGESHELF_GITHUB_TOKEN` when set (the API also answers without one, within the 60 requests per hour); the first page of the answer (up to 100 attestations, at most 4 MiB) is read, and of the workflows' attestations in it (GitHub's own left out), the first 10 are fetched and verified; bundles GitHub offloads to `bundle_url` are fetched without the token, at most 4 MiB each.

The signed file is the checksum file when there is one, the input otherwise. The release must hold exactly one checksum file, or the input's own (signature files and Sigstore bundles never count as one), and the signature or bundle; any missing file, or one over 1 MiB, fails the check. These files are kept from the release like the inputs, and never packaged, on every forge: Forgejo and Gitea give no digest for them, and the signature vouches for them. A check that fails is a failed build, with the reason.

A signature proves the upstream key signed these bytes, not that they belong to this release: someone able to upload assets but without the key could attach an older signed release's files under the new names. A checksum file listing the versioned input names, or a minisign trusted comment naming the versioned file (its default), rules that out; a bare hash, a binary's build path, a cosign signature or an attestation does not, for another version or another architecture of the same project. A keyless identity with the release's tag (`…@refs/tags/{tag}`, or `refs/tags/{tag}` in an attestation) does, when the project signs from its tags.

On Forgejo, Gitea and GitLab, an input's digest comes from the release's checksum files: an input's own file listing only its binary, or a `{stem}` file holding a bare hash, gives the input none, and nothing is built from it.

**Shared recipes**: the editor exports a recipe as YAML and imports one, with the same keys as the API, to reuse it on another instance.

The source's **number of kept releases** bounds the storage. A built package is deleted once its release is outside that window, or built from an older recipe, or its recipe is gone, **and** no kept snapshot (or environment version) lists it any more, so rollbacks keep working. A release gone from the forge stays hidden until then. A disabled source keeps its built packages, so enabling it again downloads nothing; deleting a source deletes them.

The source page has a **Package recipe** section: the recipe and its warnings, an editor for every field with a **preview** of what will be built (files and where they come from, the generated unit, `sysusers.d` and `tmpfiles.d` files, the Debian control file, the RPM metadata and every package script), and the **builds**: per kept release, architecture and format, built (the package), failed (the error and when it is tried again), pending or skipped (why), with **Build again**. The API behind it:

- `POST /api/v1/sources/{id}/recipe/preview` with a recipe: the recipe as it would be stored, the tag the versions would come from, the preview and the warnings, without saving anything (`read` on the source; `400` with the reason for an invalid recipe).
- `GET /api/v1/sources/{id}/recipe` also says whether the caller may change it (`editable`) and lists its **warnings**, as codes the interface translates: `distributionPackage` (Debian, Ubuntu or Fedora ship a package of that name: installing this one replaces theirs, and an upgrade of theirs may replace it back) and `otherSources` (other sources publish that name: those the caller may read are named, the others only counted). `PUT` answers the same. `GET /api/v1/sources/{id}/recipe/access` says `editable` before there is a recipe. Both need `read` on the source. The distribution names come from `crates/shelf-core/src/distro_packages.txt`, regenerated with `task distro:packages`.
- `GET /api/v1/sources/{id}/builds` (`read` on the source) lists the build states; a skipped one carries a reason code (`sourceDisabled`, `noFormat`, `versionAgain`, `architectureNotKept`, `noAsset`, `severalAssets`, `noRpmArchitecture`, `noArchArchitecture`, `noAlpineArchitecture`). `format` is null for a state of the whole release or architecture, set for a single format's. `POST /api/v1/sources/{id}/builds/retry` (`maintain` on the source) forgets the failures (and the reports of skipped packages, which come again if still true) and builds again at once; it answers how many failed builds it retries. Both answer `503` on a server that builds nothing (none today: the builder always runs, polling or not).

Built packages are not signed one by one, like the other packages of a shelf: clients trust them through the signed repository metadata, which lists their SHA-256 (`repo_gpgcheck=1` for dnf, the signed `InRelease` for apt).

### Recipe catalog

Forgeshelf ships tested recipes for projects that only publish binaries: `recipes/<owner>/<repo>.yaml` in the repository, built into the interface (nothing is fetched at run time). When adding a source, **From the catalog** fills the repository, formats, architectures and kept releases, and shows the recipe that will be set with it, which stays editable from the source page. Whoever adds it is its author as much as for any recipe (see [Trust model](#trust-model)): read it before saving. The catalog is offered to instance administrators (with `FORGESHELF_RECIPES=maintainers`, maintainers write recipes from the source page). The recipe is copied onto the source: a later Forgeshelf version with a fixed catalog entry changes no existing source; import the new one by hand.

An entry holds a `summary` (one line for the list), `source` (`formats`, `architectures`, `keepReleases`: what the source needs) and `recipe` (the keys of the API and of the YAML import). The catalog favours static builds (Go, or Rust with musl), which run on every distribution, Alpine included, and always checks the upstream project's checksums (see **Upstream checks**). Each package is named `<project>-bin` and conflicts with the distributions' own package of the project.

To contribute one:

1. Add `recipes/<owner>/<repo>.yaml`, with the project's real asset names and checksum files.
2. `task test:web` and `task test:e2e` check that it parses and that the server accepts it.
3. `task test:catalog` builds every catalog recipe from the real latest releases, for every format and architecture of its entry, upstream checks included, and installs the amd64 packages with apt (Debian 13) and apk (Alpine): each binary must run. CI runs it every night, so a project renaming its assets is noticed.

## Package headers

After each poll, the **headers of new packages are indexed**: read by HTTP `Range` requests through the GitHub download redirect (usually a single request of 64 KiB, never the whole package), parsed in Rust (`.deb` control file, `.rpm` header) and stored once per `{format}/v{parser version}/{sha256}` and source: each source's packages are read from its own files, whatever other source has the same digest. A file that is not a valid package is not retried, nor one whose name, version or architecture holds characters its format does not allow (they become paths in the repository), nor a `.deb` control file repeating a field; a network error is retried with a growing delay (up to 6 hours). Each package of `GET /api/v1/sources/{id}/releases` carries its `index` state: `pending`, `indexed` (name, version, architecture), `failed` (error, next retry) or `unsupported` (a package format without a parser).

### Android packages

Android packages (`.apk`) are read from their end: the ZIP central directory, the APK Signing Block (the SHA-256 of the signer certificate, as F-Droid shows it) and the binary `AndroidManifest.xml` (application id, version code and name, SDK levels, permissions), plus the ABIs of the native libraries. That takes a few requests of a few kilobytes, whatever the size of the APK. Parsing a manifest or a resource table decodes at most 16 MiB of strings and follows elements 256 levels deep at most: a crafted file beyond that is invalid.

The **launcher icon** is hashed when the APK is indexed (the F-Droid index lists its SHA-256 and size), and extracted again on its first request: the highest density PNG or WebP that `resources.arsc` lists for the manifest's icon, since adaptive XML icons cannot be shown as they are. It is then kept in the binary cache storage, per source, and so is the fact that an APK has no bitmap icon. `GET /api/v1/assets/{sha256}/icon` serves it, with `read` on the instance; the source page shows it next to each indexed APK.

## Signing

Repository metadata is **signed with OpenPGP** in Rust (no `gpg` binary): one key per instance, imported from `FORGESHELF_SIGNING_KEY_FILE` or generated (Ed25519) and kept in the database. Clients import the public key from `/apt/public.key` or `/rpm/public.key`; `GET /api/v1/signing-key` gives its fingerprint, algorithm and creation date.

`entry.jar` and `index-v1.jar` carry these JSON files with a v1 JAR signature, made by a separate instance key: RSA 3072 with a self-signed certificate. It is generated at the first start, and stored like the OpenPGP key, protected by `FORGESHELF_SIGNING_KEY_PASSPHRASE` when set. F-Droid clients pin the SHA-256 of that certificate: the Repositories page shows it, and so does `GET /api/v1/signing-key` under `fdroid`.

A shelf can also **sign with a key of its own** instead of the instance's: OpenPGP for apt and rpm, RSA with a self-signed certificate for F-Droid.

- **Switching**: shelf administrators use `POST /api/v1/shelves/{id}/signing-key` to generate the key, and `DELETE` to go back to the instance key. The Repositories page does the same.
- **Publishing**: the shelf's channels are published again right away, and its `public.key` and F-Droid fingerprint change. Its clients must import the new key before their next update. Its environments switch at their next promotion.
- **Storage**: the key is stored like the instance keys, protected by `FORGESHELF_SIGNING_KEY_PASSPHRASE`.
- **Where to find it**: `GET /api/v1/shelves` gives its fingerprint under `ownKey`.

## Shelves, channels and snapshots

Instance administrators create more shelves with `POST /api/v1/shelves`, and delete them with `DELETE /api/v1/shelves/{id}`; the Repositories page does both.

- **At creation**: a format (`apt`, `rpm`, `fdroid`), a slug (not starting with `gh-`, kept for the repositories of the sources), a name, a visibility, and either every source of the format (`autoInclude`) or a list of chosen sources (`sourceIds`).
- **Editing**: shelf administrators change the name, visibility and sources with `PUT /api/v1/shelves/{id}`. They add only sources they can read, and include every source of the format only with read on the instance. The format and the slug never change, since clients' addresses contain them.
- **Serving**: a new shelf is published at once, under `/s/{slug}/{format}/…`.
- **Deleting**: it removes the shelf's snapshots, environments and grants. The `default` shelves cannot be deleted, because they serve `/apt`, `/rpm` and `/fdroid`.

Each enabled source also gets **a repository of its own**, for each format it publishes, at `/gh/{owner}/{repo}/apt`, `/gh/{owner}/{repo}/rpm/stable` and `/gh/{owner}/{repo}/fdroid/repo`:

- **Lifecycle**: it is created at the next publication round, takes the visibility of the default shelf of its format, and goes with the source, with one of its formats, or when the source is disabled. Its slug, `gh-<owner>-<repo>-<hash>` (shelves created by earlier versions keep their `gh-<owner>-<repo>`), also serves it under `/s/{slug}/`; one that cannot be created is logged and tried again at the next round, without holding up the other shelves.
- **Editing**: only its visibility can change.
- **Switch**: `FORGESHELF_SOURCE_SHELVES=0` turns these repositories off and deletes them.
- **Where to find them**: the source page shows their addresses, and `GET /api/v1/shelves` marks them with `sourceId`.

**Shelves** are the repositories clients see: one `default` shelf per format (APT, RPM, F-Droid) gathers every enabled source that ticked the format, with two channels: `stable` (releases) and `prerelease` (adding the prereleases of the sources that accept them). Each source's rules apply there: kept releases, include/exclude patterns, architectures (matched across Debian and RPM names). After each indexing round, every channel whose content changed is **published as an immutable snapshot**: metadata generated in Rust (`Packages`, `Release`, `InRelease`; `repomd.xml` and its hash-named `primary`, `filelists`, `other`), stored as content-addressed blobs, and switched to in a single transaction. A channel still waiting for package headers keeps serving its previous snapshot: an index is never partial. `GET /api/v1/shelves` lists the shelves with their sources and, per channel, the packages selected, pending or invalid, and the snapshot currently served.

Clients use the **repositories** of the `default` shelves, or of any shelf under `/s/{shelf}/`:

| Format | Address | Client configuration |
|---|---|---|
| APT | `/apt` (suites `stable`, `prerelease`; component `main`) | `deb [signed-by=/etc/apt/keyrings/forgeshelf.asc] https://<host>/apt stable main` |
| RPM | `/rpm/stable`, `/rpm/prerelease` | `baseurl=https://<host>/rpm/stable`, `repo_gpgcheck=1`, `gpgcheck=0`, `gpgkey=https://<host>/rpm/public.key` |
| F-Droid | `/fdroid/repo`, `/fdroid/prerelease/repo` | Add `https://<host>/fdroid/repo?fingerprint=<F-Droid fingerprint>` in the F-Droid client; APKs are served from `pool/`, icons from `icons/` |

Metadata is served from the current snapshot (`InRelease`, `repomd.xml`: one-minute client cache); content-addressed files (`by-hash`, `repodata/<sha256>-…`) are immutable and stay reachable after a republication. A channel not published yet answers `503` with `Retry-After`.

### F-Droid index

The F-Droid shelf publishes an **F-Droid index** for each channel: `index-v2.json` with its `entry.json` for current clients, and `index-v1.json` for older ones. Every version of an application is listed under its application id, with its file in `pool/`, its signer, SDK levels, permissions and native code. The name is the manifest label, or else the repository name. The application page links to the source repository, and the icon is that of its newest APK, with the SHA-256 and size that current F-Droid clients check. After an upgrade from a version without icon hashes, every APK is parsed again (a few ranged reads each).

## Binary cache

Package files (`pool/…`) come from the **lazy binary cache**: the first request downloads the file from the forge once per origin, even when many clients ask at the same time (a client leaving never stops the download for the others), and streams it while it is stored; the file is served from the cache only after its size and SHA-256 matched, so a partial or corrupt download is never kept (the client gets an error, the next request downloads again). A store that does not take a write, or the end of a file, within a minute only stops the caching: the client still gets the file, though it may wait that minute for its last byte, and a partial blob is removed in the background without holding the next requests. A store that does not create a new blob within a minute fails the request (`500`). Reading a file already cached is not bounded in time yet. On a miss, a client only follows a download from the same origin (forge and repository) as the file it asked for: another origin's copy of the same digest is downloaded on its own, into its own blob, whether the other download is slow, fails or succeeds, and the first copy verified is the one cached; a response reaching the end of the file keeps its last byte until the check, while a range before the end is sent as soon as its bytes arrive, before the check, and a download whose announced size is not the asset's is refused before any byte is sent (`502`). `X-Cache: HIT|MISS` tells which. Package files answer `HEAD` without downloading, single byte ranges (`Range`, `If-Range`, `206`/`416`), and `If-None-Match` against their `ETag` (the SHA-256); `Last-Modified` is the date the file entered the cache. A file gone from the forge answers `502`.

An hourly **janitor** keeps the cache within `FORGESHELF_CACHE_MAX_SIZE` and `FORGESHELF_CACHE_MAX_IDLE_DAYS` (an evicted file is downloaded again on its next request), deletes the package blobs of downloads cut short (by a restart, say) once a day old (this lists the store: on S3 it needs `s3:ListBucket`, and without it the step is skipped with a warning; every process sharing the store must share the database too, or each would delete the others' downloads), and keeps the last 20 snapshots of each shelf channel, deleting older ones with the metadata files no remaining snapshot lists. It then deletes the [built packages](#built-packages) nothing serves any more.

Cache: `GET /api/v1/cache` reports what the binary cache holds: number of files, total size, the configured limits, downloads in progress, and, since the server started, hits, downloads from the forge, requests that joined a download, and the hit rate. It also lists the 100 most requested packages, with their name, source, size, hits and last request. It needs `read` on the instance and backs the Cache page.

## Private source repositories

**Private repositories** need `FORGESHELF_GITHUB_TOKEN` (read access to their contents): their assets are fetched through the GitHub API with the token, then from the short-lived signed URL GitHub redirects to, without the token; clients are never redirected, neither to the forge nor to a signed URL, since the cache proxies the bytes. The token only fetches assets of the source's own repository: a release of another forge or repository linking to a private GitHub asset gets nothing.

## Environments

**Environments** pin a published state under a name, such as `prod` or `staging`, promoted from a channel:

- **Addresses**: apt clients use the environment's name as suite (`deb … /apt prod main`), dnf uses `/rpm/prod`, and F-Droid uses `/fdroid/prod/repo`.
- **Promotion** pins the current snapshot of the channel. **Rolling back** goes back to the promotion before the one served; each further rollback goes one promotion further back, down to the oldest one kept. Both copy the metadata under the environment's name with a fresh date and new signatures, because clients refuse metadata older than what they have already seen. Package files stay as they are.
- **API**: shelf administrators use `GET`/`POST /api/v1/shelves/{id}/environments`, `POST /api/v1/environments/{id}/promote`, `POST /api/v1/environments/{id}/rollback` and `DELETE /api/v1/environments/{id}`, or the Repositories page. The last 20 versions of each environment are kept.

## Visibility and read tokens

**Visibility**: a shelf is `public` (anonymous clients) or `private`; administrators switch it with `PUT /api/v1/shelves/{id}/visibility` or from the Repositories page.

Private shelves are read with a **read token** as HTTP Basic password (any user name): apt `/etc/apt/auth.conf.d/forgeshelf.conf` (`machine <host> login token password <token>`; apt sends these credentials over plain HTTP only if the line reads `machine http://<host>`), dnf `username=token` and `password=<token>` in the `.repo` file. Tokens are created (`POST /api/v1/read-tokens`, optional expiry, optional `shelfIds` to read only those shelves; the token is shown once and only its SHA-256 is stored), listed with their last use, and revoked (`DELETE /api/v1/read-tokens/{id}`) from the API or the Read tokens page; a token reads every shelf, or only those it was created for (`shelfIds` in the list); `scope` tells which: `all`, `shelves`, or `none` once its shelves were deleted, and stops working when the account that created it is disabled. A token never reads more than its creator does now: when the creator loses access to a shelf (fewer grants, `user` role), the token loses it too, and gets it back if the creator does. Without valid credentials, a private shelf answers `401` with a Basic challenge; its `public.key` stays public, since dnf fetches `gpgkey` without credentials.

The Repositories page also gives **installation commands** for each APT and RPM repository and channel, anonymous or with a read token: a deb822 `.sources` file with the key in `/etc/apt/keyrings`, or a dnf `.repo` file. For F-Droid, it gives the address to add, carrying the fingerprint, as text and as a QR code. With a token, the address carries the credentials and no QR code is shown.

## API tokens

Automation (CI, Ansible, GitOps) calls `/api/v1` with an **API token** instead of signing in: `Authorization: Bearer fsa_…`. The `fsa_` prefix tells it apart from a session JWT sent the same way; it is never put in a cookie, so no CSRF header is needed. Read tokens (`fsr_`, HTTP Basic) stay the credentials of package clients and are not accepted on the API.

- **Format**: `fsa_` followed by 32 random bytes in URL-safe base64. The token is shown once, at creation; only its SHA-256 is stored.
- **Scope**: a token carries a list of grants, `{"object": "instance" | "shelf" | "source", "id": "<uuid>", "level": "read" | "maintain" | "admin"}` (no `id` for the instance). A grant on the instance covers every shelf and source, as for users; a higher level implies the lower ones.
- **Intersection**: at each call, the token may do what its scope allows **and** its creator may do at that moment. A token created by an instance administrator is limited to its scope as well. When the creator loses a grant, the token loses it too, and gets it back if the creator does; when the creator's account is disabled or deleted, the token stops working.
- **No escalation**: creating a token requires a session, never a token, and each grant of its scope must be one its creator holds (`403` otherwise). A token reaches neither token management (API or read tokens), nor accounts, grants, group rules or identities, unless its scope holds `admin` on the instance. Even then it gets no new credential: it cannot create an API or read token, create an account, set a password or link an identity, since each would outlive it or open a session. It can still change roles, grants and group rules, as an administrator would: give that scope sparingly.
- **Lifecycle**: a free name (1 to 100 characters), an optional expiry, `expiresAt` (a date) or `expiresInDays` (counted on the server's clock) (at most 10 years; required and at most `FORGESHELF_EXTERNAL_TOKEN_MAX_DAYS` days for an account from an identity provider), `lastUsedAt` written at most once a minute, and revocation one by one.
- **Errors**: an unknown, revoked or expired token answers `401`. Failures count against the client address (its /64 network for IPv6; 20 within 15 minutes, then `429` with `Retry-After` for wrong tokens), apart from sign-in failures and never against an account: a wrong token locks nobody out, and a valid token always gets through. A token sent in the session cookie is refused.
- **Logs**: changes (sources, shelves, environments, tokens, users, grants, group rules, notifications) name who made them, and the token if any, e.g. `source cli/cli created by admin (token "ci-ansible")`.

API: `GET /api/v1/api-tokens` lists the caller's tokens, every token for an instance administrator, each with `id`, `name`, `scopes`, `createdBy`, `createdAt`, `expiresAt`, `lastUsedAt`, `revokedAt` and `active`, never the token itself. `POST /api/v1/api-tokens` with `{"name", "scopes", "expiresAt" or "expiresInDays"?}` answers `201` with the same fields plus `secret`, the token, this once. `DELETE /api/v1/api-tokens/{id}` revokes it (`204`), by its creator or an instance administrator. The **API tokens** page does the same, offering only the grants the user holds.

```sh
curl -H "Authorization: Bearer fsa_…" https://packages.example.org/api/v1/sources
```

## Tasks

Tasks: polls, package builds, header indexing, publications and the janitor run as **tasks**. `GET /api/v1/tasks` lists the running ones and the recent history, and `GET /api/v1/tasks/{id}` returns one with its log lines. `GET /api/v1/tasks/events` streams every change as server-sent events: a `task` event when a task starts or ends, and a `log` event for each log line. Behind a reverse proxy, the stream must not be buffered; the response says so with `X-Accel-Buffering: no`. Only rounds that did something, or failed, are kept, for 7 days. All of this needs `read` on the instance, and the Tasks page follows it live.

## Notifications

Notifications: every new release is announced to the channels that want it:

- a **webhook**: a JSON `POST`, with `X-Forgeshelf-Event: release.published`, signed as `X-Forgeshelf-Signature: sha256=<HMAC-SHA256 of the body>` when a secret is set;
- an **ntfy** topic, with an optional access token;
- **email** through the configured SMTP server.

A channel can be limited to some sources and to stable releases. Maintainers manage channels with `GET`/`POST /api/v1/notifications` and `PUT`/`DELETE /api/v1/notifications/{id}`, or from the Notifications page. `POST /api/v1/notifications/{id}/test` sends an example release. Secrets are never read back: leave them out of an update to keep them, send `""` to remove them. Each delivery is recorded on its channel (last delivery, last error), and each announcement appears on the Tasks page.

## Health and metrics

`GET /health` answers `{"status":"ok","version":"…","database":"up"}`, or 503 with `"status":"degraded"` when the database does not respond.

Monitoring: the backend serves `GET /metrics` in the Prometheus text format. It covers:

- HTTP requests by route pattern, method and status, with the time spent;
- the binary cache: hits, downloads from the forges, downloads joined or in flight, files and bytes;
- watched and failing sources;
- running and finished tasks by kind and status;
- the packages and the publication time of each shelf channel;
- the version.

`GET /ready` answers `200` once the database and the cache storage respond, `503` otherwise; `GET /health` stays the liveness probe. The web front does not proxy `/metrics` or `/ready`: scrape the `http` service on its internal network (port 8080).

## Forges

- `GET /api/v1/forges` lists the configured forges, GitHub first: `id`, `name`, `kind` (`github`, `forgejo`, `gitlab`) and `webUrl`.
- `POST /api/v1/sources` takes `forge` (a name, GitHub by default); a source keeps its forge.
- `GET /api/v1/forge/repositories` and `/api/v1/forge/preview` take `forge` too.
- Downloads never reach internal addresses (loopback, private, link-local such as `169.254.169.254`, unique local IPv6…), whether a release link points there, a redirect leads there, or a host name resolves there. The forge's own address (same scheme, host and port) is exempt, so a forge on the local network works. Its host on another port or scheme is not: a link there is judged on the addresses the host resolves to, like any other, and a redirect there from the forge's own address is refused (object storage on the forge's host must use the forge's own port).
