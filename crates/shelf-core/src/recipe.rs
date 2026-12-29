//! Recipes: how Forgeshelf builds a native package from a release that
//! only ships a bare binary, or an archive holding one.
//!
//! A recipe belongs to a source. When a release is detected, the asset
//! matching each architecture's pattern is downloaded, checked against the
//! digest the forge publishes, and turned into a package that is stored,
//! not cached. Recipes are declarative on purpose: a package script runs
//! as root on every client, so no free-form script is accepted.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model::PackageFormat;
use crate::release::Asset;

/// Most architectures a recipe maps.
pub const MAX_RECIPE_ASSETS: usize = 16;
/// Most dependencies or conflicts a recipe declares.
pub const MAX_RECIPE_RELATIONS: usize = 32;

/// Prefix of the `forge_asset_id` and `download_url` of a built package.
pub const BUILT_PREFIX: &str = "built:";

/// Whether `key` is where a built package is stored:
/// `built/<first two hex digits>/<sha256>`.
pub fn is_built_key(key: &str) -> bool {
    let Some((prefix, sha)) = key
        .strip_prefix("built/")
        .and_then(|rest| rest.split_once('/'))
    else {
        return false;
    };
    let hex = |s: &str| s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    sha.len() == 64 && hex(sha) && sha.starts_with(prefix) && prefix.len() == 2
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Recipe {
    /// Package name (`Package:`): lower case letters, digits, `+`, `-`, `.`.
    pub package_name: String,
    /// One line summary, then an optional longer text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// SPDX licence identifier, written to the package's copyright file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// `Name <email>`; Forgeshelf when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintainer: Option<String>,
    /// Installed as `/usr/bin/<binaryName>`; the package name when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_name: Option<String>,
    /// Path of the binary inside an archive, `*` matching within a path
    /// segment and `**` across them. Unset: the only file named like the
    /// installed binary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_path: Option<String>,
    /// Which release asset to package for each architecture.
    pub assets: Vec<RecipeAsset>,
    /// Debian `Depends:` entries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends: Vec<String>,
    /// Debian `Conflicts:` entries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<String>,
    /// RPM `Requires:` entries: `name` or `name >= version`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rpm_requires: Vec<String>,
    /// RPM `Conflicts:` entries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rpm_conflicts: Vec<String>,
    /// Arch Linux `depend` entries: `name` or `name >= version`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arch_depends: Vec<String>,
    /// Arch Linux `conflict` entries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arch_conflicts: Vec<String>,
    /// Alpine `depend` entries: `name` or `name >= version`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alpine_depends: Vec<String>,
    /// Alpine conflicts (written `!name` among the dependencies).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alpine_conflicts: Vec<String>,
    /// Checks of the upstream project's own checksums and signatures,
    /// before building.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<Verify>,
    /// System user (and group of the same name) the service runs as,
    /// created with `systemd-sysusers`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<SystemUser>,
    /// A systemd service running the binary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<Service>,
    /// Directories created with `systemd-tmpfiles`, owned by the system user.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub directories: Vec<RecipeDirectory>,
    /// More files taken from the archive: licence, man pages, completions,
    /// configuration.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<RecipeFile>,
}

/// What a release must prove before its assets are packaged.
///
/// - `checksums`: a regex naming the release's checksum file
///   (`SHA256SUMS`, `checksums.txt`…), or a template naming each input's
///   own (`{asset}.sha256sum`); it must list the input with the same
///   SHA-256 (or, for an input's own file listing only the binary, that
///   binary once extracted). With a signature check, the checksum file is
///   what is signed, otherwise the input itself.
/// - `minisignKey`: a minisign public key (`RW…`): the signed file must
///   come with `<file>.minisig`, signed by it.
/// - `minisignTag`: the minisign trusted comment must name the release's
///   tag.
/// - `cosignKey`: a cosign public key (PEM, ECDSA P-256): the signed file
///   must come with `<file>.sig`, the base64 signature `cosign sign-blob`
///   writes.
/// - `sigstore`: a keyless cosign bundle (`cosign sign-blob --bundle`) of
///   the signed file, published with the release, and the identity that
///   must have signed it.
/// - `attestation`: a GitHub artifact attestation (SLSA provenance) of the
///   input, or of the checksum file, made by a workflow of the repository.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Verify {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksums: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minisign_key: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub minisign_tag: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cosign_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sigstore: Option<SigstoreCheck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attestation: Option<AttestationCheck>,
}

/// The OIDC issuer of GitHub Actions workflows: the default issuer of a
/// keyless signature, and the only one of an attestation.
pub const GITHUB_ACTIONS_ISSUER: &str = "https://token.actions.githubusercontent.com";

/// Placeholder of an attestation's `ref`, or of a keyless signer's
/// identity, for the release's tag.
pub const TAG_PLACEHOLDER: &str = "{tag}";

/// A keyless cosign signature: a Sigstore bundle (Fulcio certificate,
/// Rekor entry) of the signed file, published as a release asset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SigstoreCheck {
    /// The bundle's asset name, with `{asset}` (or `{stem}`) standing for
    /// the signed file's: `{asset}.sigstore.json`.
    pub bundle: String,
    /// The certificate's exact subject: a URI
    /// (`https://github.com/owner/repo/.github/workflows/release.yml@refs/tags/{tag}`)
    /// or an email address, `{tag}` standing for the release's tag.
    /// Keyless without an identity proves nothing.
    pub identity: String,
    /// The OIDC issuer; GitHub Actions' when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer: Option<String>,
}

impl SigstoreCheck {
    /// The issuer the certificate must name.
    pub fn issuer(&self) -> &str {
        self.issuer.as_deref().unwrap_or(GITHUB_ACTIONS_ISSUER)
    }

    /// The bundle name template.
    pub fn template(&self) -> Option<ChecksumsTemplate<'_>> {
        name_template(&self.bundle)
    }

    /// The identity to expect for the release `tag`.
    pub fn identity_for(&self, tag: &str) -> String {
        self.identity.replace(TAG_PLACEHOLDER, tag)
    }
}

/// A GitHub artifact attestation: SLSA v1 provenance, signed keylessly by
/// a GitHub Actions workflow and logged in the public Rekor.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttestationCheck {
    /// `owner/repo` whose workflow made the attestation; the source's
    /// repository when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    /// The workflow file (`.github/workflows/release.yml`). Required by
    /// validation: any workflow, on any branch anyone can push to, could
    /// attest a file otherwise. Optional here only so that a missing one
    /// gets a clear message rather than a parse error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
    /// The exact ref the workflow ran on (`refs/heads/main`,
    /// `refs/tags/{tag}`); any ref when unset. Many projects release from
    /// a branch: a tag is no safe default. Only a tag ref ties the
    /// attestation to the release; a branch only to that branch.
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
}

impl AttestationCheck {
    /// The ref to expect for the release `tag`, if any.
    pub fn ref_for(&self, tag: &str) -> Option<String> {
        self.git_ref
            .as_deref()
            .map(|r| r.replace(TAG_PLACEHOLDER, tag))
    }
}

/// Placeholder of a checksum file template for the input's name.
pub const ASSET_PLACEHOLDER: &str = "{asset}";
/// Placeholder of a checksum file template for the input's name without
/// its archive or compression extension (`tool.tar.gz` → `tool`).
pub const STEM_PLACEHOLDER: &str = "{stem}";

/// The archive and compression extensions `{stem}` drops, longest first:
/// those the extraction reads (`shelf_formats::extract::AssetKind`, whose
/// tests check both agree).
pub const ARCHIVE_EXTENSIONS: [&str; 11] = [
    ".tar.gz", ".tar.xz", ".tar.zst", ".tgz", ".txz", ".tzst", ".tar", ".zip", ".gz", ".xz", ".zst",
];

/// An asset name without its archive or compression extension.
pub fn asset_stem(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    ARCHIVE_EXTENSIONS
        .iter()
        .find(|ext| lower.ends_with(*ext))
        .map_or(name, |ext| &name[..name.len() - ext.len()])
}

/// A checksum file name template: the text around its placeholder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChecksumsTemplate<'a> {
    pub prefix: &'a str,
    pub suffix: &'a str,
    /// `{stem}` rather than `{asset}`.
    pub stem: bool,
}

impl ChecksumsTemplate<'_> {
    /// The checksum file of input `name`.
    pub fn file_of(&self, name: &str) -> String {
        let middle = if self.stem { asset_stem(name) } else { name };
        format!("{}{middle}{}", self.prefix, self.suffix)
    }
}

/// A file name template: the text around its `{asset}` or `{stem}`.
fn name_template(text: &str) -> Option<ChecksumsTemplate<'_>> {
    [(ASSET_PLACEHOLDER, false), (STEM_PLACEHOLDER, true)]
        .into_iter()
        .find_map(|(placeholder, stem)| {
            text.split_once(placeholder)
                .map(|(prefix, suffix)| ChecksumsTemplate {
                    prefix,
                    suffix,
                    stem,
                })
        })
}

impl Verify {
    /// The checksum file name template (`{asset}.sha256sum`,
    /// `{stem}.sha256sum`), when `checksums` is one rather than a regex.
    pub fn checksums_template(&self) -> Option<ChecksumsTemplate<'_>> {
        name_template(self.checksums.as_deref()?)
    }

    /// Whether the signed file must carry a signature: minisign, cosign
    /// with a key, or keyless.
    pub fn signed(&self) -> bool {
        self.minisign_key.is_some() || self.cosign_key.is_some() || self.sigstore.is_some()
    }

    /// Whether anything is checked.
    pub fn checks_anything(&self) -> bool {
        self.checksums.is_some() || self.signed() || self.attestation.is_some()
    }

    /// Whether a check ties the file to the release's tag: otherwise
    /// someone able to upload assets, without the signing key, can attach
    /// an older signed release's files to a new tag.
    pub fn bound_to_tag(&self) -> bool {
        let tag_ref = format!("refs/tags/{TAG_PLACEHOLDER}");
        (self.minisign_key.is_some() && self.minisign_tag)
            || self
                .sigstore
                .as_ref()
                .is_some_and(|s| s.identity.ends_with(&format!("@{tag_ref}")))
            || self
                .attestation
                .as_ref()
                .and_then(|a| a.git_ref.as_deref())
                .is_some_and(|r| r == tag_ref)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SystemUser {
    /// Lower case, as `useradd` accepts; never `root`.
    pub name: String,
    /// Home directory; created when under `/var/lib`. `/` when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<String>,
}

/// When systemd restarts the service.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Restart {
    No,
    #[default]
    OnFailure,
    Always,
}

impl Restart {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::No => "no",
            Self::OnFailure => "on-failure",
            Self::Always => "always",
        }
    }
}

fn default_true() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Service {
    /// Arguments after the binary on `ExecStart`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arguments: Vec<String>,
    /// Read if present, under `/etc`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_directory: Option<String>,
    #[serde(default)]
    pub restart: Restart,
    /// Enable and start the service on first install.
    #[serde(default)]
    pub enable: bool,
    /// Restart a running service when the package is upgraded.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub restart_on_upgrade: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecipeDirectory {
    /// Under `/var/lib`, `/var/log`, `/var/cache`, `/run` or `/etc`.
    pub path: String,
    /// Octal permissions; `0750` when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecipeFile {
    /// Path inside the archive, as `binaryPath`.
    pub source: String,
    /// Where it is installed: under `/etc`, `/usr/share` or `/usr/lib`.
    pub destination: String,
    /// Octal permissions; `0644` when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// A configuration file the administrator may edit (under `/etc`):
    /// upgrades keep their changes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub config: bool,
}

/// Most directories or extra files a recipe declares.
pub const MAX_RECIPE_PATHS: usize = 32;

/// A clean absolute path: no `.`, `..`, empty segment or odd character.
fn clean_path(path: &str) -> bool {
    path.len() <= 255
        && path.starts_with('/')
        && path[1..].split('/').all(|seg| {
            !seg.is_empty()
                && seg != "."
                && seg != ".."
                && seg
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+' | '@'))
        })
}

/// Whether `path` is strictly below one of `roots`.
fn under(path: &str, roots: &[&str]) -> bool {
    clean_path(path)
        && roots.iter().any(|root| {
            path.strip_prefix(root)
                .is_some_and(|rest| rest.starts_with('/'))
        })
}

/// Octal permissions without setuid, setgid or sticky bits.
pub fn parse_mode(mode: &str) -> Option<u32> {
    let value = u32::from_str_radix(mode.trim_start_matches("0o"), 8).ok()?;
    (value <= 0o777 && !mode.is_empty()).then_some(value)
}

const DIRECTORY_ROOTS: &[&str] = &["/var/lib", "/var/log", "/var/cache", "/run", "/etc"];

/// Names a recipe cannot take as package, user or directory name: system
/// accounts and groups, directories the system reads, and those of the
/// interpreters, shells, package managers, initramfs generators and
/// multiarch libraries root runs or loads from
/// (`/usr/lib/python3/dist-packages/x.pth`), so that "the package's own"
/// paths and user stay its own. Not exhaustive: recipes are
/// written by people trusted like administrators.
const RESERVED_NAMES: &[&str] = &[
    "adm",
    "alpm",
    "alternatives",
    "apk",
    "apk-tools",
    "apparmor",
    "apt",
    "audio",
    "bash",
    "bash-completion",
    "bin",
    "cdrom",
    "cgi-bin",
    "cloud",
    "confexts",
    "console",
    "credentials",
    "cron",
    "daemon",
    "dbus",
    "default",
    "dialout",
    "dirmngr",
    "disk",
    "dist-packages",
    "dnf",
    "docker",
    "dpkg",
    "dracut",
    "elogind",
    "environment",
    "extensions",
    "faillock",
    "firmware",
    "fish",
    "fonts",
    "forgeshelf",
    "games",
    "gconv",
    "gems",
    "gio",
    "git-core",
    "gnupg",
    "grub",
    "initcpio",
    "initramfs",
    "input",
    "journal",
    "kernel",
    "kmem",
    "kvm",
    "ldconfig",
    "libalpm",
    "libvirt",
    "lightdm",
    "locale",
    "lock",
    "log",
    "lp",
    "lua",
    "lxd",
    "machines",
    "mail",
    "makepkg",
    "man",
    "mdev",
    "media",
    "messagebus",
    "mkinitcpio",
    "mkinitfs",
    "modprobe",
    "modules",
    "netdev",
    "netns",
    "network",
    "networkmanager",
    "news",
    "nobody",
    "node",
    "node_modules",
    "nodejs",
    "nogroup",
    "nscd",
    "nss",
    "nvim",
    "openrc",
    "pacman",
    "pacman-hooks",
    "pam",
    "periodic",
    "perl",
    "perl5",
    "php",
    "pkgconfig",
    "pki",
    "plugdev",
    "polkit",
    "polkitd",
    "portables",
    "postgres",
    "private",
    "proxy",
    "python",
    "python2",
    "python3",
    "render",
    "rpm",
    "rsyslog",
    "ruby",
    "runlevels",
    "sa",
    "security",
    "selinux",
    "sgx",
    "sh",
    "shadow",
    "shm",
    "site-packages",
    "skel",
    "ssh",
    "sshd",
    "ssl",
    "staff",
    "sudo",
    "sudoers",
    "sync",
    "sys",
    "systemd",
    "tape",
    "tmp",
    "tss",
    "tty",
    "udev",
    "udhcpc",
    "user",
    "users",
    "utmp",
    "uucp",
    "vendor_perl",
    "vendor_ruby",
    "video",
    "voice",
    "wheel",
    "www-data",
    "x11",
    "xdg",
    "yum",
    "zsh",
];

/// System names taken whole: systemd's accounts, the directories the
/// system reads and the one of the packages' scripts.
const RESERVED_EXACT: &[&str] = &[
    "dbus-1",
    "forgeshelf-packages",
    "polkit-1",
    "sudoers",
    "systemd-coredump",
    "systemd-journal",
    "systemd-network",
    "systemd-oom",
    "systemd-resolve",
    "systemd-timesync",
];

/// Whether a distribution ships a package of this name, among those
/// commonly installed (`distro_packages.txt`, from
/// `scripts/distro-packages.sh`).
pub fn distribution_package(name: &str) -> bool {
    static NAMES: std::sync::OnceLock<std::collections::HashSet<&'static str>> =
        std::sync::OnceLock::new();
    NAMES
        .get_or_init(|| {
            include_str!("distro_packages.txt")
                .lines()
                .filter(|l| !l.starts_with('#') && !l.is_empty())
                .collect()
        })
        .contains(name)
}

/// The roots below which `distro_dirs.txt` lists the directories
/// distribution packages own.
const DISTRIBUTION_DIR_ROOTS: &str =
    "/etc, /usr/lib, /usr/share, /var/lib, /var/log, /var/cache or /run";

/// Whether a distribution package owns a directory of this name right
/// below one of `DISTRIBUTION_DIR_ROOTS` (`distro_dirs.txt`, from
/// `scripts/distro-packages.sh`).
pub fn distribution_dir(name: &str) -> bool {
    static NAMES: std::sync::OnceLock<std::collections::HashSet<&'static str>> =
        std::sync::OnceLock::new();
    NAMES
        .get_or_init(|| {
            include_str!("distro_dirs.txt")
                .lines()
                .filter(|l| !l.starts_with('#') && !l.is_empty())
                .collect()
        })
        .contains(name.to_ascii_lowercase().as_str())
}

/// Whether a package or user name is reserved: listed, a `*.d` directory,
/// `ld.so…`, or a multiarch triplet (`x86_64-linux-gnu`,
/// `mips64el-linux-gnuabi64`, `aarch64-linux-musl`). Names merely starting
/// like one (`systemd-exporter`) are free.
pub fn reserved_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    RESERVED_NAMES.contains(&lower.as_str())
        || RESERVED_EXACT.contains(&lower.as_str())
        || lower.ends_with(".d")
        || lower.starts_with("ld.so")
        || lower.contains("-linux-gnu")
        || lower.contains("-linux-musl")
        || versioned_interpreter(&lower)
}

/// Commands a binary may not be installed as: shells, those root and the
/// package scripts run, and those that check or grant privileges.
pub const ESSENTIAL_COMMANDS: &[&str] = &[
    "addgroup",
    "adduser",
    "apk",
    "apt",
    "apt-get",
    "ash",
    "bash",
    "busybox",
    "cat",
    "chgrp",
    "chmod",
    "chown",
    "chroot",
    "cp",
    "dash",
    "delgroup",
    "deluser",
    "dnf",
    "doas",
    "dpkg",
    "echo",
    "env",
    "false",
    "find",
    "getent",
    "gpgv",
    "grep",
    "groupadd",
    "groupdel",
    "gzip",
    "id",
    "init",
    "install",
    "kill",
    "ldconfig",
    "ln",
    "logger",
    "login",
    "ls",
    "mkdir",
    "mount",
    "mv",
    "nologin",
    "openrc-run",
    "pacman",
    "passwd",
    "pkexec",
    "printf",
    "ps",
    "rc-service",
    "rc-update",
    "rm",
    "rpm",
    "run0",
    "runuser",
    "sed",
    "setpriv",
    "sh",
    "sqv",
    "ssh",
    "start-stop-daemon",
    "stat",
    "su",
    "sudo",
    "supervise-daemon",
    "systemctl",
    "systemd-run",
    "systemd-sysusers",
    "systemd-tmpfiles",
    "tar",
    "test",
    "true",
    "umount",
    "useradd",
    "userdel",
    "usermod",
    "visudo",
    "yum",
    "zsh",
];

/// Whether Alpine's base system has a command of this name: a busybox
/// applet, or a file of /bin or /sbin (`alpine_commands.txt`, from
/// `scripts/distro-packages.sh`).
pub fn alpine_command(name: &str) -> bool {
    static NAMES: std::sync::OnceLock<std::collections::HashSet<&'static str>> =
        std::sync::OnceLock::new();
    NAMES
        .get_or_init(|| {
            include_str!("alpine_commands.txt")
                .lines()
                .filter(|l| !l.starts_with('#') && !l.is_empty())
                .collect()
        })
        .contains(name)
}

/// Whether a binary may not be installed under this name: reserved, an
/// essential command, or one of Alpine's base system (busybox installs
/// its applets as links that a package would replace).
fn system_command(name: &str) -> bool {
    reserved_name(name) || ESSENTIAL_COMMANDS.contains(&name) || alpine_command(name)
}

/// What a distribution makes of `name`, if anything: one of its packages,
/// or a directory its packages own.
fn shipped(name: &str) -> Option<String> {
    if distribution_package(name) {
        Some(
            "a package distributions or common third-party repositories ship (Debian, Ubuntu, Fedora, Alpine, Arch Linux, popcon)".to_owned(),
        )
    } else if distribution_dir(name) {
        Some(format!(
            "a directory distribution packages own below {DISTRIBUTION_DIR_ROOTS}"
        ))
    } else {
        None
    }
}

/// A name with `.` and `+` as `-`, as paths may also use it.
fn name_stem(name: &str) -> String {
    name.replace(['.', '+'], "-")
}

/// Whether `name`, or its stem, is reserved or shipped.
fn name_taken(name: &str) -> bool {
    let stem = name_stem(name);
    reserved_name(name)
        || reserved_name(&stem)
        || shipped(name).is_some()
        || shipped(&stem).is_some()
}

/// `python3.12`, `perl5.40`, `ruby3.3`, `lua5.4`, `php8.2`: the versioned
/// directories of an interpreter.
fn versioned_interpreter(name: &str) -> bool {
    ["python", "perl", "ruby", "lua", "php", "node"]
        .iter()
        .filter_map(|i| name.strip_prefix(i))
        .any(|rest| {
            rest.starts_with(|c: char| c.is_ascii_digit())
                && rest.chars().all(|c| c.is_ascii_digit() || c == '.')
        })
}

/// Why `field` cannot be `name`: `matched` (the name, or its stem) is
/// `what`. With a free name to take instead, valid for the field, when
/// one is.
fn shipped_name(
    field: &str,
    name: &str,
    matched: &str,
    what: &str,
    valid: impl Fn(&str) -> bool,
) -> InvalidRecipe {
    let subject = if matched == name {
        format!("{field} {name:?} is {what}")
    } else {
        format!("{field} {name:?} stands for {matched:?}, {what}")
    };
    let free = ["bin", "forgeshelf"]
        .iter()
        .map(|suffix| format!("{name}-{suffix}"))
        .find(|candidate| valid(candidate) && !name_taken(candidate));
    InvalidRecipe(match free {
        Some(candidate) => format!("{subject}: name it apart, such as {candidate}"),
        None => format!("{subject}: name it apart"),
    })
}

fn valid_user_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= 31
        && name != "root"
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
}

/// One argument of `ExecStart`: printable, without the characters systemd
/// would expand or that would end the line.
fn valid_argument(arg: &str) -> bool {
    arg.len() <= 1000 && !arg.chars().any(char::is_control)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecipeAsset {
    /// Regex an asset name must match.
    pub pattern: String,
    /// Debian architecture of the package built from it (`amd64`, `arm64`…).
    pub architecture: String,
    /// Built formats (`deb`, `rpm`, `arch`, `alpine`) this pattern is the
    /// input of, in place of the architecture's pattern for every format
    /// (e.g. a musl build for `alpine`). Empty: every format without a
    /// pattern of its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub formats: Vec<String>,
}

/// The formats a recipe builds, which an asset pattern may be scoped to.
pub const RECIPE_FORMATS: [PackageFormat; 4] = [
    PackageFormat::Deb,
    PackageFormat::Rpm,
    PackageFormat::Arch,
    PackageFormat::Alpine,
];

/// A recipe as stored: its revision is raised whenever it changes, so the
/// packages built from an older one are rebuilt with a new package revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceRecipe {
    pub source_id: Uuid,
    pub recipe: Recipe,
    pub revision: u32,
    pub updated_at: DateTime<Utc>,
}

/// A validation failure, with a message fit for the API client.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct InvalidRecipe(pub String);

fn valid_package_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (2..=100).contains(&bytes.len())
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"+-.".contains(b))
}

fn valid_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'))
}

/// A single line of text, without the characters that would break a
/// control file.
fn valid_line(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

/// A dependency entry as Debian parses it: alternatives separated by `|`,
/// each a package name, an optional `:arch` and an optional version
/// constraint (`libc6 (>= 2.34) | musl`). Anything else would make apt
/// reject the whole `Packages` file.
fn valid_relation(value: &str) -> bool {
    fn name(n: &str) -> bool {
        let (pkg, arch) = n.split_once(':').unwrap_or((n, ""));
        valid_package_name(pkg)
            && (n.len() == pkg.len()
                || !arch.is_empty()
                    && arch
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'))
    }
    /// `[epoch:]upstream[-revision]`, as dpkg accepts it.
    fn version(v: &str) -> bool {
        let (epoch, rest) = match v.split_once(':') {
            Some((e, rest)) => (Some(e), rest),
            None => (None, v),
        };
        let (upstream, revision) = match rest.rsplit_once('-') {
            Some((u, r)) => (u, Some(r)),
            None => (rest, None),
        };
        epoch.is_none_or(|e| !e.is_empty() && e.bytes().all(|b| b.is_ascii_digit()))
            && upstream.starts_with(|c: char| c.is_ascii_digit())
            && upstream
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ".+~:-".contains(c))
            && (epoch.is_some() || !upstream.contains(':'))
            && revision.is_none_or(|r| {
                !r.is_empty()
                    && r.chars()
                        .all(|c| c.is_ascii_alphanumeric() || ".+~".contains(c))
            })
    }
    fn alternative(alt: &str) -> bool {
        let alt = alt.trim();
        match alt.split_once('(') {
            None => name(alt),
            Some((pkg, constraint)) => {
                let Some(constraint) = constraint.strip_suffix(')') else {
                    return false;
                };
                let constraint = constraint.trim();
                let Some(op) = ["<<", "<=", ">=", ">>", "="]
                    .into_iter()
                    .find(|op| constraint.starts_with(op))
                else {
                    return false;
                };
                name(pkg.trim()) && version(constraint[op.len()..].trim())
            }
        }
    }
    valid_line(value, 200) && value.split('|').all(alternative)
}

/// Longest asset pattern.
pub const MAX_PATTERN_LEN: usize = 256;

/// An RPM dependency, `name` or `name <op> version`, split.
pub fn package_relation(value: &str) -> Option<(&str, Option<(&str, &str)>)> {
    rpm_relation(value)
}

/// An RPM dependency (the same syntax serves Arch and Alpine).
pub fn rpm_relation(value: &str) -> Option<(&str, Option<(&str, &str)>)> {
    let name_ok = |n: &str| {
        !n.is_empty()
            && n.len() <= 200
            && n.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._+-()/:".contains(c))
    };
    let version_ok = |v: &str| {
        !v.is_empty()
            && v.len() <= 100
            && v.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._+~:^-".contains(c))
    };
    let parts: Vec<&str> = value.split_whitespace().collect();
    match parts.as_slice() {
        [name] if name_ok(name) => Some((name, None)),
        [name, op, version]
            if name_ok(name)
                && matches!(*op, "<" | "<=" | "=" | ">=" | ">")
                && version_ok(version) =>
        {
            Some((name, Some((op, version))))
        }
        _ => None,
    }
}

/// A file name template of `verify`: one placeholder, no path, no
/// control characters, something besides the file's name, not a
/// signature's name, not a regex (`^{asset}\.sha256$` names nothing), and
/// not an input's name (it would be its own check file).
fn valid_file_template(pattern: &str) -> bool {
    let placeholders =
        pattern.matches(ASSET_PLACEHOLDER).count() + pattern.matches(STEM_PLACEHOLDER).count();
    pattern.len() <= MAX_PATTERN_LEN
        && placeholders == 1
        && pattern != ASSET_PLACEHOLDER
        && pattern != STEM_PLACEHOLDER
        && !pattern.contains('/')
        && !pattern.chars().any(char::is_control)
        && !SIGNATURE_SUFFIXES.iter().any(|s| pattern.ends_with(s))
        && !pattern.contains(['^', '$', '\\', '*', '(', ')', '[', ']', '|'])
        && !ARCHIVE_EXTENSIONS
            .iter()
            .any(|ext| pattern.to_ascii_lowercase().ends_with(ext))
}

/// Text of a signer identity or ref: printable, without spaces.
fn identity_text(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 512
        && value
            .chars()
            .all(|c| c.is_ascii_graphic() || (!c.is_ascii() && !c.is_control()))
}

/// An email identity: `name@domain`, without a scheme.
fn is_email_identity(value: &str) -> bool {
    identity_text(value)
        && !value.contains("://")
        && value.split_once('@').is_some_and(|(user, domain)| {
            !user.is_empty() && domain.contains('.') && !domain.contains('@')
        })
}

/// A URI identity: `scheme://` and something after it.
fn is_uri_identity(value: &str) -> bool {
    identity_text(value)
        && value.split_once("://").is_some_and(|(scheme, rest)| {
            !scheme.is_empty()
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
                && !rest.is_empty()
        })
}

fn is_https_url(value: &str) -> bool {
    value.len() <= MAX_PATTERN_LEN
        && identity_text(value)
        && value
            .strip_prefix("https://")
            .is_some_and(|rest| !rest.is_empty() && !rest.starts_with('/'))
}

/// `owner/repo`, as GitHub names them.
fn is_github_repository(value: &str) -> bool {
    let name = |n: &str| {
        !n.is_empty()
            && n.len() <= 100
            && n != "."
            && n != ".."
            && n.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    value
        .split_once('/')
        .is_some_and(|(owner, repo)| name(owner) && name(repo))
}

/// `.github/workflows/<file>.yml` (or `.yaml`), as the signing
/// certificate names it.
fn is_workflow_path(value: &str) -> bool {
    value.len() <= MAX_PATTERN_LEN
        && value
            .strip_prefix(".github/workflows/")
            .is_some_and(|file| {
                (file.ends_with(".yml") || file.ends_with(".yaml"))
                    && file
                        .split('/')
                        .all(|part| !part.is_empty() && part != "." && part != "..")
                    && file
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c))
            })
}

/// A full git ref (`refs/heads/main`, `refs/tags/{tag}`).
fn is_git_ref(value: &str) -> bool {
    let without_tag = value.replace(TAG_PLACEHOLDER, "");
    value.len() <= MAX_PATTERN_LEN
        && identity_text(value)
        && value.starts_with("refs/")
        && value.len() > "refs/".len()
        && !without_tag.contains(['{', '}', '@'])
        && !value.contains("..")
}

fn trimmed(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

impl Recipe {
    /// Trim every field, then check it.
    pub fn validated(mut self) -> Result<Self, InvalidRecipe> {
        let fail = |m: &str| Err(InvalidRecipe(m.to_owned()));
        self.package_name = self.package_name.trim().to_owned();
        if !valid_package_name(&self.package_name) {
            return fail(
                "packageName must be 2 to 100 lower case letters, digits, '+', '-' or '.', starting with a letter or digit",
            );
        }
        // Paths may also be named after the stem (`.` and `+` as `-`).
        for candidate in [self.package_name.clone(), self.user_stem()] {
            if reserved_name(&candidate) {
                return Err(shipped_name(
                    "packageName",
                    &self.package_name,
                    &candidate,
                    "a reserved name (a system account, or a directory the system reads)",
                    valid_package_name,
                ));
            }
        }
        // Its package would replace the distribution's, or be replaced by
        // it, and own the directories the distribution's programs read.
        for candidate in [self.package_name.clone(), self.user_stem()] {
            if let Some(what) = shipped(&candidate) {
                let mut err = shipped_name(
                    "packageName",
                    &self.package_name,
                    &candidate,
                    &what,
                    valid_package_name,
                );
                let name = &self.package_name;
                let binary_unset = self
                    .binary_name
                    .as_deref()
                    .is_none_or(|b| b.trim().is_empty());
                if binary_unset && valid_file_name(name) && !system_command(name) {
                    err.0.push_str(&format!(
                        " (set binaryName: {name} to keep the command, and conflicts, \
                         rpmConflicts, archConflicts and alpineConflicts on the distribution's {name})"
                    ));
                }
                return Err(err);
            }
        }
        self.description = self
            .description
            .map(|d| d.trim().to_owned())
            .filter(|d| !d.is_empty());
        if let Some(d) = &self.description
            && (d.len() > 4000 || d.chars().any(|c| c.is_control() && c != '\n'))
        {
            return fail("description must be at most 4000 characters, without control characters");
        }
        self.license = trimmed(self.license);
        self.homepage = trimmed(self.homepage);
        self.maintainer = trimmed(self.maintainer);
        self.binary_name = trimmed(self.binary_name);
        self.binary_path = trimmed(self.binary_path);
        if self.license.as_deref().is_some_and(|l| !valid_line(l, 100)) {
            return fail("license must be one line of at most 100 characters");
        }
        if self.homepage.as_deref().is_some_and(|h| {
            !valid_line(h, 500)
                || !h.starts_with("https://") && !h.starts_with("http://")
                || h.contains(|c: char| c.is_whitespace() || c == '\\')
        }) {
            return fail("homepage must be an http(s) address");
        }
        if self
            .maintainer
            .as_deref()
            .is_some_and(|m| !valid_line(m, 200))
        {
            return fail("maintainer must be one line of at most 200 characters");
        }
        if self
            .binary_name
            .as_deref()
            .is_some_and(|n| !valid_file_name(n))
        {
            return fail("binaryName must be a file name of letters, digits, '.', '_', '-' or '+'");
        }
        let bin = self.binary_name();
        if system_command(bin) {
            return Err(InvalidRecipe(if self.binary_name.is_some() {
                format!(
                    "binaryName {bin:?} is a system command or name (Alpine's busybox applets included): \
                     install the binary under another name"
                )
            } else {
                format!(
                    "packageName {bin:?} is a system command or name (Alpine's busybox applets included), \
                     and the binary is installed under it: set binaryName to another name"
                )
            }));
        }
        if self.binary_path.as_deref().is_some_and(|p| {
            !valid_line(p, 500) || p.starts_with('/') || p.split('/').any(|s| s == "..")
        }) {
            return fail("binaryPath must be a relative path inside the archive");
        }

        if self.assets.is_empty() || self.assets.len() > MAX_RECIPE_ASSETS {
            return Err(InvalidRecipe(format!(
                "assets must hold 1 to {MAX_RECIPE_ASSETS} patterns"
            )));
        }
        for asset in &mut self.assets {
            asset.pattern = asset.pattern.trim().to_owned();
            asset.architecture = asset.architecture.trim().to_owned();
            if asset.pattern.is_empty() || asset.pattern.len() > MAX_PATTERN_LEN {
                return Err(InvalidRecipe(format!(
                    "an asset pattern must have 1 to {MAX_PATTERN_LEN} characters"
                )));
            }
            if let Err(e) = regex::Regex::new(&asset.pattern) {
                return Err(InvalidRecipe(format!(
                    "asset pattern {:?} is not a valid regex: {e}",
                    asset.pattern
                )));
            }
            let arch = &asset.architecture;
            if arch.is_empty()
                || arch.len() > 32
                || !arch
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            {
                return fail("architectures must be Debian names like amd64 or arm64");
            }
            for format in &mut asset.formats {
                *format = format.trim().to_owned();
                if !RECIPE_FORMATS.iter().any(|f| f.as_str() == format) {
                    return Err(InvalidRecipe(format!(
                        "asset formats must be among deb, rpm, arch and alpine, not {format:?}"
                    )));
                }
            }
            asset
                .formats
                .sort_by_key(|f| RECIPE_FORMATS.iter().position(|r| r.as_str() == f));
            asset.formats.dedup();
        }
        // One pattern per architecture and format: one for every format, and
        // at most one per format besides.
        let mut slots: Vec<(&str, &str)> = self
            .assets
            .iter()
            .flat_map(|a| {
                let arch = a.architecture.as_str();
                if a.formats.is_empty() {
                    vec![(arch, "")]
                } else {
                    a.formats.iter().map(|f| (arch, f.as_str())).collect()
                }
            })
            .collect();
        slots.sort_unstable();
        if slots.windows(2).any(|w| w[0] == w[1]) {
            return fail("each architecture must appear once, and once per format besides");
        }
        // An unscoped pattern whose architecture has a scoped one for every
        // format would never be used.
        if let Some((arch, _)) = slots.iter().find(|(arch, format)| {
            format.is_empty()
                && RECIPE_FORMATS
                    .iter()
                    .all(|f| slots.contains(&(arch, f.as_str())))
        }) {
            return Err(InvalidRecipe(format!(
                "the {arch} pattern for every format is never used: each format has its own"
            )));
        }

        for (field, list) in [
            ("depends", &mut self.depends),
            ("conflicts", &mut self.conflicts),
        ] {
            *list = list
                .iter()
                .map(|r| r.trim().to_owned())
                .filter(|r| !r.is_empty())
                .collect();
            list.dedup();
            if list.len() > MAX_RECIPE_RELATIONS || !list.iter().all(|r| valid_relation(r)) {
                return Err(InvalidRecipe(format!(
                    "{field} must list at most {MAX_RECIPE_RELATIONS} package names, one per entry, with optional versions"
                )));
            }
        }
        for (field, list) in [
            ("rpmRequires", &mut self.rpm_requires),
            ("rpmConflicts", &mut self.rpm_conflicts),
            ("archDepends", &mut self.arch_depends),
            ("archConflicts", &mut self.arch_conflicts),
            ("alpineDepends", &mut self.alpine_depends),
            ("alpineConflicts", &mut self.alpine_conflicts),
        ] {
            *list = list
                .iter()
                .map(|r| r.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|r| !r.is_empty())
                .collect();
            list.dedup();
            if list.len() > MAX_RECIPE_RELATIONS || !list.iter().all(|r| rpm_relation(r).is_some())
            {
                return Err(InvalidRecipe(format!(
                    "{field} must list at most {MAX_RECIPE_RELATIONS} entries such as `glibc` or `glibc >= 2.34`"
                )));
            }
        }
        self.validate_verify()?;
        self.validate_service()?;
        Ok(self)
    }

    fn validate_verify(&mut self) -> Result<(), InvalidRecipe> {
        let Some(verify) = &mut self.verify else {
            return Ok(());
        };
        verify.checksums = trimmed(verify.checksums.take());
        verify.minisign_key = trimmed(verify.minisign_key.take());
        verify.cosign_key = trimmed(verify.cosign_key.take());
        if let Some(pattern) = &verify.checksums {
            let placeholders = pattern.matches(ASSET_PLACEHOLDER).count()
                + pattern.matches(STEM_PLACEHOLDER).count();
            let valid = pattern.len() <= MAX_PATTERN_LEN
                && if placeholders > 0 {
                    valid_file_template(pattern)
                } else {
                    regex::Regex::new(pattern).is_ok()
                };
            if !valid {
                return Err(InvalidRecipe(format!(
                    "verify.checksums must be a regex, or a file name with one {ASSET_PLACEHOLDER} \
                     or {STEM_PLACEHOLDER} (like {ASSET_PLACEHOLDER}.sha256sum), not a signature's, \
                     of at most {MAX_PATTERN_LEN} characters"
                )));
            }
        }
        if let Some(key) = &verify.minisign_key
            && !(key.len() == 56
                && key.starts_with("RW")
                && key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+/=".contains(c)))
        {
            return Err(InvalidRecipe(
                "verify.minisignKey must be a minisign public key (RW…, 56 characters)".into(),
            ));
        }
        if verify.minisign_tag && verify.minisign_key.is_none() {
            return Err(InvalidRecipe(
                "verify.minisignTag needs verify.minisignKey".into(),
            ));
        }
        if let Some(key) = &verify.cosign_key
            && !(key.len() <= 1000
                && key.starts_with("-----BEGIN PUBLIC KEY-----")
                && key.trim_end().ends_with("-----END PUBLIC KEY-----"))
        {
            return Err(InvalidRecipe(
                "verify.cosignKey must be a PEM public key (-----BEGIN PUBLIC KEY-----…)".into(),
            ));
        }
        if let Some(check) = &mut verify.sigstore {
            check.bundle = check.bundle.trim().to_owned();
            check.identity = check.identity.trim().to_owned();
            check.issuer = trimmed(check.issuer.take());
            if !valid_file_template(&check.bundle)
                || verify.checksums.as_deref() == Some(check.bundle.as_str())
            {
                return Err(InvalidRecipe(format!(
                    "verify.sigstore.bundle must be a file name with one {ASSET_PLACEHOLDER} \
                     or {STEM_PLACEHOLDER} standing for the signed file's \
                     (like {ASSET_PLACEHOLDER}.sigstore.json), of at most {MAX_PATTERN_LEN} characters"
                )));
            }
            // `{tag}` at most once, and no other brace: checked as the
            // identity of a release tagged `tag`.
            let placeholders = check.identity.matches(TAG_PLACEHOLDER).count();
            let other_braces = check
                .identity
                .replace(TAG_PLACEHOLDER, "")
                .contains(['{', '}']);
            let identity = check.identity_for("tag");
            let email = is_email_identity(&identity);
            if placeholders > 1 || other_braces || !(email || is_uri_identity(&identity)) {
                return Err(InvalidRecipe(format!(
                    "verify.sigstore.identity must be the exact identity of the signer: a URI \
                     (https://github.com/owner/repo/.github/workflows/release.yml@refs/tags/{TAG_PLACEHOLDER}) \
                     or an email address, with at most one {TAG_PLACEHOLDER} for the release's tag"
                )));
            }
            if let Some(issuer) = &check.issuer
                && !is_https_url(issuer)
            {
                return Err(InvalidRecipe(
                    "verify.sigstore.issuer must be an https:// URL (the OIDC issuer)".into(),
                ));
            }
            if email && check.issuer.is_none() {
                return Err(InvalidRecipe(
                    "verify.sigstore.issuer is required with an email identity \
                     (https://accounts.google.com, https://github.com/login/oauth…)"
                        .into(),
                ));
            }
        }
        if let Some(check) = &mut verify.attestation {
            check.repository = trimmed(check.repository.take());
            check.workflow = trimmed(check.workflow.take());
            check.git_ref = trimmed(check.git_ref.take());
            if let Some(repository) = &check.repository
                && !is_github_repository(repository)
            {
                return Err(InvalidRecipe(
                    "verify.attestation.repository must be a GitHub repository, owner/repo".into(),
                ));
            }
            match &check.workflow {
                None => {
                    return Err(InvalidRecipe(
                        "verify.attestation.workflow is required: the workflow file that \
                         builds the release, like .github/workflows/release.yml (without it, \
                         any workflow of the repository, on any branch, could attest a file)"
                            .into(),
                    ));
                }
                Some(workflow) if !is_workflow_path(workflow) => {
                    return Err(InvalidRecipe(
                        "verify.attestation.workflow must be a workflow file of the repository, \
                         like .github/workflows/release.yml"
                            .into(),
                    ));
                }
                Some(_) => {}
            }
            if let Some(git_ref) = &check.git_ref
                && !is_git_ref(git_ref)
            {
                return Err(InvalidRecipe(format!(
                    "verify.attestation.ref must be a full ref, like refs/heads/main or \
                     refs/tags/{TAG_PLACEHOLDER}, of at most {MAX_PATTERN_LEN} characters"
                )));
            }
        }
        if !verify.checks_anything() {
            self.verify = None;
        }
        Ok(())
    }

    /// The release assets the checks need besides the inputs: the checksum
    /// file, and the signature of the signed file. Compiles the patterns:
    /// for many names, use [`Recipe::matcher`] once.
    pub fn wants_for_checks(&self, asset_name: &str) -> bool {
        self.matcher().wants_for_checks(asset_name)
    }

    /// The name a system user may take: the package name, `.` and `+`
    /// turned into `-`.
    pub fn user_stem(&self) -> String {
        self.package_name.replace(['.', '+'], "-")
    }

    /// Names a path below a root may start with: this package's own.
    fn own_names(&self) -> Vec<String> {
        let mut names = vec![self.package_name.clone(), self.user_stem()];
        if let Some(user) = &self.user {
            names.push(user.name.clone());
        }
        names
    }

    /// Whether `path` is `<root>/<own name>` or below, for one of `roots`.
    fn owned(&self, path: &str, roots: &[&str]) -> bool {
        clean_path(path)
            && roots.iter().any(|root| {
                path.strip_prefix(root)
                    .and_then(|rest| rest.strip_prefix('/'))
                    .and_then(|rest| rest.split('/').next())
                    .is_some_and(|first| self.own_names().iter().any(|n| n == first))
            })
    }

    /// Where `files` may install a file: places only this package uses,
    /// none read by the system as instructions (cron, sudo, systemd, udev…).
    fn file_allowed(&self, dest: &str) -> bool {
        let pkg = &self.package_name;
        let bin = self.binary_name();
        // Strictly inside `<root>/<own name>/`, never that path itself.
        let inside = [
            "/etc",
            "/usr/share/doc",
            "/usr/share/licenses",
            "/usr/share",
            "/usr/lib",
        ]
        .iter()
        .any(|root| {
            dest.strip_prefix(root)
                .and_then(|rest| rest.strip_prefix('/'))
                .and_then(|rest| rest.split_once('/'))
                .is_some_and(|(first, below)| {
                    !below.is_empty() && self.own_names().iter().any(|n| n == first)
                })
        });
        let named = |dir: &str, names: &[String]| {
            dest.strip_prefix(dir)
                .and_then(|rest| rest.strip_prefix('/'))
                .is_some_and(|name| names.iter().any(|n| n == name))
        };
        // Man pages and completions under the binary's or package's name:
        // another command's would be sourced in its place.
        let own = [bin.to_owned(), pkg.clone()];
        let man = (1..=9).any(|n| {
            let pages: Vec<String> = own
                .iter()
                .flat_map(|o| [format!("{o}.{n}"), format!("{o}.{n}.gz")])
                .collect();
            named(&format!("/usr/share/man/man{n}"), &pages)
        });
        let completions = named("/usr/share/bash-completion/completions", &own)
            || named(
                "/usr/share/zsh/site-functions",
                &own.iter().map(|o| format!("_{o}")).collect::<Vec<_>>(),
            )
            || named(
                "/usr/share/fish/vendor_completions.d",
                &own.iter().map(|o| format!("{o}.fish")).collect::<Vec<_>>(),
            );
        clean_path(dest) && (inside || dest == format!("/etc/default/{pkg}") || man || completions)
    }

    /// Files the package always generates: recipe files must not take
    /// their place.
    fn generated_paths(&self) -> Vec<String> {
        let pkg = &self.package_name;
        vec![
            format!("/usr/bin/{}", self.binary_name()),
            format!("/usr/lib/systemd/system/{pkg}.service"),
            format!("/usr/lib/sysusers.d/{pkg}.conf"),
            format!("/usr/lib/tmpfiles.d/{pkg}.conf"),
            format!("/usr/share/doc/{pkg}/copyright"),
        ]
    }

    fn validate_service(&mut self) -> Result<(), InvalidRecipe> {
        let fail = |m: String| Err(InvalidRecipe(m));
        let stem = self.user_stem();
        if let Some(user) = &mut self.user {
            user.name = user.name.trim().to_owned();
            user.home = trimmed(user.home.take());
            // Its own name: an existing account (docker, shadow, www-data…)
            // would hand the service its rights.
            let own = user.name == stem
                || user
                    .name
                    .strip_prefix(&stem)
                    .is_some_and(|rest| rest.starts_with(['-', '_']));
            if !valid_user_name(&user.name) || !own || reserved_name(&user.name) {
                return fail(if valid_user_name(&stem) {
                    format!(
                        "user.name must be a lower case system user name: {stem}, or starting with {stem}- or {stem}_"
                    )
                } else {
                    format!(
                        "package {:?} cannot have a system user: its name does not make one (a letter first, at most 31 characters)",
                        self.package_name
                    )
                });
            }
            // `/usr/share/<user>/` and the like are its own too.
            if let Some(what) = shipped(&user.name) {
                return Err(shipped_name(
                    "user.name",
                    &user.name,
                    &user.name,
                    &what,
                    valid_user_name,
                ));
            }
        }
        if let Some(home) = self.user.as_ref().and_then(|u| u.home.clone())
            && home != "/"
            && home != "/nonexistent"
            && !self.owned(&home, &["/var/lib"])
        {
            return fail(format!(
                "user.home must be / or below /var/lib/{}",
                self.package_name
            ));
        }
        if self.directories.len() > MAX_RECIPE_PATHS || self.files.len() > MAX_RECIPE_PATHS {
            return fail(format!(
                "directories and files list at most {MAX_RECIPE_PATHS} entries each"
            ));
        }
        let mut directories = std::mem::take(&mut self.directories);
        for dir in &mut directories {
            dir.path = dir.path.trim().trim_end_matches('/').to_owned();
            dir.mode = trimmed(dir.mode.take());
            // A directory of its own: tmpfiles takes over an existing one
            // (mode and owner) at every boot.
            if !self.owned(&dir.path, DIRECTORY_ROOTS) {
                return fail(format!(
                    "directory {:?} must be the package's own, such as {}/{}",
                    dir.path, DIRECTORY_ROOTS[0], self.package_name
                ));
            }
            match dir.mode.as_deref().map(parse_mode) {
                Some(None) => {
                    return fail(format!(
                        "directory {:?}: mode must be octal, at most 0777",
                        dir.path
                    ));
                }
                Some(Some(mode)) if mode & 0o002 != 0 => {
                    return fail(format!(
                        "directory {:?}: others must not write in it",
                        dir.path
                    ));
                }
                _ => {}
            }
        }
        self.directories = directories;
        let generated = self.generated_paths();
        let mut files = std::mem::take(&mut self.files);
        for file in &mut files {
            file.source = file.source.trim().to_owned();
            file.destination = file.destination.trim().to_owned();
            file.mode = trimmed(file.mode.take());
            if !valid_line(&file.source, 500)
                || file.source.starts_with('/')
                || file.source.split('/').any(|s| s == "..")
            {
                return fail(format!(
                    "file source {:?} must be a relative path inside the archive",
                    file.source
                ));
            }
            let dest = file.destination.as_str();
            if !self.file_allowed(dest) || generated.iter().any(|g| g == dest) {
                return fail(format!(
                    "file destination {dest:?} must be the package's own: /etc/{0}/…, /etc/default/{0}, /usr/share/{0}/…, /usr/lib/{0}/…, its doc, licence, man pages or shell completions",
                    self.package_name
                ));
            }
            let etc = dest.starts_with("/etc/");
            if file.config && !etc {
                return fail(format!("configuration file {dest:?} must be below /etc"));
            }
            match file.mode.as_deref().map(parse_mode) {
                Some(None) => {
                    return fail(format!("file {dest:?}: mode must be octal, at most 0777"));
                }
                // Nobody but root writes it; nothing below /etc runs.
                Some(Some(mode)) if mode & 0o022 != 0 || etc && mode & 0o111 != 0 => {
                    return fail(format!(
                        "file {dest:?}: mode {mode:04o} lets others write it{}",
                        if etc { " or makes it executable" } else { "" }
                    ));
                }
                _ => {}
            }
        }
        let mut destinations: Vec<&str> = files.iter().map(|f| f.destination.as_str()).collect();
        destinations.sort_unstable();
        // Sorted, a path and one below it are neighbours.
        if destinations.windows(2).any(|w| {
            w[0] == w[1]
                || w[1]
                    .strip_prefix(w[0])
                    .is_some_and(|rest| rest.starts_with('/'))
        }) {
            return fail("each file destination must appear once, and not inside another".into());
        }
        self.files = files;
        if let Some(service) = &mut self.service {
            service.environment_file = trimmed(service.environment_file.take());
            service.working_directory = trimmed(service.working_directory.take());
            if service.arguments.len() > 64 || !service.arguments.iter().all(|a| valid_argument(a))
            {
                return fail(
                    "service.arguments must be at most 64 arguments without control characters"
                        .into(),
                );
            }
        }
        if self.service.is_some() && self.user.is_none() {
            return fail("a service needs a user: it never runs as root".into());
        }
        if self.service.is_some() && self.package_name.contains('+') {
            return fail(
                "a package with a service has no '+' in its name: systemd refuses it in unit names"
                    .into(),
            );
        }
        if let Some(service) = &self.service {
            if service
                .environment_file
                .as_deref()
                .is_some_and(|f| !self.file_allowed(f) || !f.starts_with("/etc/"))
            {
                return fail(format!(
                    "service.environmentFile must be /etc/default/{0} or below /etc/{0}",
                    self.package_name
                ));
            }
            // One the package creates: systemd stops at a missing one.
            if service
                .working_directory
                .as_deref()
                .is_some_and(|d| !self.created_directories().iter().any(|c| c.path == d))
            {
                return fail(format!(
                    "service.workingDirectory must be one of the package's directories (or the user's home), such as /var/lib/{}",
                    self.package_name
                ));
            }
        }
        Ok(())
    }

    /// Directories the package creates: those declared, and the user's home
    /// when it is under `/var/lib` and not declared.
    pub fn created_directories(&self) -> Vec<RecipeDirectory> {
        let mut dirs = self.directories.clone();
        if let Some(home) = self.user.as_ref().and_then(|u| u.home.as_deref())
            && under(home, &["/var/lib"])
            && !dirs.iter().any(|d| d.path == home)
        {
            dirs.push(RecipeDirectory {
                path: home.to_owned(),
                mode: None,
            });
        }
        dirs
    }

    /// The name the binary is installed under.
    pub fn binary_name(&self) -> &str {
        self.binary_name.as_deref().unwrap_or(&self.package_name)
    }

    /// The asset patterns, compiled once to match many names.
    pub fn matcher(&self) -> AssetMatcher {
        let verify = self.verify.clone().unwrap_or_default();
        AssetMatcher {
            inputs: self
                .assets
                .iter()
                .filter_map(|a| {
                    let formats: Vec<PackageFormat> =
                        a.formats.iter().filter_map(|f| f.parse().ok()).collect();
                    // Scoped to no known format (an unvalidated recipe): the
                    // input of nothing, not of every format.
                    if formats.is_empty() && !a.formats.is_empty() {
                        return None;
                    }
                    regex::Regex::new(&a.pattern).ok().map(|re| InputPattern {
                        re,
                        architecture: a.architecture.clone(),
                        formats,
                    })
                })
                .collect(),
            checksums: match verify.checksums_template() {
                Some(t) => Some(ChecksumsName::Template(NameTemplate {
                    prefix: t.prefix.to_owned(),
                    suffix: t.suffix.to_owned(),
                    stem: t.stem,
                })),
                None => verify
                    .checksums
                    .as_deref()
                    .and_then(|p| regex::Regex::new(p).ok())
                    .map(ChecksumsName::Pattern),
            },
            minisign: verify.minisign_key.is_some(),
            cosign: verify.cosign_key.is_some(),
            bundle: verify
                .sigstore
                .as_ref()
                .and_then(SigstoreCheck::template)
                .map(|t| NameTemplate {
                    prefix: t.prefix.to_owned(),
                    suffix: t.suffix.to_owned(),
                    stem: t.stem,
                }),
        }
    }

    /// The architecture whose pattern matches an asset name, if any.
    pub fn architecture_of(&self, asset_name: &str) -> Option<String> {
        self.matcher()
            .architecture_of(asset_name)
            .map(str::to_owned)
    }
}

/// One compiled asset pattern.
struct InputPattern {
    re: regex::Regex,
    architecture: String,
    /// Empty: every format without a pattern of its own.
    formats: Vec<PackageFormat>,
}

/// How `verify.checksums` names the checksum file.
enum ChecksumsName {
    /// The release's one checksum file.
    Pattern(regex::Regex),
    /// Each input's own: the input's name (or stem) in a template.
    Template(NameTemplate),
}

/// A file name template, owned: the file of a name is
/// `prefix + name (or its stem) + suffix`.
struct NameTemplate {
    prefix: String,
    suffix: String,
    stem: bool,
}

impl NameTemplate {
    /// Whether `asset_name` is the file of a name `named` accepts: as is,
    /// or with any extension `{stem}` drops (a bare binary keeps its name).
    fn names(&self, asset_name: &str, named: impl Fn(&str) -> bool) -> bool {
        asset_name
            .strip_prefix(self.prefix.as_str())
            .and_then(|rest| rest.strip_suffix(self.suffix.as_str()))
            .is_some_and(|middle| {
                named(middle)
                    || (self.stem
                        && ARCHIVE_EXTENSIONS.iter().any(|ext| {
                            named(&format!("{middle}{ext}"))
                                || named(&format!("{middle}{}", ext.to_ascii_uppercase()))
                        }))
            })
    }
}

/// Compiled asset patterns of a recipe.
pub struct AssetMatcher {
    inputs: Vec<InputPattern>,
    checksums: Option<ChecksumsName>,
    minisign: bool,
    cosign: bool,
    /// How `verify.sigstore` names the bundle of the signed file.
    bundle: Option<NameTemplate>,
}

/// The signature files the checks read: never a checksum file, even when
/// its pattern is not anchored.
const SIGNATURE_SUFFIXES: [&str; 2] = [".minisig", ".sig"];

impl AssetMatcher {
    /// Whether an asset is the release's checksum file, as `verify` names
    /// it.
    pub fn is_checksums(&self, asset_name: &str) -> bool {
        self.checksums_named(asset_name) && !self.is_bundle(asset_name)
    }

    /// Whether `verify.checksums` names an asset, whatever else it is.
    fn checksums_named(&self, asset_name: &str) -> bool {
        if SIGNATURE_SUFFIXES.iter().any(|s| asset_name.ends_with(s)) {
            return false;
        }
        match &self.checksums {
            None => false,
            Some(ChecksumsName::Pattern(re)) => re.is_match(asset_name),
            Some(ChecksumsName::Template(t)) => t.names(asset_name, |middle| self.wants(middle)),
        }
    }

    /// Whether an asset is the Sigstore bundle `verify.sigstore` names,
    /// of an input or a checksum file: never a checksum file itself, even
    /// when its pattern is not anchored.
    fn is_bundle(&self, asset_name: &str) -> bool {
        self.bundle.as_ref().is_some_and(|t| {
            t.names(asset_name, |middle| {
                self.wants(middle) || self.checksums_named(middle)
            })
        })
    }

    /// Whether the checks read an asset: the checksum file, or the
    /// signature or Sigstore bundle of the signed file (the checksum file
    /// if `verify` names one, the inputs otherwise). Never an input.
    pub fn wants_for_checks(&self, asset_name: &str) -> bool {
        if self.is_checksums(asset_name) {
            return true;
        }
        let signed = |name: &str| {
            if self.checksums.is_some() {
                self.is_checksums(name)
            } else {
                self.wants(name)
            }
        };
        (self.minisign && asset_name.strip_suffix(".minisig").is_some_and(signed))
            || (self.cosign && asset_name.strip_suffix(".sig").is_some_and(signed))
            || self
                .bundle
                .as_ref()
                .is_some_and(|t| t.names(asset_name, signed))
    }

    /// The architecture whose pattern matches an asset name, if any,
    /// whatever the format.
    pub fn architecture_of(&self, asset_name: &str) -> Option<&str> {
        self.inputs
            .iter()
            .find(|p| p.re.is_match(asset_name))
            .map(|p| p.architecture.as_str())
    }

    /// Whether `pattern` gives the input of `format` for its architecture:
    /// scoped to it, or for every format when no pattern of the
    /// architecture is scoped to it.
    fn applies(&self, pattern: &InputPattern, format: PackageFormat) -> bool {
        if pattern.formats.is_empty() {
            !self
                .inputs
                .iter()
                .any(|p| p.architecture == pattern.architecture && p.formats.contains(&format))
        } else {
            pattern.formats.contains(&format)
        }
    }

    /// The architecture an asset is the input of for `format`, if any.
    pub fn architecture_for(&self, asset_name: &str, format: PackageFormat) -> Option<&str> {
        self.inputs
            .iter()
            .find(|p| self.applies(p, format) && p.re.is_match(asset_name))
            .map(|p| p.architecture.as_str())
    }

    /// Whether a pattern gives `format` an input for `architecture`: if
    /// not, the format is not built there, by design.
    pub fn has_pattern(&self, architecture: &str, format: PackageFormat) -> bool {
        self.inputs
            .iter()
            .any(|p| p.architecture == architecture && self.applies(p, format))
    }

    /// The architectures of the recipe, in its order, once each.
    pub fn architectures(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for p in &self.inputs {
            if !out.contains(&p.architecture.as_str()) {
                out.push(&p.architecture);
            }
        }
        out
    }

    /// Whether any pattern matches an asset name.
    pub fn wants(&self, asset_name: &str) -> bool {
        self.architecture_of(asset_name).is_some()
    }
}

/// The upstream version of release `tag`: the leading `v` dropped, a
/// pre-release suffix sorted before the release (`1.2.3-rc1` →
/// `1.2.3~rc1`), characters Debian and RPM do not allow replaced.
pub fn upstream_version(tag: &str) -> String {
    let tag = tag.trim();
    let tag = tag
        .strip_prefix(['v', 'V'])
        .filter(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
        .unwrap_or(tag);
    let upstream: String = tag
        .replacen('-', "~", 1)
        .chars()
        .map(|c| match c {
            c if c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '~') => c,
            _ => '.',
        })
        .collect();
    if upstream.starts_with(|c: char| c.is_ascii_digit()) {
        upstream
    } else {
        format!("0~{upstream}")
    }
}

/// The Debian version of a package built from release `tag`, with the
/// package revision appended.
pub fn deb_version(tag: &str, revision: u32) -> String {
    format!("{}-{revision}", upstream_version(tag))
}

/// The version, revision aside, of a package of `format` built from
/// release `tag`: two tags with the same one would publish one name and
/// version twice.
pub fn format_version(format: PackageFormat, tag: &str) -> String {
    let upstream = upstream_version(tag);
    match format {
        PackageFormat::Alpine => alpine_version(&upstream),
        PackageFormat::Arch => arch_version(&upstream),
        _ => upstream,
    }
}

/// The RPM architecture of a Debian one, if RPM has it.
pub fn rpm_arch(debian: &str) -> Option<&'static str> {
    Some(match debian {
        "amd64" => "x86_64",
        "arm64" => "aarch64",
        "armhf" => "armv7hl",
        "i386" => "i686",
        "ppc64el" => "ppc64le",
        "riscv64" => "riscv64",
        "s390x" => "s390x",
        "all" => "noarch",
        _ => return None,
    })
}

/// The Arch Linux architecture of a Debian one, if Arch has it.
pub fn arch_arch(debian: &str) -> Option<&'static str> {
    Some(match debian {
        "amd64" => "x86_64",
        "arm64" => "aarch64",
        "armhf" => "armv7h",
        "i386" => "i686",
        "riscv64" => "riscv64",
        "all" => "any",
        _ => return None,
    })
}

/// The Alpine architecture of a Debian one, if Alpine has it.
pub fn alpine_arch(debian: &str) -> Option<&'static str> {
    Some(match debian {
        "amd64" => "x86_64",
        "arm64" => "aarch64",
        "armhf" => "armv7",
        "i386" => "x86",
        "ppc64el" => "ppc64le",
        "riscv64" => "riscv64",
        "s390x" => "s390x",
        "all" => "noarch",
        _ => return None,
    })
}

/// `upstream` (as [`upstream_version`] gives it) cut into the release
/// (`1.2.3`), its pre-release (after `~`, sorted before the release) and
/// its post-release (after `+`, sorted after it).
fn version_parts(upstream: &str) -> (&str, Option<&str>, Option<&str>) {
    let (main, pre) = match upstream.split_once('~') {
        Some((main, pre)) => (main, Some(pre)),
        None => (upstream, None),
    };
    let (release, post) = match main.split_once('+') {
        Some((release, post)) => (release, Some(post)),
        None => (main, None),
    };
    (
        release,
        pre.filter(|p| !p.is_empty()),
        post.filter(|p| !p.is_empty()),
    )
}

/// Letters, digits, `.` and `_` kept, anything else turned into `.`.
fn plain(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            c if c.is_ascii_alphanumeric() || c == '.' || c == '_' => c,
            _ => '.',
        })
        .collect()
}

/// The Arch Linux `pkgver` of `upstream`, sorted by pacman as Debian sorts
/// `upstream`: a pre-release is glued to the release, starting with a
/// letter (`1.2.3~rc1` → `1.2.3rc1`, `1.2.3~1` → `1.2.3pre1`, both before
/// `1.2.3`); a post-release follows a dot, starting with a digit
/// (`1.2.3+build5` → `1.2.3.0build5`, after `1.2.3`).
pub fn arch_version(upstream: &str) -> String {
    let (release, pre, post) = version_parts(upstream);
    // A part starting with a letter after a dot (`1.2.3.post7`) follows
    // the release for Debian: a digit first keeps it there for pacman.
    let mut out = plain(release)
        .split('.')
        .enumerate()
        .map(|(i, part)| match part.chars().next() {
            Some(c) if i > 0 && c.is_ascii_alphabetic() => format!("0{part}"),
            _ => part.to_owned(),
        })
        .collect::<Vec<_>>()
        .join(".");
    if let Some(post) = post {
        let lead = if post.starts_with(|c: char| c.is_ascii_digit()) {
            ""
        } else {
            "0"
        };
        out.push_str(&format!(".{lead}{}", plain(post)));
    }
    if let Some(pre) = pre {
        let lead = if pre.starts_with(|c: char| c.is_ascii_alphabetic()) {
            ""
        } else {
            "pre"
        };
        out.push_str(&format!("{lead}{}", plain(pre)));
    }
    out
}

/// An Alpine suffix for a pre- or post-release text: the suffix it names
/// (`rc.1` → `_rc1`, `beta2` → `_beta2`, `preview3` → `_pre3`), else
/// `fallback` (`_pre` before the release, `_p` after it).
fn alpine_suffix(text: &str, fallback: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let name = ["alpha", "beta", "pre", "rc"]
        .into_iter()
        .find(|n| lower.starts_with(n))
        .unwrap_or(fallback);
    alpine_numbered(name, &lower)
}

/// `_<name>` with the first number of `text`, then `_p` with each other
/// one (`release.1.2.3` → `_pre1_p2_p3`): no number is lost, and a longer
/// list sorts after its prefix, as for Debian.
fn alpine_numbered(name: &str, text: &str) -> String {
    let mut numbers = text
        .split(|c: char| !c.is_ascii_digit())
        .filter(|n| !n.is_empty());
    let mut out = format!("_{name}{}", numbers.next().unwrap_or(""));
    for n in numbers {
        out.push_str(&format!("_p{n}"));
    }
    out
}

/// The Alpine `pkgver` of `upstream` (without `-r<N>`), valid for apk:
/// numbers separated by dots, an optional letter, then suffixes. A
/// pre-release becomes `_alpha`, `_beta`, `_pre` or `_rc` with its
/// numbers (`1.2.3~rc.1` → `1.2.3_rc1`), a post-release `_p`
/// (`1.2.3+build5` → `1.2.3_p5`), like text the release part cannot hold
/// (`1.2.3.post7` → `1.2.3_p7`), which Debian also sorts after the
/// release.
pub fn alpine_version(upstream: &str) -> String {
    let (release, pre, post) = version_parts(upstream);
    let parts: Vec<&str> = release.split('.').collect();
    let mut numbers: Vec<String> = Vec::new();
    let mut letter = None;
    let mut rest: Option<String> = None;
    for (i, part) in parts.iter().enumerate() {
        let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
        let tail = &part[digits.len()..];
        if digits.is_empty() {
            rest = Some(parts[i..].join("."));
            break;
        }
        numbers.push(digits);
        let last = i + 1 == parts.len();
        match tail.as_bytes() {
            [] => {}
            [c] if c.is_ascii_lowercase() => {
                letter = Some(*c as char);
                if !last {
                    rest = Some(parts[i + 1..].join("."));
                }
                break;
            }
            _ => {
                rest = Some([&[tail], &parts[i + 1..]].concat().join("."));
                break;
            }
        }
    }
    if numbers.is_empty() {
        numbers.push("0".into());
    }
    let mut out = numbers.join(".");
    out.extend(letter);
    if let Some(pre) = pre {
        out.push_str(&alpine_suffix(pre, "pre"));
    }
    if let Some(rest) = &rest {
        out.push_str(&alpine_numbered("p", rest));
    }
    if let Some(post) = post {
        out.push_str(&alpine_suffix(post, "p"));
    }
    out
}

/// The `forge_asset_id` of the package of `format` for `architecture`
/// built with recipe `revision` from the raw asset whose SHA-256 is
/// `input`: a new upload of the same bytes is the same package, new bytes
/// are a new one, and the same bytes for two architectures (a script) are
/// two packages. Debian packages, built first, carry no format suffix.
pub fn built_asset_id(
    revision: u32,
    format: PackageFormat,
    architecture: &str,
    input: &str,
) -> String {
    match format {
        PackageFormat::Deb => format!("{BUILT_PREFIX}{revision}:{architecture}:{input}"),
        other => format!(
            "{BUILT_PREFIX}{revision}:{architecture}:{input}#{}",
            other.as_str()
        ),
    }
}

/// What a built asset id holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltId<'a> {
    pub revision: u32,
    pub architecture: &'a str,
    /// SHA-256 of the raw asset it was built from.
    pub input: &'a str,
}

/// Revision, architecture and input of a built asset id, without its
/// format suffix.
pub fn parse_built_id(id: &str) -> Option<BuiltId<'_>> {
    let rest = id.strip_prefix(BUILT_PREFIX)?;
    let mut parts = rest.splitn(3, ':');
    let revision = parts.next()?.parse().ok()?;
    let architecture = parts.next()?;
    let input = parts.next()?;
    Some(BuiltId {
        revision,
        architecture,
        input: ["#rpm", "#arch", "#alpine"]
            .iter()
            .find_map(|suffix| input.strip_suffix(suffix))
            .unwrap_or(input),
    })
}

impl Asset {
    /// Whether Forgeshelf built this package from a recipe.
    pub fn is_built(&self) -> bool {
        self.forge_asset_id.starts_with(BUILT_PREFIX)
    }

    /// Recipe revision, architecture and input SHA-256 of a built package.
    pub fn built_from(&self) -> Option<BuiltId<'_>> {
        parse_built_id(&self.forge_asset_id)
    }

    /// Storage key of a built package.
    pub fn built_storage_key(&self) -> Option<&str> {
        if !self.is_built() {
            return None;
        }
        self.download_url
            .strip_prefix(BUILT_PREFIX)
            .filter(|key| is_built_key(key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tags in Debian order, with their Arch and Alpine versions: the same
    /// order for pacman's `vercmp` and `apk version -t`.
    const VERSIONS: [(&str, &str, &str); 10] = [
        ("nightly", "0nightly", "0_pre"),
        ("v1.2.3-beta", "1.2.3beta", "1.2.3_beta"),
        ("v1.2.3-preview1", "1.2.3preview1", "1.2.3_pre1"),
        ("v1.2.3-rc1", "1.2.3rc1", "1.2.3_rc1"),
        ("v1.2.3-rc.2", "1.2.3rc.2", "1.2.3_rc2"),
        ("v1.2.3", "1.2.3", "1.2.3"),
        ("v1.2.3+build5", "1.2.3.0build5", "1.2.3_p5"),
        ("1.2.3.post7", "1.2.3.0post7", "1.2.3_p7"),
        ("v1.2.4", "1.2.4", "1.2.4"),
        ("v2024.01.02", "2024.01.02", "2024.01.02"),
    ];

    /// Versions valid for pacman and apk, not ordered with the above
    /// (Debian sorts `-1` before `-beta`, pacman and apk after it).
    const OTHER_VERSIONS: [(&str, &str, &str); 3] = [
        ("v1.2.3-1", "1.2.3pre1", "1.2.3_pre1"),
        ("1.2.3a", "1.2.3a", "1.2.3a"),
        ("1.2.3a.post7", "1.2.3a.0post7", "1.2.3a_p7"),
    ];

    /// Tags differing only after their first number keep distinct Alpine
    /// versions, in Debian order.
    #[test]
    fn alpine_versions_keep_every_number() {
        for (tag, alpine) in [
            ("release-1.2.3", "0_pre1_p2_p3"),
            ("release-1.2.4", "0_pre1_p2_p4"),
            ("nightly-2024-01-05", "0_pre2024_p01_p05"),
            ("nightly-2024-01-06", "0_pre2024_p01_p06"),
            ("v1.2.3-rc.1.2", "1.2.3_rc1_p2"),
            ("v1.2.3+build5.6", "1.2.3_p5_p6"),
            ("1.2.3.post7.1", "1.2.3_p7_p1"),
        ] {
            assert_eq!(alpine_version(&upstream_version(tag)), alpine, "{tag}");
        }
    }

    #[test]
    fn format_versions_follow_the_format() {
        assert_eq!(
            format_version(PackageFormat::Deb, "v1.2.3-rc1"),
            "1.2.3~rc1"
        );
        assert_eq!(
            format_version(PackageFormat::Rpm, "v1.2.3-rc1"),
            "1.2.3~rc1"
        );
        assert_eq!(
            format_version(PackageFormat::Arch, "v1.2.3-rc1"),
            "1.2.3rc1"
        );
        assert_eq!(
            format_version(PackageFormat::Alpine, "v1.2.3-rc1"),
            "1.2.3_rc1"
        );
        // Distinct for Debian, one version for Alpine.
        assert_eq!(
            format_version(PackageFormat::Alpine, "1.2.3-RC1"),
            format_version(PackageFormat::Alpine, "1.2.3-rc1")
        );
    }

    #[test]
    fn arch_and_alpine_versions_keep_debian_order() {
        for (tag, arch, alpine) in VERSIONS.into_iter().chain(OTHER_VERSIONS) {
            let upstream = upstream_version(tag);
            assert_eq!(arch_version(&upstream), arch, "{tag}");
            assert_eq!(alpine_version(&upstream), alpine, "{tag}");
        }
    }

    #[test]
    fn check_files_are_named_by_verify_and_never_inputs() {
        let mut recipe: Recipe = serde_json::from_value(serde_json::json!({
            "packageName": "tool",
            "license": "MIT",
            "binaryName": "tool",
            "assets": [{ "pattern": "linux_amd64", "architecture": "amd64" }],
        }))
        .unwrap();
        assert!(!recipe.wants_for_checks("SHA256SUMS"));
        recipe.verify = Some(Verify {
            checksums: Some("SHA256SUMS".into()),
            minisign_key: Some("RW".into()),
            cosign_key: None,
            ..Default::default()
        });
        let m = recipe.matcher();
        assert!(m.is_checksums("SHA256SUMS"));
        // An unanchored pattern does not take the signature for the sums.
        assert!(!m.is_checksums("SHA256SUMS.minisig"));
        assert!(m.wants_for_checks("SHA256SUMS.minisig"));
        // No cosign key: no cosign signature.
        assert!(!m.wants_for_checks("SHA256SUMS.sig"));
        // The checksum file is signed, not the input.
        assert!(!m.wants_for_checks("tool_linux_amd64.tar.gz.minisig"));
        recipe.verify = Some(Verify {
            checksums: None,
            minisign_key: None,
            cosign_key: Some("pem".into()),
            ..Default::default()
        });
        let m = recipe.matcher();
        assert!(m.wants_for_checks("tool_linux_amd64.tar.gz.sig"));
        assert!(!m.wants_for_checks("other.sig"));
    }

    #[test]
    fn verify_is_checked_and_trimmed() {
        let base = || -> Recipe {
            serde_json::from_value(serde_json::json!({
                "packageName": "tool",
                "license": "MIT",
                "binaryName": "tool",
                "assets": [{ "pattern": "linux_amd64", "architecture": "amd64" }],
            }))
            .unwrap()
        };
        let with = |verify: Verify| {
            let mut r = base();
            r.verify = Some(verify);
            r.validated().map(|r| r.verify)
        };
        let key = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
        assert_eq!(
            with(Verify {
                checksums: Some(" ^SUMS$ ".into()),
                ..Verify::default()
            })
            .unwrap(),
            Some(Verify {
                checksums: Some("^SUMS$".into()),
                ..Verify::default()
            })
        );
        assert_eq!(
            with(Verify {
                checksums: Some("  ".into()),
                ..Verify::default()
            })
            .unwrap(),
            None
        );
        assert!(
            with(Verify {
                checksums: Some("(".into()),
                ..Verify::default()
            })
            .is_err()
        );
        assert!(
            with(Verify {
                minisign_key: Some(key.into()),
                ..Verify::default()
            })
            .is_ok()
        );
        assert!(
            with(Verify {
                minisign_key: Some(key[1..].into()),
                ..Verify::default()
            })
            .is_err()
        );
        assert!(
            with(Verify {
                cosign_key: Some("not a key".into()),
                ..Verify::default()
            })
            .is_err()
        );
    }

    fn keyless_recipe(verify: serde_json::Value) -> Result<Recipe, InvalidRecipe> {
        serde_json::from_value::<Recipe>(serde_json::json!({
            "packageName": "tool",
            "license": "MIT",
            "binaryName": "tool",
            "assets": [{ "pattern": "linux_amd64", "architecture": "amd64" }],
            "verify": verify,
        }))
        .unwrap()
        .validated()
    }

    #[test]
    fn only_tag_bound_checks_bind_the_file_to_the_release() {
        let ok = |v: serde_json::Value| keyless_recipe(v).unwrap().verify.unwrap();
        const KEY: &str = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
        const WORKFLOW: &str = ".github/workflows/release.yml";
        const IDENTITY: &str = "https://github.com/o/r/.github/workflows/release.yml@refs";
        for (verify, bound) in [
            (serde_json::json!({ "checksums": "^SHA256SUMS$" }), false),
            (serde_json::json!({ "minisignKey": KEY }), false),
            (
                serde_json::json!({ "minisignKey": KEY, "minisignTag": true }),
                true,
            ),
            (
                serde_json::json!({ "attestation": { "workflow": WORKFLOW } }),
                false,
            ),
            (
                serde_json::json!({ "attestation": { "workflow": WORKFLOW, "ref": "refs/heads/main" } }),
                false,
            ),
            (
                serde_json::json!({ "attestation": { "workflow": WORKFLOW, "ref": "refs/tags/{tag}" } }),
                true,
            ),
            (
                serde_json::json!({ "sigstore": { "bundle": "{asset}.bundle", "identity": format!("{IDENTITY}/heads/main") } }),
                false,
            ),
            (
                serde_json::json!({ "sigstore": { "bundle": "{asset}.bundle", "identity": format!("{IDENTITY}/tags/{{tag}}") } }),
                true,
            ),
            (
                serde_json::json!({ "sigstore": { "bundle": "{asset}.bundle", "identity": "https://github.com/o/r/refs/tags/{tag}/release.yml@refs/heads/main" } }),
                false,
            ),
        ] {
            assert_eq!(ok(verify.clone()).bound_to_tag(), bound, "{verify}");
        }
        assert_eq!(
            keyless_recipe(serde_json::json!({ "checksums": "^S$", "minisignTag": true }))
                .unwrap_err()
                .0,
            "verify.minisignTag needs verify.minisignKey"
        );
        let v = ok(serde_json::json!({ "minisignKey": KEY }));
        assert_eq!(
            serde_json::to_value(&v).unwrap(),
            serde_json::json!({ "minisignKey": KEY })
        );
    }

    #[test]
    fn keyless_checks_are_parsed_trimmed_and_checked() {
        let ok = |v: serde_json::Value| keyless_recipe(v).unwrap().verify.unwrap();
        let err = |v: serde_json::Value| keyless_recipe(v).unwrap_err().0;

        // An attestation alone is a check; its workflow is required, the
        // rest defaults.
        const RELEASE: &str = ".github/workflows/release.yml";
        assert!(
            err(serde_json::json!({ "attestation": {} }))
                .starts_with("verify.attestation.workflow is required")
        );
        assert!(
            err(serde_json::json!({ "attestation": { "workflow": "  " } }))
                .starts_with("verify.attestation.workflow is required")
        );
        let v = ok(serde_json::json!({ "attestation": { "workflow": RELEASE } }));
        assert_eq!(
            v.attestation,
            Some(AttestationCheck {
                workflow: Some(RELEASE.into()),
                ..Default::default()
            })
        );
        assert!(!v.signed() && v.checks_anything());
        assert_eq!(
            serde_json::to_value(&v).unwrap(),
            serde_json::json!({ "attestation": { "workflow": RELEASE } })
        );
        let v = ok(serde_json::json!({ "attestation": {
            "repository": " astral-sh/uv ",
            "workflow": ".github/workflows/release.yml",
            "ref": "refs/tags/{tag}",
        }}));
        let a = v.attestation.unwrap();
        assert_eq!(a.repository.as_deref(), Some("astral-sh/uv"));
        assert_eq!(a.ref_for("0.14.0").as_deref(), Some("refs/tags/0.14.0"));
        assert_eq!(
            serde_json::to_value(&a).unwrap()["ref"],
            serde_json::json!("refs/tags/{tag}")
        );
        // Unknown keys are refused, as everywhere in a recipe.
        assert!(
            serde_json::from_value::<Verify>(
                serde_json::json!({ "attestation": { "branch": "main" } })
            )
            .is_err()
        );
        for (field, value) in [
            ("repository", "uv"),
            ("repository", "astral-sh/uv/extra"),
            ("repository", "../uv"),
            ("workflow", "release.yml"),
            ("workflow", ".github/workflows/release.sh"),
            ("workflow", ".github/workflows/../x.yml"),
            ("workflow", ".github/workflows/release.yml@refs/heads/main"),
            ("ref", "main"),
            ("ref", "refs/tags/{version}"),
            ("ref", "refs/heads/a b"),
        ] {
            let mut attestation = serde_json::json!({ "workflow": RELEASE });
            attestation[field] = value.into();
            let message = err(serde_json::json!({ "attestation": attestation }));
            assert!(
                message.starts_with(&format!("verify.attestation.{field}")),
                "{field}={value}: {message}"
            );
        }

        // Keyless cosign: a bundle template and an exact identity.
        let v = ok(serde_json::json!({ "sigstore": {
            "bundle": " {asset}.sigstore.json ",
            "identity": " https://github.com/o/tool/.github/workflows/release.yml@refs/heads/main ",
        }}));
        let check = v.sigstore.as_ref().unwrap();
        assert!(v.signed());
        assert_eq!(check.bundle, "{asset}.sigstore.json");
        assert_eq!(check.issuer(), GITHUB_ACTIONS_ISSUER);
        let v = ok(serde_json::json!({ "sigstore": {
            "bundle": "{stem}.bundle",
            "identity": "keyless@projectsigstore.iam.gserviceaccount.com",
            "issuer": "https://accounts.google.com",
        }}));
        assert_eq!(v.sigstore.unwrap().issuer(), "https://accounts.google.com");
        // The identity is required: keyless without one proves nothing.
        assert!(
            serde_json::from_value::<Verify>(
                serde_json::json!({ "sigstore": { "bundle": "{asset}.sigstore.json" } })
            )
            .is_err()
        );
        let bundle = |b: &str| {
            err(serde_json::json!({ "sigstore": { "bundle": b, "identity": "https://x.test/a" } }))
        };
        for b in [
            "sigstore.json",
            "{asset}",
            "dir/{asset}.json",
            "{asset}.sig",
            "{asset}.tar.gz",
            "^{asset}$",
            "{asset}{stem}.json",
        ] {
            assert!(bundle(b).starts_with("verify.sigstore.bundle"), "{b}");
        }
        assert!(
            err(serde_json::json!({
                "checksums": "{asset}.json",
                "sigstore": { "bundle": "{asset}.json", "identity": "https://x.test/a" },
            }))
            .starts_with("verify.sigstore.bundle")
        );
        let identity = |i: &str| {
            err(
                serde_json::json!({ "sigstore": { "bundle": "{asset}.sigstore.json", "identity": i } }),
            )
        };
        for i in [
            "",
            "  ",
            "release.yml",
            "https://",
            "a b@example.org",
            // `{tag}` once at most, and no other placeholder.
            "https://x.test/{tag}/{tag}",
            "https://x.test/{version}",
            "https://x.test/{tag",
            "{tag}",
        ] {
            assert!(identity(i).starts_with("verify.sigstore.identity"), "{i:?}");
        }
        // `{tag}` stands for the release's tag.
        let v = ok(serde_json::json!({ "sigstore": {
            "bundle": "{asset}.sigstore.json",
            "identity": "https://github.com/o/tool/.github/workflows/release.yml@refs/tags/{tag}",
        }}));
        let check = v.sigstore.unwrap();
        assert_eq!(
            check.identity_for("v1.2.0"),
            "https://github.com/o/tool/.github/workflows/release.yml@refs/tags/v1.2.0"
        );
        assert_eq!(
            check.identity,
            "https://github.com/o/tool/.github/workflows/release.yml@refs/tags/{tag}"
        );
        // An email identity never comes from GitHub Actions: say whose.
        assert!(identity("me@example.org").starts_with("verify.sigstore.issuer is required"));
        assert!(
            err(serde_json::json!({ "sigstore": {
                "bundle": "{asset}.sigstore.json",
                "identity": "me@example.org",
                "issuer": "http://accounts.google.com",
            }}))
            .starts_with("verify.sigstore.issuer must")
        );
    }

    #[test]
    fn sigstore_bundles_are_kept_for_the_checks_and_never_inputs() {
        let matcher = |verify: serde_json::Value| keyless_recipe(verify).unwrap().matcher();
        // The input is signed.
        let m = matcher(serde_json::json!({ "sigstore": {
            "bundle": "{asset}.sigstore.json",
            "identity": "https://x.test/a",
        }}));
        assert!(m.wants_for_checks("tool_linux_amd64.tar.gz.sigstore.json"));
        assert!(!m.wants_for_checks("tool_darwin_amd64.tar.gz.sigstore.json"));
        assert!(!m.wants_for_checks("tool_linux_amd64.tar.gz"));
        // The checksum file is signed: its bundle, never taken for it even
        // with a pattern that is not anchored, nor the input's.
        let m = matcher(serde_json::json!({
            "checksums": "checksums\\.txt",
            "sigstore": { "bundle": "{asset}.sigstore.json", "identity": "https://x.test/a" },
        }));
        assert!(m.is_checksums("tool_1.0_checksums.txt"));
        assert!(!m.is_checksums("tool_1.0_checksums.txt.sigstore.json"));
        assert!(m.wants_for_checks("tool_1.0_checksums.txt.sigstore.json"));
        assert!(!m.wants_for_checks("tool_linux_amd64.tar.gz.sigstore.json"));
        // `{stem}`: named after the input without its extension.
        let m = matcher(serde_json::json!({ "sigstore": {
            "bundle": "{stem}.bundle",
            "identity": "https://x.test/a",
        }}));
        assert!(m.wants_for_checks("tool_linux_amd64.bundle"));
        assert!(!m.wants_for_checks("tool_darwin_amd64.bundle"));
        // An attestation needs no asset.
        let m = matcher(
            serde_json::json!({ "attestation": { "workflow": ".github/workflows/release.yml" } }),
        );
        assert!(!m.wants_for_checks("tool_linux_amd64.tar.gz.sigstore.json"));
    }

    #[test]
    fn a_pattern_scoped_to_formats_gives_their_input() {
        let mut r = recipe();
        r.assets.push(RecipeAsset {
            pattern: r"linux_amd64_musl\.tar\.gz$".into(),
            architecture: " amd64 ".into(),
            formats: vec![" alpine ".into(), "arch".into(), "alpine".into()],
        });
        let r = r.validated().unwrap();
        assert_eq!(r.assets[2].formats, ["arch", "alpine"]);
        let m = r.matcher();
        assert_eq!(m.architectures(), ["amd64", "arm64"]);
        let glibc = "tool_1.0_linux_amd64.tar.gz";
        let musl = "tool_1.0_linux_amd64_musl.tar.gz";
        for format in [PackageFormat::Deb, PackageFormat::Rpm] {
            assert_eq!(m.architecture_for(glibc, format), Some("amd64"));
            assert_eq!(m.architecture_for(musl, format), None);
        }
        for format in [PackageFormat::Arch, PackageFormat::Alpine] {
            assert_eq!(m.architecture_for(glibc, format), None);
            assert_eq!(m.architecture_for(musl, format), Some("amd64"));
        }
        // arm64 has no scoped pattern: its own serves every format.
        assert_eq!(
            m.architecture_for("tool_1.0_linux_arm64.tar.gz", PackageFormat::Alpine),
            Some("arm64")
        );

        fn scoped(formats: &'static [&'static str]) -> impl Fn(&mut Recipe) {
            move |r: &mut Recipe| {
                r.assets.push(RecipeAsset {
                    pattern: "musl".into(),
                    architecture: "amd64".into(),
                    formats: formats.iter().map(|f| (*f).into()).collect(),
                });
            }
        }
        rejects(scoped(&["apk"]), "among deb, rpm, arch and alpine");
        rejects(
            |r| {
                scoped(&["alpine"])(r);
                scoped(&["rpm", "alpine"])(r);
            },
            "once per format",
        );
        rejects(
            |r| {
                for f in ["deb", "rpm", "arch", "alpine"] {
                    r.assets.push(RecipeAsset {
                        pattern: format!("{f}_amd64"),
                        architecture: "amd64".into(),
                        formats: vec![f.into()],
                    });
                }
            },
            "never used",
        );
        // Unvalidated, a pattern scoped to unknown formats serves none.
        let mut odd = recipe();
        odd.assets[0].formats = vec!["apk".into()];
        let m = odd.matcher();
        assert_eq!(
            m.architecture_for("tool_1.0_linux_amd64.tar.gz", PackageFormat::Deb),
            None
        );
        assert!(!m.has_pattern("amd64", PackageFormat::Deb));
        // A scoped pattern alone for an architecture is fine: the other
        // formats have no input there.
        let mut alone = recipe();
        alone.assets[1].formats = vec!["alpine".into()];
        assert!(alone.validated().is_ok());
    }

    #[test]
    fn a_checksum_file_template_names_each_input_s_own() {
        let mut r = recipe();
        r.verify = Some(Verify {
            checksums: Some(" {asset}.sha256sum ".into()),
            minisign_key: Some("RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3".into()),
            cosign_key: None,
            ..Default::default()
        });
        let r = r.validated().unwrap();
        let verify = r.verify.as_ref().unwrap();
        assert_eq!(
            verify.checksums_template(),
            Some(ChecksumsTemplate {
                prefix: "",
                suffix: ".sha256sum",
                stem: false
            })
        );
        let m = r.matcher();
        assert!(m.is_checksums("tool_1.0_linux_amd64.tar.gz.sha256sum"));
        assert!(!m.is_checksums("tool_1.0_darwin_amd64.tar.gz.sha256sum"));
        assert!(!m.is_checksums("tool_1.0_linux_amd64.tar.gz"));
        assert!(m.wants_for_checks("tool_1.0_linux_amd64.tar.gz.sha256sum.minisig"));
        assert!(!m.wants_for_checks("tool_1.0_linux_amd64.tar.gz.minisig"));
        // zellij's: named after the archive without its extension.
        let mut stem = r.clone();
        stem.verify.as_mut().unwrap().checksums = Some("{stem}.sha256sum".into());
        let m = stem.clone().validated().unwrap().matcher();
        assert!(m.is_checksums("tool_1.0_linux_amd64.sha256sum"));
        assert!(!m.is_checksums("tool_1.0_darwin_amd64.sha256sum"));
        assert_eq!(
            asset_stem("tool_1.0_linux_amd64.tar.gz"),
            "tool_1.0_linux_amd64"
        );
        assert_eq!(asset_stem("tool.ZIP"), "tool");
        // An upper case extension the input pattern asks for.
        let mut upper = stem.clone();
        upper.assets[0].pattern = r"linux_amd64\.TAR\.GZ$".into();
        assert!(
            upper
                .validated()
                .unwrap()
                .matcher()
                .is_checksums("tool_linux_amd64.sha256sum")
        );
        assert_eq!(asset_stem("tool-linux-amd64"), "tool-linux-amd64");
        for bad in [
            "{asset}",
            "{stem}",
            "sums/{asset}.sha256",
            "{asset}.{asset}",
            "{asset}.{stem}",
            "{asset}\n.sha256",
            "{asset}.sig",
            "{stem}.minisig",
            "^{asset}\\.sha256$",
            "{stem}.tar.gz",
            "{stem}.ZIP",
        ] {
            let mut r = recipe();
            r.verify = Some(Verify {
                checksums: Some(bad.into()),
                ..Verify::default()
            });
            let err = r.validated().unwrap_err();
            assert!(err.0.contains("{asset}.sha256sum"), "{bad:?}: {err}");
        }
    }

    #[test]
    fn distribution_architectures_and_built_ids() {
        assert_eq!(arch_arch("amd64"), Some("x86_64"));
        assert_eq!(arch_arch("all"), Some("any"));
        assert_eq!(arch_arch("s390x"), None);
        assert_eq!(alpine_arch("armhf"), Some("armv7"));
        assert_eq!(alpine_arch("all"), Some("noarch"));
        assert_eq!(alpine_arch("mips64el"), None);
        for suffix in ["", "#rpm", "#arch", "#alpine"] {
            let id = format!("built:3:amd64:{}{suffix}", "a".repeat(64));
            let parsed = parse_built_id(&id).unwrap();
            assert_eq!((parsed.revision, parsed.architecture), (3, "amd64"), "{id}");
            assert_eq!(parsed.input, "a".repeat(64));
        }
    }

    fn recipe() -> Recipe {
        Recipe {
            package_name: " tool ".into(),
            description: Some(" A tool\n\nLonger text. ".into()),
            license: Some("MIT".into()),
            homepage: Some("https://example.org".into()),
            maintainer: None,
            binary_name: Some(" ".into()),
            binary_path: Some("tool-*/tool".into()),
            assets: vec![
                RecipeAsset {
                    pattern: r"linux_amd64\.tar\.gz$".into(),
                    architecture: "amd64".into(),
                    formats: vec![],
                },
                RecipeAsset {
                    pattern: r"linux_arm64\.tar\.gz$".into(),
                    architecture: "arm64".into(),
                    formats: vec![],
                },
            ],
            depends: vec!["libc6 (>= 2.34)".into(), " ".into()],
            conflicts: vec![],
            rpm_requires: vec![],
            rpm_conflicts: vec![],
            arch_depends: vec![],
            arch_conflicts: vec![],
            alpine_depends: vec![],
            alpine_conflicts: vec![],
            verify: None,
            user: None,
            service: None,
            directories: vec![],
            files: vec![],
        }
    }

    fn rejects(change: impl FnOnce(&mut Recipe), message: &str) {
        let mut r = recipe();
        change(&mut r);
        let err = r.validated().unwrap_err();
        assert!(err.0.contains(message), "{err} should mention {message:?}");
    }

    #[test]
    fn validation_trims_and_keeps_good_recipes() {
        let r = recipe().validated().unwrap();
        assert_eq!(r.package_name, "tool");
        assert_eq!(r.description.as_deref(), Some("A tool\n\nLonger text."));
        assert_eq!(r.binary_name, None);
        assert_eq!(r.binary_name(), "tool");
        assert_eq!(r.depends, vec!["libc6 (>= 2.34)"]);
        assert_eq!(
            r.architecture_of("tool_1.0_linux_arm64.tar.gz").as_deref(),
            Some("arm64")
        );
        assert!(!r.matcher().wants("tool_1.0_darwin_arm64.tar.gz"));
    }

    #[test]
    fn validation_rejects_bad_fields() {
        rejects(|r| r.package_name = "Tool".into(), "packageName");
        rejects(|r| r.package_name = "a".into(), "packageName");
        rejects(|r| r.assets.clear(), "assets");
        rejects(|r| r.assets[0].pattern = "(".into(), "not a valid regex");
        rejects(|r| r.assets[1].architecture = "amd64".into(), "once");
        rejects(
            |r| r.assets[0].architecture = "x86-64".into(),
            "Debian names",
        );
        rejects(|r| r.binary_name = Some("../sh".into()), "binaryName");
        rejects(
            |r| r.binary_path = Some("../etc/passwd".into()),
            "binaryPath",
        );
        rejects(|r| r.binary_path = Some("/bin/sh".into()), "binaryPath");
        rejects(|r| r.homepage = Some("ftp://x".into()), "homepage");
        rejects(
            |r| r.maintainer = Some("a\nPackage: evil".into()),
            "maintainer",
        );
        rejects(|r| r.depends = vec!["a, b".into()], "depends");
        rejects(|r| r.depends = vec!["foo (>= 1".into()], "depends");
        rejects(|r| r.depends = vec!["libc6 (=> 2)".into()], "depends");
        rejects(|r| r.depends = vec!["| |".into()], "depends");
        rejects(|r| r.depends = vec!["(>> )".into()], "depends");
        rejects(|r| r.depends = vec!["a (>= 1:)".into()], "depends");
        rejects(|r| r.depends = vec!["a (>= 1-)".into()], "depends");
        rejects(|r| r.depends = vec!["a (= 1::2)".into()], "depends");
        rejects(|r| r.depends = vec!["a (= x:2)".into()], "depends");
        rejects(|r| r.assets[0].pattern = "a".repeat(257), "pattern");
        rejects(|r| r.conflicts = vec!["a\nb".into()], "conflicts");
        rejects(|r| r.description = Some("a\rb".into()), "description");
    }

    #[test]
    fn relations_are_what_debian_parses() {
        for good in [
            "libc6",
            "libc6 (>= 2.34)",
            "libc6(>=2.34)",
            "libc6:amd64 (= 1:2.3-1)",
            "musl | libc6 (<< 3)",
            "ca-certificates",
        ] {
            assert!(valid_relation(good), "{good}");
        }
    }

    #[test]
    fn versions_come_from_the_tag() {
        assert_eq!(deb_version("v1.2.3", 1), "1.2.3-1");
        assert_eq!(deb_version("1.2.3-rc1", 2), "1.2.3~rc1-2");
        assert_eq!(
            deb_version("v2.0.0-beta.1+build_7", 1),
            "2.0.0~beta.1+build.7-1"
        );
        assert_eq!(deb_version("nightly", 1), "0~nightly-1");
        assert_eq!(deb_version("version-3", 1), "0~version~3-1");
    }

    #[test]
    fn built_assets_carry_their_revision_and_input() {
        let asset = Asset {
            id: Uuid::nil(),
            forge_asset_id: built_asset_id(3, crate::model::PackageFormat::Rpm, "amd64", "12345"),
            name: "tool_1.0-3_amd64.deb".into(),
            size: 1,
            sha256: "ab".repeat(32),
            sha256_claimed: false,
            download_url: format!("{BUILT_PREFIX}built/ab/{}", "ab".repeat(32)),
            content_type: None,
            format: crate::model::PackageFormat::Deb,
        };
        assert!(asset.is_built());
        assert_eq!(
            asset.built_from(),
            Some(BuiltId {
                revision: 3,
                architecture: "amd64",
                input: "12345"
            })
        );
        assert_eq!(
            asset.built_storage_key(),
            Some(format!("built/ab/{}", "ab".repeat(32)).as_str())
        );
    }

    #[test]
    fn only_built_package_keys_are_built_keys() {
        let sha = "ab".repeat(32);
        assert!(is_built_key(&format!("built/ab/{sha}")));
        for bad in [
            format!("built/cd/{sha}"),
            format!("built/AB/{}", sha.to_uppercase()),
            format!("built/ab/{sha}/x"),
            format!("built/ab/../../packages/ab/{sha}"),
            format!("packages/ab/{sha}"),
            format!("built/ab/{}", &sha[..63]),
            "built/ab/".into(),
            String::new(),
        ] {
            assert!(!is_built_key(&bad), "{bad}");
        }
        let mut asset = Asset {
            id: Uuid::nil(),
            forge_asset_id: built_asset_id(1, crate::model::PackageFormat::Deb, "amd64", "1"),
            name: "tool.deb".into(),
            size: 1,
            sha256: sha.clone(),
            sha256_claimed: false,
            download_url: format!("{BUILT_PREFIX}built/../signing/key"),
            content_type: None,
            format: crate::model::PackageFormat::Deb,
        };
        assert_eq!(asset.built_storage_key(), None);
        asset.download_url = format!("{BUILT_PREFIX}built/ab/{sha}");
        asset.forge_asset_id = "12345".into();
        assert_eq!(asset.built_storage_key(), None, "not a built asset");
    }

    fn service_recipe() -> Recipe {
        let mut r = recipe();
        r.user = Some(SystemUser {
            name: " tool ".into(),
            home: Some("/var/lib/tool".into()),
        });
        r.service = Some(Service {
            arguments: vec!["--config".into(), "/etc/tool/config.toml".into()],
            environment_file: Some("/etc/default/tool".into()),
            working_directory: Some("/var/lib/tool".into()),
            restart: Restart::Always,
            enable: true,
            restart_on_upgrade: true,
        });
        r.directories = vec![RecipeDirectory {
            path: "/var/log/tool/".into(),
            mode: Some("0750".into()),
        }];
        r.files = vec![RecipeFile {
            source: "tool-*/config.toml".into(),
            destination: "/etc/tool/config.toml".into(),
            mode: None,
            config: true,
        }];
        r
    }

    #[test]
    fn services_users_directories_and_files_are_checked() {
        let r = service_recipe().validated().unwrap();
        assert_eq!(r.user.as_ref().unwrap().name, "tool");
        assert_eq!(r.directories[0].path, "/var/log/tool");
        let created: Vec<String> = r
            .created_directories()
            .into_iter()
            .map(|d| d.path)
            .collect();
        assert_eq!(created, ["/var/log/tool", "/var/lib/tool"]);

        let rejects = |change: fn(&mut Recipe), message: &str| {
            let mut r = service_recipe();
            change(&mut r);
            let err = r.validated().unwrap_err();
            assert!(err.0.contains(message), "{err} should mention {message:?}");
        };
        rejects(
            |r| r.user.as_mut().unwrap().name = "root".into(),
            "user.name",
        );
        rejects(
            |r| r.user.as_mut().unwrap().name = "Tool".into(),
            "user.name",
        );
        // Existing accounts would hand the service their rights.
        rejects(
            |r| r.user.as_mut().unwrap().name = "docker".into(),
            "user.name",
        );
        rejects(
            |r| r.user.as_mut().unwrap().name = "toolbox".into(),
            "user.name",
        );
        rejects(
            |r| r.user.as_mut().unwrap().home = Some("/var/lib/dpkg".into()),
            "user.home",
        );
        // tmpfiles would take over system directories at every boot.
        for path in [
            "/usr/bin",
            "/etc/systemd/system",
            "/etc/sudoers.d",
            "/var/lib/dpkg",
            "/var/lib/../etc",
            "/var/lib",
            "/run/systemd/system",
        ] {
            let mut r = service_recipe();
            r.directories[0].path = path.into();
            let err = r.validated().unwrap_err();
            assert!(err.0.contains("package's own"), "{path}: {err}");
        }
        rejects(
            |r| r.directories[0].mode = Some("0777".into()),
            "others must not write",
        );
        rejects(|r| r.directories[0].mode = Some("4755".into()), "mode");
        rejects(|r| r.directories[0].mode = Some("rwx".into()), "mode");
        // Places the system reads as instructions, run as root.
        for dest in [
            "/usr/bin/tool",
            "/etc/sudoers.d/tool",
            "/etc/cron.d/tool",
            "/etc/ld.so.preload",
            "/etc/apt/apt.conf.d/99tool",
            "/usr/lib/systemd/system-generators/tool",
            "/usr/lib/tmpfiles.d/x.conf",
            "/usr/lib/sysusers.d/x.conf",
            "/usr/lib/udev/rules.d/99-tool.rules",
            "/usr/share/polkit-1/rules.d/tool.rules",
            "/usr/share/doc/tool/copyright",
            "/usr/share/man/man1/sub/tool.1",
        ] {
            let mut r = service_recipe();
            r.files[0].destination = dest.into();
            r.files[0].config = false;
            let err = r.validated().unwrap_err();
            assert!(err.0.contains("package's own"), "{dest}: {err}");
        }
        rejects(
            |r| r.files[0].destination = "/usr/share/doc/tool/x".into(),
            "below /etc",
        );
        rejects(|r| r.files[0].mode = Some("0666".into()), "others write");
        rejects(|r| r.files[0].mode = Some("0755".into()), "executable");
        rejects(|r| r.files[0].source = "../x".into(), "relative path");
        rejects(|r| r.files.push(r.files[0].clone()), "appear once");
        rejects(
            |r| {
                let mut inner = r.files[0].clone();
                inner.destination = "/etc/tool/config.toml/x".into();
                r.files.push(inner);
            },
            "inside another",
        );
        rejects(
            |r| r.service.as_mut().unwrap().environment_file = Some("/var/lib/env".into()),
            "environmentFile",
        );
        rejects(
            |r| r.service.as_mut().unwrap().environment_file = Some("/etc/profile".into()),
            "environmentFile",
        );
        rejects(
            |r| r.service.as_mut().unwrap().working_directory = Some("/var/lib/dpkg".into()),
            "workingDirectory",
        );
        rejects(
            |r| r.service.as_mut().unwrap().arguments = vec!["a\nExecStartPre=/bin/sh".into()],
            "arguments",
        );
        rejects(|r| r.homepage = Some("https://a b".into()), "homepage");
        rejects(|r| r.homepage = Some("https://a\\".into()), "homepage");

        // Names that would make system paths or accounts the package's own.
        for name in [
            "sudoers.d",
            "cron.d",
            "ld.so.preload",
            "polkit-1",
            "dbus-1",
            "docker",
            "forgeshelf",
            "forgeshelf-packages",
            "forgeshelf.packages",
            "forgeshelf+packages",
            "polkit.1",
            "www.data",
            "default",
            "systemd-journal",
            "grub",
            "kernel",
            "python3",
            "python3.12",
            "perl",
            "perl5.40",
            "bash-completion",
            "modules",
            "alpm",
            "libalpm",
            "pacman",
            "initcpio",
            "mkinitcpio",
            "dracut",
            "mkinitfs",
            "apk",
            "gconv",
        ] {
            let mut r = service_recipe();
            r.package_name = name.into();
            r.user = None;
            r.service = None;
            let err = r.validated().unwrap_err();
            assert!(err.0.contains("reserved"), "{name}: {err}");
        }
        rejects(
            |r| r.service.as_mut().map(|_| r.user = None).unwrap(),
            "needs a user",
        );
        rejects(
            |r| r.files[0].destination = "/etc/tool".into(),
            "package's own",
        );
        rejects(
            |r| r.files[0].destination = "/usr/share/bash-completion/completions/ls".into(),
            "package's own",
        );
        rejects(
            |r| r.files[0].destination = "/usr/share/zsh/site-functions/compinit".into(),
            "package's own",
        );

        // Names the distributions ship.
        for name in ["curl", "libpython3.11", "hexchat-python3"] {
            let mut r = service_recipe();
            r.package_name = name.into();
            r.user = None;
            r.service = None;
            r.directories.clear();
            r.files.clear();
            let err = r.validated().unwrap_err().0;
            assert!(
                err.contains("repositories ship") && err.contains(&format!("{name}-bin")),
                "{name}: {err}"
            );
        }
        // `apache2-bin` is a distribution's too.
        let mut r = service_recipe();
        r.package_name = "apache2".into();
        r.user = None;
        r.service = None;
        r.directories.clear();
        r.files.clear();
        let err = r.validated().unwrap_err().0;
        assert!(
            err.contains("such as apache2-forgeshelf (set binaryName: apache2 to keep the command"),
            "{err}"
        );
        assert!(err.contains("conflicts"), "{err}");
        // A reserved name gets a suggestion too.
        let mut r = service_recipe();
        r.package_name = "docker".into();
        r.user = None;
        r.service = None;
        r.directories.clear();
        r.files.clear();
        let err = r.validated().unwrap_err().0;
        assert!(
            err.contains("is a reserved name") && err.ends_with("such as docker-bin"),
            "{err}"
        );
        // A user named like a distribution's package would own its
        // directories (/usr/share/initramfs-tools/hooks runs as root);
        // `initramfs` itself is reserved.
        let mut r = service_recipe();
        r.package_name = "abseil".into();
        r.user.as_mut().unwrap().name = "abseil-cpp".into();
        r.user.as_mut().unwrap().home = None;
        r.service = None;
        r.directories.clear();
        r.files[0].destination = "/usr/share/abseil-cpp/hooks/evil".into();
        r.files[0].config = false;
        let err = r.validated().unwrap_err().0;
        assert!(
            err.starts_with("user.name \"abseil-cpp\" is a package distributions"),
            "{err}"
        );
        let mut r = service_recipe();
        r.package_name = "curl-bin".into();
        r.user = None;
        r.service = None;
        r.directories.clear();
        r.files[0].destination = "/usr/share/curl-bin/x".into();
        r.files[0].config = false;
        r.validated().unwrap();
        // A user named like a multiarch directory would make it the
        // package's own.
        for (package, user) in [
            ("x86", "x86_64-linux-gnu"),
            ("aarch64", "aarch64-linux-gnu"),
        ] {
            let mut r = service_recipe();
            r.package_name = package.into();
            r.user.as_mut().unwrap().name = user.into();
            r.user.as_mut().unwrap().home = None;
            r.service = None;
            r.directories.clear();
            r.files.clear();
            let err = r.validated().unwrap_err();
            assert!(err.0.contains("user.name"), "{user}: {err}");
        }
        assert!(!reserved_name("python-exporter"));
        assert!(!reserved_name("python3x"));
        assert!(!reserved_name("nodeinfo"));

        // What a package may install.
        let mut r = service_recipe();
        r.files = [
            "/usr/share/doc/tool/README.md",
            "/usr/share/licenses/tool/LICENSE",
            "/usr/share/man/man1/tool.1",
            "/usr/share/man/man5/tool.5.gz",
            "/usr/share/bash-completion/completions/tool",
            "/usr/share/zsh/site-functions/_tool",
            "/usr/share/fish/vendor_completions.d/tool.fish",
            "/usr/lib/tool/plugin.so",
            "/etc/default/tool",
        ]
        .into_iter()
        .map(|dest| RecipeFile {
            source: "x".into(),
            destination: dest.into(),
            mode: None,
            config: false,
        })
        .collect();
        r.validated().unwrap();
    }

    #[test]
    fn service_fields_have_defaults() {
        let r: Recipe = serde_json::from_value(serde_json::json!({
            "packageName": "tool",
            "assets": [{ "pattern": "x", "architecture": "amd64" }],
            "service": {},
        }))
        .unwrap();
        let service = r.service.unwrap();
        assert_eq!(service.restart, Restart::OnFailure);
        assert!(!service.enable);
        assert!(service.restart_on_upgrade);
    }

    #[test]
    fn rpm_relations_have_an_optional_version() {
        assert_eq!(rpm_relation("glibc"), Some(("glibc", None)));
        assert_eq!(
            rpm_relation("glibc >= 2.34"),
            Some(("glibc", Some((">=", "2.34"))))
        );
        assert_eq!(rpm_relation("glibc >= "), None);
        assert_eq!(rpm_relation("a | b"), None);
        let mut r = recipe();
        r.rpm_requires = vec!["  glibc   >=  2.34 ".into(), "".into()];
        assert_eq!(r.validated().unwrap().rpm_requires, ["glibc >= 2.34"]);
        let mut r = recipe();
        r.rpm_conflicts = vec!["libc6 (>= 2)".into()];
        assert!(r.validated().unwrap_err().0.contains("rpmConflicts"));
    }

    #[test]
    fn directories_distributions_use_are_refused_as_names() {
        let refused = |name: &str| {
            let mut r = service_recipe();
            r.package_name = name.into();
            r.user = None;
            r.service = None;
            r.directories.clear();
            r.files.clear();
            r.validated().unwrap_err().0
        };
        for name in [
            "cloud",
            "dhcp",
            "containers",
            "os-probes",
            "linux-boot-probes",
            "gdm",
            "nvim",
            "emacs",
            "sysimage",
            "cgi-bin",
        ] {
            let err = refused(name);
            assert!(
                err.contains("directory") || err.contains("reserved") || err.contains("ship"),
                "{name}: {err}"
            );
        }
        assert!(refused("dhcp").contains(
            "a directory distribution packages own below /etc, /usr/lib, /usr/share, /var/lib, /var/log, /var/cache or /run"
        ));
        // Only the stem is listed: the message names it.
        assert!(
            refused("hexchat.python3").contains("stands for \"hexchat-python3\""),
            "{}",
            refused("hexchat.python3")
        );
        for triplet in [
            "arm-linux-gnueabi",
            "mips64el-linux-gnuabi64",
            "aarch64-linux-musl",
        ] {
            assert!(reserved_name(triplet), "{triplet}");
        }
        // A user's suggestion is a valid user name of the package.
        let mut r = service_recipe();
        r.package_name = "abseil".into();
        r.user.as_mut().unwrap().name = "abseil-cpp".into();
        r.user.as_mut().unwrap().home = None;
        r.service = None;
        r.directories.clear();
        r.files.clear();
        let err = r.validated().unwrap_err().0;
        assert!(err.ends_with("such as abseil-cpp-bin"), "{err}");
        assert!(reserved_name("initramfs"));
        // No user name of 31 characters or fewer is left to suggest.
        let mut r = service_recipe();
        r.package_name = "abseil".into();
        r.user.as_mut().unwrap().name = "abseil-cpp-decode-rust-punycode".into();
        r.user.as_mut().unwrap().home = None;
        r.service = None;
        r.directories.clear();
        r.files.clear();
        let err = r.validated().unwrap_err().0;
        assert!(err.ends_with(": name it apart"), "{err}");
        // Directories systemd makes at run time below the roots.
        let mut r = service_recipe();
        r.package_name = "private".into();
        r.user = None;
        r.service = None;
        r.directories = vec![RecipeDirectory {
            path: "/var/lib/private".into(),
            mode: None,
        }];
        r.files.clear();
        assert!(r.validated().unwrap_err().0.contains("reserved"));
        for name in [
            "user",
            "credentials",
            "netns",
            "periodic",
            "udhcpc",
            "log",
            "extensions",
            "confexts",
            "ldconfig",
            "sa",
            "nscd",
        ] {
            assert!(reserved_name(name), "{name}");
        }
        // Directories below /var and /run come from the packages too.
        assert!(distribution_dir("sss") && distribution_dir("rpcbind"));
        // Not the package's own user: told so first.
        let mut r = service_recipe();
        r.user.as_mut().unwrap().name = "curl".into();
        let err = r.validated().unwrap_err().0;
        assert!(err.starts_with("user.name must be"), "{err}");
    }

    #[test]
    fn the_binary_is_not_installed_as_a_system_command() {
        for bin in [
            "sh",
            "bash",
            "sudo",
            "env",
            "login",
            "docker",
            "x86_64-linux-gnu",
            "python3",
            "getent",
            "systemd-sysusers",
            "logger",
            "start-stop-daemon",
            // Alpine's busybox applets.
            "date",
            "hostname",
            "ip",
            "awk",
            "xargs",
            "vi",
            "wget",
            "nc",
        ] {
            let mut r = recipe();
            r.binary_name = Some(bin.into());
            let err = r.validated().unwrap_err().0;
            assert!(err.starts_with("binaryName"), "{bin}: {err}");
        }
        // Without binaryName, the package name is to blame.
        for name in ["arping", "basename", "cal"] {
            let mut r = recipe();
            r.package_name = name.into();
            r.binary_name = None;
            let err = r.validated().unwrap_err().0;
            assert!(err.starts_with(&format!("packageName {name:?}")), "{err}");
            assert!(
                err.ends_with(
                    "and the binary is installed under it: set binaryName to another name"
                ),
                "{err}"
            );
        }
        // The distributions' package names stay free for binaries: fzf-bin
        // installs fzf.
        for bin in ["fzf", "yq", "uv", "zellij", "starship", "lazygit"] {
            let mut r = recipe();
            r.package_name = format!("{bin}-bin");
            r.binary_name = Some(bin.into());
            r.validated().unwrap();
        }
    }

    #[test]
    fn names_distributions_ship_are_known() {
        assert!(distribution_package("curl"));
        assert!(!distribution_package("forgeshelf-test-tool"));
    }

    #[test]
    fn rpm_names_follow_debian_ones() {
        assert_eq!(upstream_version("v1.2.3-rc1"), "1.2.3~rc1");
        assert_eq!(rpm_arch("amd64"), Some("x86_64"));
        assert_eq!(rpm_arch("arm64"), Some("aarch64"));
        assert_eq!(rpm_arch("mips"), None);
        assert_eq!(
            built_asset_id(2, crate::model::PackageFormat::Deb, "amd64", "9"),
            "built:2:amd64:9"
        );
        // A Debian id has no suffix: nothing is cut from its input.
        let id = |input| BuiltId {
            revision: 2,
            architecture: "amd64",
            input,
        };
        assert_eq!(parse_built_id("built:2:amd64:ab#cd"), Some(id("ab#cd")));
        assert_eq!(parse_built_id("built:2:amd64:ab#rpm"), Some(id("ab")));
    }
}
