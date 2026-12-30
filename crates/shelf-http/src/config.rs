//! Server configuration, read from environment variables.

use std::net::ToSocketAddrs;

const DEFAULT_BIND_ADDR: &str = "127.0.0.1:8080";
const DEFAULT_JWT_TTL_HOURS: i64 = 24 * 7;
const MIN_JWT_SECRET_LEN: usize = 32;
/// Dev-mode session key. Public: never valid outside dev mode.
pub const DEV_JWT_SECRET: &str = "forgeshelf-dev-jwt-secret-not-for-production";

/// First administrator, created when the user table is empty.
#[derive(Clone, PartialEq, Eq)]
pub struct InitialAdmin {
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for InitialAdmin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InitialAdmin")
            .field("username", &self.username)
            .finish_non_exhaustive()
    }
}
/// A secret setting: its `Debug` output never shows the value.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(***)")
    }
}

/// One `FORGESHELF_NOTIFY_ALLOWED_HOSTS` entry: an IP address, or a host
/// name in its ASCII (punycode) form.
fn allowed_host(entry: &str) -> Result<String, String> {
    let bare = entry.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = bare.parse::<std::net::IpAddr>() {
        return Ok(ip.to_string());
    }
    let refused = || {
        format!(
            "FORGESHELF_NOTIFY_ALLOWED_HOSTS: {entry:?} is not a host name or an IP address (no port, range or wildcard)"
        )
    };
    if entry.contains(['/', '\\', '%', '*', ':', '@', '?', '#', '[', ']'])
        || entry.contains(char::is_whitespace)
    {
        return Err(refused());
    }
    reqwest::Url::parse(&format!("http://{entry}/"))
        .ok()
        .and_then(|u| u.host_str().map(|h| h.trim_end_matches('.').to_owned()))
        .filter(|h| !h.is_empty())
        .ok_or_else(refused)
}

/// Only values reading as `scheme://host…` are repeated in errors, and
/// redacted: anything else may be credentials in the wrong place.
fn shown(url: &str) -> bool {
    url.contains("://") && reqwest::Url::parse(url).is_ok_and(|u| u.has_host())
}

/// `scheme://user:password@host…` without the password (or the user name
/// when alone), and without `password`/`sslpassword` query parameters;
/// anything else holding an `@` without everything before its last one.
pub fn redact_url(url: &str) -> String {
    let masked = || match url.rfind('@') {
        Some(at) => format!("***{}", &url[at..]),
        None => url.to_owned(),
    };
    let Some(mut parsed) = reqwest::Url::parse(url)
        .ok()
        .filter(|u| url.contains("://") && u.has_host())
    else {
        return mask_params(&masked());
    };
    let redacted = if parsed.password().is_some() {
        parsed.set_password(Some("***")).is_ok()
    } else if !parsed.username().is_empty() {
        parsed.set_username("***").is_ok()
    } else {
        !url.contains('@')
    };
    if redacted {
        mask_params(parsed.as_str())
    } else {
        mask_params(&masked())
    }
}

/// `url` with the values of its `password` and `sslpassword` parameters
/// masked, however their names are encoded, up to the next `&`: a `#`
/// may belong to the password.
fn mask_params(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    let mut rest = url;
    while let Some(i) = rest.find(['?', '&']) {
        out.push_str(&rest[..=i]);
        rest = &rest[i + 1..];
        let key_end = rest.find(['=', '&', '#']).unwrap_or(rest.len());
        let key = percent_decoded(&rest[..key_end]);
        if rest[key_end..].starts_with('=')
            && (key.eq_ignore_ascii_case("password") || key.eq_ignore_ascii_case("sslpassword"))
        {
            out.push_str(&rest[..key_end]);
            out.push_str("=***");
            let value = &rest[key_end + 1..];
            rest = &value[value.find('&').unwrap_or(value.len())..];
        }
    }
    out.push_str(rest);
    out
}

fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let hex = |at: usize| bytes.get(at).and_then(|b| (*b as char).to_digit(16));
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match (bytes[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                i += 3;
            }
            (b'+', _, _) => {
                out.push(b' ');
                i += 1;
            }
            (byte, _, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("bind_addr", &self.bind_addr)
            .field("database_url", &redact_url(&self.database_url))
            .field("dev_mode", &self.dev_mode)
            .field("jwt_secret", &"***")
            .field("jwt_ttl_hours", &self.jwt_ttl_hours)
            .field("initial_admin", &self.initial_admin)
            .field("github_token", &self.github_token.as_ref().map(|_| "***"))
            .field("forge_proxy", &self.forge_proxy.as_deref().map(redact_url))
            .field("forges", &self.forges)
            .field("polling", &self.polling)
            .field("allowed_origins", &self.allowed_origins)
            .field("signing_key_file", &self.signing_key_file)
            .field("signing_key_passphrase", &self.signing_key_passphrase)
            .field("trusted_proxy", &self.trusted_proxy)
            .field("storage", &self.storage)
            .field("cache_policy", &self.cache_policy)
            .field("spool", &self.spool)
            .field("public_url", &self.public_url)
            .field("smtp", &self.smtp)
            .field("notify_egress", &self.notify_egress)
            .field("source_shelves", &self.source_shelves)
            .field("oidc", &self.oidc)
            .field("local_login_admins_only", &self.local_login_admins_only)
            .field("recipes_for_maintainers", &self.recipes_for_maintainers)
            .field("github_login", &self.github_login)
            .field("ldap", &self.ldap)
            .field("external_session_hours", &self.external_session_hours)
            .field("external_token_max_days", &self.external_token_max_days)
            .field("apt_valid_days", &self.apt_valid_days)
            .field("web_dir", &self.web_dir)
            .field("hsts", &self.hsts)
            .field("sigstore_tuf", &self.sigstore_tuf)
            .field("metrics_token", &self.metrics_token)
            .field("secrets_keys", &self.secrets_keys)
            .finish()
    }
}

/// Directory of the TUF cache of the Sigstore trust root, next to the
/// `fs` binary cache directory.
pub const SIGSTORE_TUF_DIR: &str = "sigstore-tuf";

fn sigstore_tuf_config(
    lookup: &impl Fn(&str) -> Option<String>,
    storage: &shelf_storage::StorageConfig,
) -> shelf_signing::sigstore::TufSettings {
    let enabled = lookup("FORGESHELF_SIGSTORE_TUF").is_none_or(|raw| {
        !matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "no" | "off"
        )
    });
    let cache_dir = lookup("FORGESHELF_SIGSTORE_TUF_CACHE")
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| match storage {
            shelf_storage::StorageConfig::Fs { root } => Some(
                root.parent()
                    .unwrap_or(std::path::Path::new(""))
                    .join(SIGSTORE_TUF_DIR),
            ),
            _ => None,
        });
    shelf_signing::sigstore::TufSettings {
        enabled,
        cache_dir: cache_dir.filter(|_| enabled),
        repository: None,
    }
}

/// Directory of the download spool, next to the `fs` binary cache directory.
pub const SPOOL_DIR: &str = "spool";

fn spool_config(
    lookup: &impl Fn(&str) -> Option<String>,
    storage: &shelf_storage::StorageConfig,
) -> Result<crate::cache::SpoolConfig, String> {
    let dir = lookup("FORGESHELF_SPOOL_DIR")
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| match storage {
            shelf_storage::StorageConfig::Fs { root } => root
                .parent()
                .unwrap_or(std::path::Path::new(""))
                .join(SPOOL_DIR),
            _ => std::env::temp_dir(),
        });
    let max_downloads = match lookup("FORGESHELF_MAX_DOWNLOADS").filter(|v| !v.trim().is_empty()) {
        None => crate::cache::DEFAULT_MAX_DOWNLOADS,
        Some(raw) => raw
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=1024).contains(n))
            .ok_or_else(|| {
                format!("FORGESHELF_MAX_DOWNLOADS must be between 1 and 1024, got {raw:?}")
            })?,
    };
    let min_free = match lookup("FORGESHELF_MIN_FREE_SPACE").filter(|v| !v.trim().is_empty()) {
        None => crate::cache::DEFAULT_MIN_FREE,
        Some(raw) => parse_size(&raw).ok_or_else(|| {
            format!("FORGESHELF_MIN_FREE_SPACE must be a size such as 1G, got {raw:?}")
        })?,
    };
    let max_per_client = match lookup("FORGESHELF_MAX_DOWNLOADS_PER_CLIENT")
        .filter(|v| !v.trim().is_empty())
    {
        None => crate::cache::DEFAULT_MAX_DOWNLOADS_PER_CLIENT,
        Some(raw) => raw
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=1024).contains(n))
            .ok_or_else(|| {
                format!(
                    "FORGESHELF_MAX_DOWNLOADS_PER_CLIENT must be between 1 and 1024, got {raw:?}"
                )
            })?,
    };
    let max_per_origin = match lookup("FORGESHELF_MAX_DOWNLOADS_PER_ORIGIN")
        .filter(|v| !v.trim().is_empty())
    {
        None => crate::cache::DEFAULT_MAX_DOWNLOADS_PER_ORIGIN,
        Some(raw) => raw
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=1024).contains(n))
            .ok_or_else(|| {
                format!(
                    "FORGESHELF_MAX_DOWNLOADS_PER_ORIGIN must be between 1 and 1024, got {raw:?}"
                )
            })?,
    };
    let store_dir = match storage {
        shelf_storage::StorageConfig::Fs { root } => Some(root.clone()),
        _ => None,
    };
    Ok(crate::cache::SpoolConfig {
        dir,
        max_downloads,
        store_dir,
        min_free,
        max_per_client,
        max_per_origin,
        ..crate::cache::SpoolConfig::default()
    })
}

/// Default directory of the binary cache (relative to the working directory).
pub const DEFAULT_STORAGE_PATH: &str = "data/cache";

fn storage_config(
    lookup: &impl Fn(&str) -> Option<String>,
) -> Result<shelf_storage::StorageConfig, String> {
    let get = |key: &str| {
        lookup(key)
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    };
    match get("FORGESHELF_STORAGE").as_deref().unwrap_or("fs") {
        "fs" => Ok(shelf_storage::StorageConfig::Fs {
            root: get("FORGESHELF_STORAGE_PATH")
                .unwrap_or_else(|| DEFAULT_STORAGE_PATH.to_owned())
                .into(),
        }),
        "s3" => Ok(shelf_storage::StorageConfig::S3 {
            bucket: get("FORGESHELF_S3_BUCKET")
                .ok_or("FORGESHELF_S3_BUCKET is required with FORGESHELF_STORAGE=s3")?,
            region: get("FORGESHELF_S3_REGION"),
            endpoint: get("FORGESHELF_S3_ENDPOINT"),
            prefix: get("FORGESHELF_S3_PREFIX").unwrap_or_else(|| "forgeshelf".to_owned()),
            access_key_id: get("FORGESHELF_S3_ACCESS_KEY_ID"),
            secret_access_key: get("FORGESHELF_S3_SECRET_ACCESS_KEY"),
        }),
        other => Err(format!(
            "FORGESHELF_STORAGE must be fs or s3, got {other:?}"
        )),
    }
}

fn secrets_keys(lookup: &impl Fn(&str) -> Option<String>) -> Result<Option<SecretsKeys>, String> {
    let current = lookup("FORGESHELF_SECRETS_KEY")
        .map(|k| k.trim().to_owned())
        .filter(|k| !k.is_empty());
    let previous: Vec<Secret> = lookup("FORGESHELF_SECRETS_OLD_KEYS")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(|k| Secret(k.to_owned()))
        .collect();
    // An empty file would leave the secrets in clear without a word.
    for (value_empty, key) in [
        (current.is_none(), "FORGESHELF_SECRETS_KEY"),
        (previous.is_empty(), "FORGESHELF_SECRETS_OLD_KEYS"),
    ] {
        if value_empty && lookup(&format!("{key}_FILE")).is_some_and(|f| !f.trim().is_empty()) {
            return Err(format!("{key}_FILE names an empty file"));
        }
    }
    let Some(current) = current else {
        if !previous.is_empty() {
            return Err(
                "FORGESHELF_SECRETS_OLD_KEYS needs FORGESHELF_SECRETS_KEY, the key that seals"
                    .to_owned(),
            );
        }
        return Ok(None);
    };
    let keys = SecretsKeys {
        current: Secret(current),
        previous,
    };
    keys.keyring()
        .map_err(|e| format!("FORGESHELF_SECRETS_KEY or FORGESHELF_SECRETS_OLD_KEYS: {e}"))?;
    Ok(Some(keys))
}

/// The value of `key`, or the content of the file named by `{key}_FILE`
/// (without its trailing newline). Setting both is an error; next to a
/// file, an empty value counts as unset, as Compose passes unset variables
/// that way.
fn resolve_file(
    lookup: &impl Fn(&str) -> Option<String>,
    key: &str,
) -> Result<Option<String>, String> {
    let value = lookup(key);
    let file_key = format!("{key}_FILE");
    let Some(path) = lookup(&file_key).filter(|v| !v.trim().is_empty()) else {
        return Ok(value);
    };
    if value.is_some_and(|v| !v.trim().is_empty()) {
        return Err(format!("set {key} or {file_key}, not both"));
    }
    let path = path.trim();
    let content = std::fs::read_to_string(path)
        .map_err(|e| format!("{file_key}: cannot read {path}: {e}"))?;
    Ok(Some(content.trim_end_matches(['\n', '\r']).to_owned()))
}

/// Dev-mode default: wiped on every restart.
pub const IN_MEMORY_DATABASE_URL: &str = "sqlite::memory:";

/// Longest session allowed: one year.
pub const MAX_JWT_TTL_HOURS: i64 = 24 * 366;

/// Runtime configuration of the HTTP server. Its `Debug` output hides the
/// secrets (JWT key, GitHub token, database password).
#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    /// `BIND_ADDR`, default `127.0.0.1:8080`.
    pub bind_addr: String,
    /// `DATABASE_URL`: `sqlite://…?mode=rwc` or `postgres://…`. Required,
    /// except in dev mode where it defaults to an in-memory SQLite database.
    pub database_url: String,
    /// `FORGESHELF_DEV_MODE`: permissive CORS. Only allowed on a loopback bind.
    pub dev_mode: bool,
    /// `JWT_SECRET`: HMAC key of session tokens, at least 32 characters.
    /// Dev mode falls back to a public constant.
    pub jwt_secret: String,
    /// `JWT_TTL_HOURS`, default 168 (7 days).
    pub jwt_ttl_hours: i64,
    /// `FORGESHELF_ADMIN_USERNAME` (default `admin`) and
    /// `FORGESHELF_ADMIN_PASSWORD`: account created at startup when the
    /// database holds no user yet.
    pub initial_admin: Option<InitialAdmin>,
    /// `FORGESHELF_GITHUB_TOKEN`: optional GitHub token (5000 requests per
    /// hour instead of 60, private repositories).
    pub github_token: Option<String>,
    /// `FORGESHELF_FORGES` and `FORGESHELF_FORGE_<NAME>_*`: forges besides
    /// GitHub (Codeberg and GitLab by default).
    pub forges: Vec<ForgeConfig>,
    /// `FORGESHELF_FORGE_PROXY`: the `socks5://` proxy forge requests and
    /// downloads go through.
    pub forge_proxy: Option<String>,
    /// `FORGESHELF_POLLING`: background polling of the sources, on unless
    /// set to a false value (`0`, `false`, `no`, `off`).
    pub polling: bool,
    /// `FORGESHELF_ALLOWED_ORIGINS`: comma-separated origins allowed by CORS
    /// outside dev mode. Empty means same-origin only (the web front is served
    /// behind the same reverse proxy).
    pub allowed_origins: Vec<String>,
    /// `FORGESHELF_SIGNING_KEY_FILE`: ASCII-armored OpenPGP secret key that
    /// signs the repositories. Without it, the key stored in the database is
    /// used, or one is generated on first start.
    pub signing_key_file: Option<String>,
    /// `FORGESHELF_SIGNING_KEY_PASSPHRASE`: unlocks the imported key, and
    /// protects the key stored in the database.
    pub signing_key_passphrase: Option<Secret>,
    /// `FORGESHELF_TRUSTED_PROXY`: the server is only reachable through a
    /// reverse proxy, which puts the client address last in
    /// `X-Forwarded-For` (login throttling). Off by default: the header is
    /// forgeable when clients reach the server directly.
    pub trusted_proxy: bool,
    /// Binary cache storage: `FORGESHELF_STORAGE` = `fs` (default, directory
    /// `FORGESHELF_STORAGE_PATH`, default `data/cache`) or `s3`
    /// (`FORGESHELF_S3_BUCKET`, `_REGION`, `_ENDPOINT`, `_PREFIX` default
    /// `forgeshelf`, `_ACCESS_KEY_ID`, `_SECRET_ACCESS_KEY`).
    pub storage: shelf_storage::StorageConfig,
    /// Binary cache limits, enforced hourly: `FORGESHELF_CACHE_MAX_SIZE`
    /// (bytes, or with a K, M, G or T suffix, powers of 1024) and
    /// `FORGESHELF_CACHE_MAX_IDLE_DAYS`. Unlimited when unset.
    pub cache_policy: shelf_core::cache::CachePolicy,
    /// Downloads filling the cache: spooled in `FORGESHELF_SPOOL_DIR`
    /// (default: `spool` next to the `fs` cache directory, the system
    /// temporary directory with `s3`), `FORGESHELF_MAX_DOWNLOADS` at a time
    /// (16 by default).
    pub spool: crate::cache::SpoolConfig,
    /// `FORGESHELF_PUBLIC_URL`: where clients reach the server
    /// (`https://packages.example.org`), announced by F-Droid indexes.
    pub public_url: Option<String>,
    /// `FORGESHELF_SMTP_URL` (`smtp://user:pass@host:587`, `smtps://…`)
    /// and `FORGESHELF_SMTP_FROM`: email notifications; off without them.
    pub smtp: Option<SmtpConfig>,
    /// `FORGESHELF_NOTIFY_ALLOWED_HOSTS` (comma-separated) and
    /// `FORGESHELF_NOTIFY_PROXY`: where webhook and ntfy deliveries may go.
    pub notify_egress: crate::notify::Egress,
    /// `FORGESHELF_SOURCE_SHELVES`: one shelf per source at
    /// `/gh/{owner}/{repo}/…` (on by default; `0` turns them off).
    pub source_shelves: bool,
    /// `FORGESHELF_OIDC_*`: sign-in with an OpenID Connect provider.
    pub oidc: Option<crate::oidc::OidcConfig>,
    /// `FORGESHELF_LOCAL_LOGIN=admins`: only administrators sign in with a
    /// password (`all` by default).
    pub local_login_admins_only: bool,
    /// `FORGESHELF_RECIPES=maintainers`: the maintainers of a source write
    /// its recipe (`admins` by default: instance administrators only).
    pub recipes_for_maintainers: bool,
    /// `FORGESHELF_GITHUB_LOGIN_*`: sign-in with GitHub (OAuth app).
    pub github_login: Option<crate::github_login::GithubLoginConfig>,
    /// `FORGESHELF_LDAP_*`: sign-in against an LDAP directory.
    pub ldap: Option<crate::ldap::LdapConfig>,
    /// `FORGESHELF_EXTERNAL_SESSION_HOURS`: session lifetime of accounts
    /// linked to an identity provider (8 by default).
    pub external_session_hours: i64,
    /// `FORGESHELF_EXTERNAL_TOKEN_MAX_DAYS`: read tokens of such accounts
    /// must expire within this many days (90 by default).
    pub external_token_max_days: u32,
    /// `FORGESHELF_APT_VALID_DAYS`: apt `Release` files are valid this many
    /// days (`Valid-Until`), signed again halfway; for ever when unset.
    pub apt_valid_days: Option<u32>,
    /// `FORGESHELF_WEB_DIR`: directory of the built web interface, served
    /// by the server itself (native packages). Unset by default: the
    /// container images serve the interface with Caddy.
    pub web_dir: Option<std::path::PathBuf>,
    /// `FORGESHELF_HSTS`: send `Strict-Transport-Security` with the web
    /// interface (on by default; `0` when the TLS proxy in front sends it).
    pub hsts: bool,
    /// The Sigstore trust root of the keyless upstream checks:
    /// `FORGESHELF_SIGSTORE_TUF` refreshes it with TUF (on by default; `0`
    /// keeps the root embedded in the build, for air-gapped instances),
    /// cached in `FORGESHELF_SIGSTORE_TUF_CACHE` (default: `sigstore-tuf`
    /// next to the `fs` cache directory; none with `s3`).
    pub sigstore_tuf: shelf_signing::sigstore::TufSettings,
    /// `FORGESHELF_METRICS_TOKEN` (or `_FILE`): `/metrics` asks for it as
    /// a Bearer token, and then reports every shelf; without it, only the
    /// public shelves.
    pub metrics_token: Option<Secret>,
    /// `FORGESHELF_SECRETS_KEY` (or `_FILE`): 32 bytes in base64 that seal
    /// notification channel secrets in the database; stored in clear
    /// without it. `FORGESHELF_SECRETS_OLD_KEYS` (comma-separated): earlier
    /// keys, which only decrypt.
    pub secrets_keys: Option<SecretsKeys>,
}

/// The key sealing secrets at rest, and the earlier ones still read.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SecretsKeys {
    pub current: Secret,
    pub previous: Vec<Secret>,
}

impl SecretsKeys {
    pub fn keyring(&self) -> Result<shelf_persistence::secrets::Keyring, String> {
        let previous: Vec<&str> = self.previous.iter().map(|k| k.0.as_str()).collect();
        shelf_persistence::secrets::Keyring::new(&self.current.0, &previous)
    }
}

/// Where release emails leave from.
#[derive(Clone, PartialEq, Eq)]
pub struct SmtpConfig {
    pub url: Secret,
    pub from: String,
}

/// Never prints the credentials of the URL.
impl std::fmt::Debug for SmtpConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmtpConfig")
            .field("url", &redact_url(&self.url.0))
            .field("from", &self.from)
            .finish()
    }
}

impl Config {
    /// Read the configuration from the process environment.
    pub fn from_env() -> Result<Self, String> {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    /// Read the configuration through `lookup`, so tests never touch the
    /// process environment. Every setting `NAME` may instead be given as
    /// `NAME_FILE`, the path of a file holding the value (Docker and
    /// Kubernetes secrets, systemd credentials).
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let file_error = std::cell::RefCell::new(None);
        let config = Self::read(|key| {
            resolve_file(&lookup, key).unwrap_or_else(|message| {
                file_error.borrow_mut().get_or_insert(message);
                None
            })
        });
        match file_error.into_inner() {
            Some(message) => Err(message),
            None => config,
        }
    }

    fn read(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let bind_addr = lookup("BIND_ADDR")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| DEFAULT_BIND_ADDR.to_owned());
        let dev_mode = parse_flag(lookup("FORGESHELF_DEV_MODE").as_deref());
        let database_url = match lookup("DATABASE_URL").map(|v| v.trim().to_owned()) {
            Some(url) if !url.is_empty() => url,
            _ if dev_mode => IN_MEMORY_DATABASE_URL.to_owned(),
            _ => {
                return Err(
                    "DATABASE_URL is required (e.g. sqlite://forgeshelf.db?mode=rwc)".to_owned(),
                );
            }
        };
        let jwt_secret = match lookup("JWT_SECRET").map(|v| v.trim().to_owned()) {
            Some(secret) if !secret.is_empty() => {
                if !dev_mode && secret.len() < MIN_JWT_SECRET_LEN {
                    return Err(format!(
                        "JWT_SECRET must be at least {MIN_JWT_SECRET_LEN} characters \
                         (generate one with: openssl rand -base64 48)"
                    ));
                }
                secret
            }
            _ if dev_mode => DEV_JWT_SECRET.to_owned(),
            _ => return Err("JWT_SECRET is required".to_owned()),
        };
        let jwt_ttl_hours = match lookup("JWT_TTL_HOURS") {
            None => DEFAULT_JWT_TTL_HOURS,
            Some(raw) => raw
                .trim()
                .parse::<i64>()
                .ok()
                .filter(|h| (1..=MAX_JWT_TTL_HOURS).contains(h))
                .ok_or_else(|| {
                    format!("JWT_TTL_HOURS must be between 1 and {MAX_JWT_TTL_HOURS}, got {raw:?}")
                })?,
        };
        let initial_admin = lookup("FORGESHELF_ADMIN_PASSWORD")
            .filter(|p| !p.is_empty())
            .map(|password| InitialAdmin {
                username: lookup("FORGESHELF_ADMIN_USERNAME")
                    .map(|u| u.trim().to_owned())
                    .filter(|u| !u.is_empty())
                    .unwrap_or_else(|| "admin".to_owned()),
                password,
            });
        let github_token = lookup("FORGESHELF_GITHUB_TOKEN")
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty());
        let forge_proxy = match lookup("FORGESHELF_FORGE_PROXY").map(|v| v.trim().to_owned()) {
            Some(url) if url.is_empty() => None,
            Some(url) => match shelf_forge::Guard::strict().through(&url) {
                Ok(_) => Some(url),
                Err(e) if shown(&url) => {
                    return Err(format!(
                        "FORGESHELF_FORGE_PROXY: {e}, got {:?}",
                        redact_url(&url)
                    ));
                }
                Err(e) => return Err(format!("FORGESHELF_FORGE_PROXY: {e}")),
            },
            None => None,
        };
        let polling = lookup("FORGESHELF_POLLING").is_none_or(|raw| {
            !matches!(
                raw.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            )
        });
        let allowed_origins = lookup("FORGESHELF_ALLOWED_ORIGINS")
            .map(|raw| {
                raw.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();

        let signing_key_file = lookup("FORGESHELF_SIGNING_KEY_FILE")
            .map(|p| p.trim().to_owned())
            .filter(|p| !p.is_empty());
        let signing_key_passphrase = lookup("FORGESHELF_SIGNING_KEY_PASSPHRASE")
            .filter(|p| !p.is_empty())
            .map(Secret);

        let trusted_proxy = matches!(
            lookup("FORGESHELF_TRUSTED_PROXY")
                .map(|v| v.trim().to_ascii_lowercase())
                .as_deref(),
            Some("1" | "true" | "yes" | "on")
        );

        let storage = storage_config(&lookup)?;
        let cache_policy = shelf_core::cache::CachePolicy {
            max_bytes: lookup("FORGESHELF_CACHE_MAX_SIZE")
                .filter(|v| !v.trim().is_empty())
                .map(|raw| {
                    parse_size(&raw).ok_or_else(|| {
                        format!("FORGESHELF_CACHE_MAX_SIZE must be a size such as 50G, got {raw:?}")
                    })
                })
                .transpose()?,
            max_idle: lookup("FORGESHELF_CACHE_MAX_IDLE_DAYS")
                .filter(|v| !v.trim().is_empty())
                .map(|raw| {
                    raw.trim()
                        .parse::<i64>()
                        .ok()
                        .filter(|d| (1..=36_500).contains(d))
                        .map(chrono::Duration::days)
                        .ok_or_else(|| {
                            format!("FORGESHELF_CACHE_MAX_IDLE_DAYS must be a number of days, got {raw:?}")
                        })
                })
                .transpose()?,
        };

        let spool = spool_config(&lookup, &storage)?;

        let public_url = match lookup("FORGESHELF_PUBLIC_URL").map(|v| v.trim().to_owned()) {
            Some(url) if url.is_empty() => None,
            Some(url) if url.starts_with("http://") || url.starts_with("https://") => {
                Some(url.trim_end_matches('/').to_owned())
            }
            Some(url) => {
                return Err(format!(
                    "FORGESHELF_PUBLIC_URL must start with http:// or https://, got {url:?}"
                ));
            }
            None => None,
        };

        let smtp_url = lookup("FORGESHELF_SMTP_URL").filter(|v| !v.trim().is_empty());
        let smtp_from = lookup("FORGESHELF_SMTP_FROM").filter(|v| !v.trim().is_empty());
        let smtp = match (smtp_url, smtp_from) {
            (Some(url), Some(from)) => Some(SmtpConfig {
                url: Secret(url.trim().to_owned()),
                from: from.trim().to_owned(),
            }),
            (None, None) => None,
            _ => {
                return Err("FORGESHELF_SMTP_URL and FORGESHELF_SMTP_FROM go together".to_owned());
            }
        };

        let raw_metrics_token = lookup("FORGESHELF_METRICS_TOKEN");
        if raw_metrics_token
            .as_deref()
            .is_some_and(|t| !t.is_empty() && t.trim().is_empty())
        {
            return Err("FORGESHELF_METRICS_TOKEN is blank".to_owned());
        }
        let metrics_token = raw_metrics_token
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
            .map(Secret);
        // An empty file would leave /metrics open without a word.
        if metrics_token.is_none()
            && lookup("FORGESHELF_METRICS_TOKEN_FILE").is_some_and(|f| !f.trim().is_empty())
        {
            return Err("FORGESHELF_METRICS_TOKEN_FILE names an empty file".to_owned());
        }
        let secrets_keys = secrets_keys(&lookup)?;
        let notify_egress = crate::notify::Egress {
            allowed_hosts: lookup("FORGESHELF_NOTIFY_ALLOWED_HOSTS")
                .map(|raw| {
                    raw.split(',')
                        .map(str::trim)
                        .filter(|h| !h.is_empty())
                        .map(allowed_host)
                        .collect::<Result<Vec<_>, _>>()
                })
                .transpose()?
                .unwrap_or_default(),
            proxy: match lookup("FORGESHELF_NOTIFY_PROXY").map(|v| v.trim().to_owned()) {
                Some(url) if url.is_empty() => None,
                Some(url) => match shelf_forge::Guard::strict().proxied_by(&url) {
                    Ok(_) => Some(url),
                    Err(e) if shown(&url) => {
                        return Err(format!(
                            "FORGESHELF_NOTIFY_PROXY: {e}, got {:?}",
                            redact_url(&url)
                        ));
                    }
                    Err(e) => return Err(format!("FORGESHELF_NOTIFY_PROXY: {e}")),
                },
                None => None,
            },
        };

        let source_shelves = lookup("FORGESHELF_SOURCE_SHELVES").is_none_or(|raw| {
            !matches!(
                raw.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            )
        });

        let oidc = oidc_config(&lookup, public_url.as_deref())?;
        let github_login = github_login_config(&lookup, public_url.as_deref())?;
        let ldap = ldap_config(&lookup)?;
        let recipes_for_maintainers = match lookup("FORGESHELF_RECIPES")
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref()
        {
            None | Some("" | "admins") => false,
            Some("maintainers") => true,
            Some(other) => {
                return Err(format!(
                    "FORGESHELF_RECIPES must be admins or maintainers, not {other:?}"
                ));
            }
        };
        let local_login_admins_only = match lookup("FORGESHELF_LOCAL_LOGIN")
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref()
        {
            None | Some("" | "all") => false,
            Some("admins") => true,
            Some(other) => {
                return Err(format!(
                    "FORGESHELF_LOCAL_LOGIN must be all or admins, not {other:?}"
                ));
            }
        };

        let external_session_hours = match lookup("FORGESHELF_EXTERNAL_SESSION_HOURS").filter(|v| !v.trim().is_empty()) {
            None => 8,
            Some(raw) => raw
                .trim()
                .parse::<i64>()
                .ok()
                .filter(|h| (1..=MAX_JWT_TTL_HOURS).contains(h))
                .ok_or_else(|| {
                    format!(
                        "FORGESHELF_EXTERNAL_SESSION_HOURS must be between 1 and {MAX_JWT_TTL_HOURS}, got {raw:?}"
                    )
                })?,
        };
        let external_token_max_days = match lookup("FORGESHELF_EXTERNAL_TOKEN_MAX_DAYS")
            .filter(|v| !v.trim().is_empty())
        {
            None => 90,
            Some(raw) => raw
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|d| (1..=3650).contains(d))
                .ok_or_else(|| {
                    format!(
                        "FORGESHELF_EXTERNAL_TOKEN_MAX_DAYS must be between 1 and 3650, got {raw:?}"
                    )
                })?,
        };
        let apt_valid_days = match lookup("FORGESHELF_APT_VALID_DAYS")
            .filter(|v| !v.trim().is_empty())
        {
            None => None,
            Some(raw) => Some(
                raw.trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|d| (1..=365).contains(d))
                    .ok_or_else(|| {
                        format!("FORGESHELF_APT_VALID_DAYS must be between 1 and 365, got {raw:?}")
                    })?,
            ),
        };

        let forges = forges_config(&lookup)?;
        let web_dir = lookup("FORGESHELF_WEB_DIR")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from);

        let hsts = lookup("FORGESHELF_HSTS").is_none_or(|raw| {
            !matches!(
                raw.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            )
        });

        let sigstore_tuf = sigstore_tuf_config(&lookup, &storage);

        let config = Self {
            bind_addr,
            database_url,
            dev_mode,
            jwt_secret,
            jwt_ttl_hours,
            initial_admin,
            github_token,
            forges,
            forge_proxy,
            polling,
            allowed_origins,
            signing_key_file,
            signing_key_passphrase,
            trusted_proxy,
            storage,
            cache_policy,
            spool,
            public_url,
            smtp,
            notify_egress,
            source_shelves,
            oidc,
            local_login_admins_only,
            recipes_for_maintainers,
            github_login,
            ldap,
            external_session_hours,
            external_token_max_days,
            apt_valid_days,
            web_dir,
            hsts,
            sigstore_tuf,
            metrics_token,
            secrets_keys,
        };
        config.ensure_dev_bind_is_local()?;
        Ok(config)
    }

    /// Dev mode allows any CORS origin: refuse it on a non-loopback address.
    fn ensure_dev_bind_is_local(&self) -> Result<(), String> {
        if !self.dev_mode {
            return Ok(());
        }
        let addrs: Vec<_> = self
            .bind_addr
            .to_socket_addrs()
            .map_err(|e| format!("invalid BIND_ADDR {:?}: {e}", self.bind_addr))?
            .collect();
        if !addrs.is_empty() && addrs.iter().all(|a| a.ip().is_loopback()) {
            Ok(())
        } else {
            Err(format!(
                "FORGESHELF_DEV_MODE requires a loopback BIND_ADDR, got {:?}",
                self.bind_addr
            ))
        }
    }
}

/// `FORGESHELF_OIDC_ISSUER`, `_CLIENT_ID` and `_CLIENT_SECRET` together, plus
/// `_NAME`, `_GROUPS_CLAIM`, `_AUTO_CREATE`, `_REQUIRED_GROUP`, `_SCOPES`.
fn oidc_config(
    lookup: &impl Fn(&str) -> Option<String>,
    public_url: Option<&str>,
) -> Result<Option<crate::oidc::OidcConfig>, String> {
    let get = |key: &str| {
        lookup(&format!("FORGESHELF_OIDC_{key}"))
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    };
    let (issuer, client_id, client_secret) = match (
        get("ISSUER"),
        get("CLIENT_ID"),
        get("CLIENT_SECRET"),
    ) {
        (None, None, None) => return Ok(None),
        (Some(i), Some(c), Some(s)) => (i, c, s),
        _ => {
            return Err(
                "FORGESHELF_OIDC_ISSUER, FORGESHELF_OIDC_CLIENT_ID and FORGESHELF_OIDC_CLIENT_SECRET go together"
                    .to_owned(),
            );
        }
    };
    if public_url.is_none() {
        return Err(
            "FORGESHELF_OIDC_* needs FORGESHELF_PUBLIC_URL: the provider sends users back to it"
                .to_owned(),
        );
    }
    Ok(Some(crate::oidc::OidcConfig {
        issuer,
        client_id,
        client_secret,
        name: get("NAME").unwrap_or_else(|| "SSO".to_owned()),
        groups_claim: get("GROUPS_CLAIM").unwrap_or_else(|| "groups".to_owned()),
        auto_create: parse_flag(get("AUTO_CREATE").as_deref()),
        required_group: get("REQUIRED_GROUP"),
        scopes: get("SCOPES")
            .unwrap_or_else(|| "profile email".to_owned())
            .split_whitespace()
            .map(str::to_owned)
            .collect(),
    }))
}

/// A forge besides GitHub.
#[derive(Clone, PartialEq, Eq)]
pub struct ForgeConfig {
    /// `codeberg`, `gitea`…: lowercase letters, digits and dashes.
    pub name: String,
    pub kind: shelf_core::model::ForgeKind,
    /// Web root (`https://codeberg.org`).
    pub url: String,
    pub token: Option<String>,
}

/// Never prints the token.
impl std::fmt::Debug for ForgeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForgeConfig")
            .field("name", &self.name)
            .field("kind", &self.kind)
            .field("url", &self.url)
            .field("token", &self.token.as_ref().map(|_| "***"))
            .finish()
    }
}

/// Well-known forges: kind and address, so that naming them is enough.
fn well_known_forge(name: &str) -> Option<(shelf_core::model::ForgeKind, &'static str)> {
    use shelf_core::model::ForgeKind;
    match name {
        "codeberg" => Some((ForgeKind::Forgejo, "https://codeberg.org")),
        "gitlab" => Some((ForgeKind::Gitlab, "https://gitlab.com")),
        _ => None,
    }
}

/// `FORGESHELF_FORGES` (comma-separated names, `codeberg,gitlab` by default,
/// empty for none) and for each `FORGESHELF_FORGE_<NAME>_KIND` (`forgejo`,
/// `gitea`, `gitlab`), `_URL` and `_TOKEN`.
fn forges_config(lookup: &impl Fn(&str) -> Option<String>) -> Result<Vec<ForgeConfig>, String> {
    use shelf_core::model::ForgeKind;
    let names = lookup("FORGESHELF_FORGES").unwrap_or_else(|| "codeberg,gitlab".to_owned());
    let mut out: Vec<ForgeConfig> = Vec::new();
    for name in names
        .split(',')
        .map(|n| n.trim().to_ascii_lowercase())
        .filter(|n| !n.is_empty())
    {
        let valid = name.len() <= 32
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !valid || name == "github" {
            return Err(format!(
                "FORGESHELF_FORGES: {name:?} must be lowercase letters, digits and dashes, and not github"
            ));
        }
        if out.iter().any(|f| f.name == name) {
            continue;
        }
        let key = name.to_ascii_uppercase().replace('-', "_");
        let get = |field: &str| {
            lookup(&format!("FORGESHELF_FORGE_{key}_{field}"))
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        let known = well_known_forge(&name);
        let kind = match get("KIND").as_deref() {
            Some("forgejo" | "gitea") => ForgeKind::Forgejo,
            Some("gitlab") => ForgeKind::Gitlab,
            Some(other) => {
                return Err(format!(
                    "FORGESHELF_FORGE_{key}_KIND must be forgejo, gitea or gitlab, not {other:?}"
                ));
            }
            None => known
                .map(|(k, _)| k)
                .ok_or_else(|| format!("FORGESHELF_FORGE_{key}_KIND is required"))?,
        };
        let url = match get("URL") {
            Some(url) => url,
            None => known
                .map(|(_, u)| u.to_owned())
                .ok_or_else(|| format!("FORGESHELF_FORGE_{key}_URL is required"))?,
        };
        let parsed =
            reqwest::Url::parse(&url).map_err(|e| format!("FORGESHELF_FORGE_{key}_URL: {e}"))?;
        if !matches!(parsed.scheme(), "https" | "http") {
            return Err(format!("FORGESHELF_FORGE_{key}_URL must be http(s)"));
        }
        out.push(ForgeConfig {
            name,
            kind,
            url: url.trim_end_matches('/').to_owned(),
            token: get("TOKEN"),
        });
    }
    Ok(out)
}

/// `FORGESHELF_GITHUB_LOGIN_CLIENT_ID` and `_CLIENT_SECRET` together, plus
/// `_AUTO_CREATE`, `_REQUIRED_GROUP`, `_URL` and `_API_URL` (Enterprise).
fn github_login_config(
    lookup: &impl Fn(&str) -> Option<String>,
    public_url: Option<&str>,
) -> Result<Option<crate::github_login::GithubLoginConfig>, String> {
    let get = |key: &str| {
        lookup(&format!("FORGESHELF_GITHUB_LOGIN_{key}"))
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    };
    let (client_id, client_secret) = match (get("CLIENT_ID"), get("CLIENT_SECRET")) {
        (None, None) => return Ok(None),
        (Some(id), Some(secret)) => (id, secret),
        _ => {
            return Err(
                "FORGESHELF_GITHUB_LOGIN_CLIENT_ID and FORGESHELF_GITHUB_LOGIN_CLIENT_SECRET go together".to_owned(),
            );
        }
    };
    if public_url.is_none() {
        return Err(
            "FORGESHELF_GITHUB_LOGIN_* needs FORGESHELF_PUBLIC_URL: GitHub sends users back to it"
                .to_owned(),
        );
    }
    let url = |key: &str, default: &str| -> Result<String, String> {
        let value = get(key).unwrap_or_else(|| default.to_owned());
        reqwest::Url::parse(&value).map_err(|e| format!("FORGESHELF_GITHUB_LOGIN_{key}: {e}"))?;
        Ok(value.trim_end_matches('/').to_owned())
    };
    Ok(Some(crate::github_login::GithubLoginConfig {
        client_id,
        client_secret,
        auto_create: parse_flag(get("AUTO_CREATE").as_deref()),
        required_group: get("REQUIRED_GROUP"),
        web_url: url("URL", "https://github.com")?,
        api_url: url("API_URL", "https://api.github.com")?,
    }))
}

/// `FORGESHELF_LDAP_URL`, `_BIND_DN`, `_BIND_PASSWORD` and `_USER_BASE`
/// together, plus the attribute names, `_USER_FILTER`, `_NAME`,
/// `_AUTO_CREATE`, `_REQUIRED_GROUP` and `_INSECURE` (tests only).
fn ldap_config(
    lookup: &impl Fn(&str) -> Option<String>,
) -> Result<Option<crate::ldap::LdapConfig>, String> {
    let get = |key: &str| {
        lookup(&format!("FORGESHELF_LDAP_{key}"))
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    };
    let (url, bind_dn, bind_password, user_base) = match (
        get("URL"),
        get("BIND_DN"),
        get("BIND_PASSWORD"),
        get("USER_BASE"),
    ) {
        (None, None, None, None) => return Ok(None),
        (Some(u), Some(d), Some(p), Some(b)) => (u, d, p, b),
        _ => {
            return Err(
                "FORGESHELF_LDAP_URL, _BIND_DN, _BIND_PASSWORD and _USER_BASE go together"
                    .to_owned(),
            );
        }
    };
    if !(url.starts_with("ldaps://") || url.starts_with("ldap://")) {
        return Err(format!(
            "FORGESHELF_LDAP_URL must be ldaps:// or ldap:// (StartTLS), not {url:?}"
        ));
    }
    let user_filter =
        get("USER_FILTER").unwrap_or_else(|| "(&(objectClass=person)(uid={username}))".to_owned());
    if !user_filter.contains("{username}") {
        return Err("FORGESHELF_LDAP_USER_FILTER must contain {username}".to_owned());
    }
    let attr = |key: &str, default: &str| get(key).unwrap_or_else(|| default.to_owned());
    Ok(Some(crate::ldap::LdapConfig {
        url,
        insecure: parse_flag(get("INSECURE").as_deref()),
        bind_dn,
        bind_password,
        user_base,
        user_filter,
        subject_attribute: attr("SUBJECT_ATTRIBUTE", "entryUUID"),
        username_attribute: attr("USERNAME_ATTRIBUTE", "uid"),
        name_attribute: attr("NAME_ATTRIBUTE", "cn"),
        email_attribute: attr("EMAIL_ATTRIBUTE", "mail"),
        group_attribute: attr("GROUP_ATTRIBUTE", "memberOf"),
        name: attr("NAME", "LDAP"),
        auto_create: parse_flag(get("AUTO_CREATE").as_deref()),
        required_group: get("REQUIRED_GROUP"),
    }))
}

/// `1234`, `512M`, `50G`, `1T` (powers of 1024; an optional `B` or `iB`).
fn parse_size(raw: &str) -> Option<u64> {
    let raw = raw.trim().to_ascii_uppercase();
    let raw = raw
        .strip_suffix("IB")
        .or_else(|| raw.strip_suffix('B'))
        .unwrap_or(&raw);
    let (digits, unit) = match raw.char_indices().last()? {
        (i, c) if c.is_ascii_alphabetic() => (&raw[..i], Some(c)),
        _ => (raw, None),
    };
    let shift = match unit {
        None => 0,
        Some('K') => 10,
        Some('M') => 20,
        Some('G') => 30,
        Some('T') => 40,
        Some(_) => return None,
    };
    digits.trim().parse::<u64>().ok()?.checked_mul(1 << shift)
}

fn parse_flag(value: Option<&str>) -> bool {
    value.is_some_and(|raw| {
        matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::Config;

    fn config(vars: &[(&str, &str)]) -> Result<Config, String> {
        let vars: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        Config::from_lookup(|key| vars.get(key).cloned())
    }

    const DB: (&str, &str) = ("DATABASE_URL", "sqlite://test.db?mode=rwc");
    const JWT: (&str, &str) = ("JWT_SECRET", "0123456789abcdef0123456789abcdef");

    #[test]
    fn hsts_is_on_unless_turned_off() {
        assert!(config(&[DB, JWT]).unwrap().hsts);
        assert!(config(&[DB, JWT, ("FORGESHELF_HSTS", "1")]).unwrap().hsts);
        for off in ["0", "off", "false", " No "] {
            assert!(
                !config(&[DB, JWT, ("FORGESHELF_HSTS", off)]).unwrap().hsts,
                "{off}"
            );
        }
    }

    #[test]
    fn the_sigstore_trust_root_is_refreshed_and_cached_next_to_the_cache() {
        use std::path::PathBuf;
        let c = config(&[DB, JWT]).unwrap();
        assert!(c.sigstore_tuf.enabled);
        assert_eq!(
            c.sigstore_tuf.cache_dir,
            Some(PathBuf::from("data/sigstore-tuf"))
        );
        let c = config(&[
            DB,
            JWT,
            ("FORGESHELF_STORAGE_PATH", "/var/lib/forgeshelf/cache"),
        ])
        .unwrap();
        assert_eq!(
            c.sigstore_tuf.cache_dir,
            Some(PathBuf::from("/var/lib/forgeshelf/sigstore-tuf"))
        );
        let s3 = [
            DB,
            JWT,
            ("FORGESHELF_STORAGE", "s3"),
            ("FORGESHELF_S3_BUCKET", "b"),
        ];
        assert_eq!(config(&s3).unwrap().sigstore_tuf.cache_dir, None);
        let mut with_cache = s3.to_vec();
        with_cache.push(("FORGESHELF_SIGSTORE_TUF_CACHE", " /srv/tuf "));
        assert_eq!(
            config(&with_cache).unwrap().sigstore_tuf.cache_dir,
            Some(PathBuf::from("/srv/tuf"))
        );
        // Air-gapped: the embedded root only, nothing cached.
        let c = config(&[DB, JWT, ("FORGESHELF_SIGSTORE_TUF", "0")]).unwrap();
        assert!(!c.sigstore_tuf.enabled);
        assert_eq!(c.sigstore_tuf.cache_dir, None);
    }

    /// A file holding `content`, in a fresh directory.
    fn secret_file(content: &str) -> String {
        let dir = std::env::temp_dir().join(format!("forgeshelf-secret-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("secret");
        std::fs::write(&path, content).unwrap();
        path.to_str().unwrap().to_owned()
    }

    #[test]
    fn any_setting_can_come_from_a_file() {
        let jwt = secret_file("fedcba9876543210fedcba9876543210\n");
        let db = secret_file("postgres://forgeshelf:pw@db/forgeshelf");
        let c = config(&[
            ("DATABASE_URL_FILE", &db),
            ("JWT_SECRET_FILE", &jwt),
            (
                "FORGESHELF_GITHUB_TOKEN_FILE",
                &secret_file("ghp_token\r\n"),
            ),
        ])
        .unwrap();
        assert_eq!(c.jwt_secret, "fedcba9876543210fedcba9876543210");
        assert_eq!(c.database_url, "postgres://forgeshelf:pw@db/forgeshelf");
        assert_eq!(c.github_token.as_deref(), Some("ghp_token"));
    }

    #[test]
    fn an_empty_value_gives_way_to_its_file_but_both_set_is_an_error() {
        let jwt = secret_file("fedcba9876543210fedcba9876543210");
        let c = config(&[DB, ("JWT_SECRET", ""), ("JWT_SECRET_FILE", &jwt)]).unwrap();
        assert_eq!(c.jwt_secret, "fedcba9876543210fedcba9876543210");
        let err = config(&[DB, JWT, ("JWT_SECRET_FILE", &jwt)]).unwrap_err();
        assert!(err.contains("JWT_SECRET or JWT_SECRET_FILE"), "{err}");
    }

    #[test]
    fn an_unreadable_file_is_an_error() {
        let err = config(&[DB, ("JWT_SECRET_FILE", "/nonexistent/forgeshelf")]).unwrap_err();
        assert!(
            err.starts_with("JWT_SECRET_FILE: cannot read /nonexistent/forgeshelf"),
            "{err}"
        );
    }

    #[test]
    fn external_accounts_get_short_sessions_and_tokens() {
        let c = config(&[DB, JWT]).unwrap();
        assert_eq!(
            (c.external_session_hours, c.external_token_max_days),
            (8, 90)
        );
        let c = config(&[
            DB,
            JWT,
            ("FORGESHELF_EXTERNAL_SESSION_HOURS", "2"),
            ("FORGESHELF_EXTERNAL_TOKEN_MAX_DAYS", "30"),
        ])
        .unwrap();
        assert_eq!(
            (c.external_session_hours, c.external_token_max_days),
            (2, 30)
        );
        assert!(config(&[DB, JWT, ("FORGESHELF_EXTERNAL_SESSION_HOURS", "0")]).is_err());
        // Compose passes unset variables as empty strings.
        assert_eq!(
            config(&[DB, JWT, ("FORGESHELF_EXTERNAL_SESSION_HOURS", "")])
                .unwrap()
                .external_session_hours,
            8
        );
        assert!(config(&[DB, JWT, ("FORGESHELF_EXTERNAL_TOKEN_MAX_DAYS", "forever")]).is_err());
    }

    #[test]
    fn apt_metadata_expires_only_when_asked() {
        assert_eq!(config(&[DB, JWT]).unwrap().apt_valid_days, None);
        assert_eq!(
            config(&[DB, JWT, ("FORGESHELF_APT_VALID_DAYS", "")])
                .unwrap()
                .apt_valid_days,
            None
        );
        assert_eq!(
            config(&[DB, JWT, ("FORGESHELF_APT_VALID_DAYS", "7")])
                .unwrap()
                .apt_valid_days,
            Some(7)
        );
        for bad in ["0", "366", "week"] {
            assert!(config(&[DB, JWT, ("FORGESHELF_APT_VALID_DAYS", bad)]).is_err());
        }
    }

    #[test]
    fn github_login_settings_go_together_and_hide_the_secret() {
        assert!(config(&[DB, JWT]).unwrap().github_login.is_none());
        let gh = [
            ("FORGESHELF_GITHUB_LOGIN_CLIENT_ID", "Iv1.abc"),
            ("FORGESHELF_GITHUB_LOGIN_CLIENT_SECRET", "gh-s3cret"),
            ("FORGESHELF_GITHUB_LOGIN_REQUIRED_GROUP", "acme/ops"),
        ];
        let mut vars = vec![DB, JWT, ("FORGESHELF_PUBLIC_URL", "https://pkg.example")];
        vars.extend(gh);
        let c = config(&vars).unwrap();
        let g = c.github_login.as_ref().unwrap();
        assert_eq!(
            (g.web_url.as_str(), g.api_url.as_str()),
            ("https://github.com", "https://api.github.com")
        );
        assert_eq!(g.required_group.as_deref(), Some("acme/ops"));
        assert!(!g.auto_create);
        assert!(!format!("{c:?}").contains("gh-s3cret"));
        let mut without_url = vec![DB, JWT];
        without_url.extend(gh);
        assert!(config(&without_url).is_err());
        assert!(config(&[DB, JWT, ("FORGESHELF_GITHUB_LOGIN_CLIENT_ID", "x")]).is_err());
    }

    #[test]
    fn ldap_settings_go_together_and_hide_the_password() {
        assert!(config(&[DB, JWT]).unwrap().ldap.is_none());
        let ldap = [
            ("FORGESHELF_LDAP_URL", "ldaps://ldap.example:636"),
            ("FORGESHELF_LDAP_BIND_DN", "cn=svc,dc=example,dc=org"),
            ("FORGESHELF_LDAP_BIND_PASSWORD", "ld4p-s3cret"),
            ("FORGESHELF_LDAP_USER_BASE", "ou=people,dc=example,dc=org"),
        ];
        let mut vars = vec![DB, JWT];
        vars.extend(ldap);
        let c = config(&vars).unwrap();
        let l = c.ldap.as_ref().unwrap();
        assert_eq!(
            (l.subject_attribute.as_str(), l.group_attribute.as_str()),
            ("entryUUID", "memberOf")
        );
        assert!(!l.insecure && !l.auto_create);
        assert!(!format!("{c:?}").contains("ld4p-s3cret"));
        assert!(config(&[DB, JWT, ("FORGESHELF_LDAP_URL", "ldaps://x")]).is_err());
        let mut bad = vars.clone();
        bad[2] = ("FORGESHELF_LDAP_URL", "http://ldap.example");
        assert!(config(&bad).is_err());
        let mut no_placeholder = vars.clone();
        no_placeholder.push(("FORGESHELF_LDAP_USER_FILTER", "(uid=alice)"));
        assert!(config(&no_placeholder).is_err());
    }

    #[test]
    fn forges_default_to_codeberg_and_gitlab_and_hide_their_tokens() {
        use shelf_core::model::ForgeKind;
        let c = config(&[DB, JWT]).unwrap();
        let got: Vec<_> = c
            .forges
            .iter()
            .map(|f| (f.name.as_str(), f.kind, f.url.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("codeberg", ForgeKind::Forgejo, "https://codeberg.org"),
                ("gitlab", ForgeKind::Gitlab, "https://gitlab.com")
            ]
        );
        assert!(
            config(&[DB, JWT, ("FORGESHELF_FORGES", "")])
                .unwrap()
                .forges
                .is_empty()
        );
        let c = config(&[
            DB,
            JWT,
            ("FORGESHELF_FORGES", "codeberg, gitlab, my-gitea"),
            ("FORGESHELF_FORGE_MY_GITEA_KIND", "gitea"),
            ("FORGESHELF_FORGE_MY_GITEA_URL", "https://git.example.org/"),
            ("FORGESHELF_FORGE_MY_GITEA_TOKEN", "t0ken-s3cret"),
        ])
        .unwrap();
        assert_eq!(c.forges[2].url, "https://git.example.org");
        assert_eq!(c.forges[2].token.as_deref(), Some("t0ken-s3cret"));
        assert!(!format!("{c:?}").contains("t0ken-s3cret"));
        assert!(config(&[DB, JWT, ("FORGESHELF_FORGES", "github")]).is_err());
        let c = config(&[
            DB,
            JWT,
            ("FORGESHELF_FORGES", "work"),
            ("FORGESHELF_FORGE_WORK_KIND", "gitlab"),
            ("FORGESHELF_FORGE_WORK_URL", "https://gitlab.example.org"),
        ])
        .unwrap();
        assert_eq!(c.forges[0].kind, ForgeKind::Gitlab);
        assert_eq!(c.forges[0].url, "https://gitlab.example.org");
        let err = config(&[
            DB,
            JWT,
            ("FORGESHELF_FORGES", "work"),
            ("FORGESHELF_FORGE_WORK_KIND", "github"),
            ("FORGESHELF_FORGE_WORK_URL", "https://git.example.org"),
        ])
        .unwrap_err();
        assert!(err.contains("forgejo, gitea or gitlab"), "{err}");
        assert!(
            config(&[DB, JWT, ("FORGESHELF_FORGES", "other")]).is_err(),
            "kind and URL needed"
        );
        assert!(config(&[DB, JWT, ("FORGESHELF_FORGES", "Bad Name")]).is_err());
    }

    #[test]
    fn the_metrics_token_is_optional_and_hidden() {
        assert_eq!(config(&[DB, JWT]).unwrap().metrics_token, None);
        assert_eq!(
            config(&[DB, JWT, ("FORGESHELF_METRICS_TOKEN", "")])
                .unwrap()
                .metrics_token,
            None,
            "empty: unset, as Compose passes unset variables"
        );
        let err = config(&[DB, JWT, ("FORGESHELF_METRICS_TOKEN", "  ")]).unwrap_err();
        assert!(err.contains("blank"), "{err}");
        let c = config(&[DB, JWT, ("FORGESHELF_METRICS_TOKEN", " m3trics-s3cret\n")]).unwrap();
        assert_eq!(
            c.metrics_token,
            Some(super::Secret("m3trics-s3cret".into()))
        );
        assert!(!format!("{c:?}").contains("m3trics-s3cret"));

        let empty = secret_file("\n");
        let err = config(&[DB, JWT, ("FORGESHELF_METRICS_TOKEN_FILE", &empty)]).unwrap_err();
        assert!(err.contains("empty file"), "{err}");
        let full = secret_file("m3trics\n");
        assert_eq!(
            config(&[DB, JWT, ("FORGESHELF_METRICS_TOKEN_FILE", &full)])
                .unwrap()
                .metrics_token,
            Some(super::Secret("m3trics".into()))
        );
    }

    #[test]
    fn secrets_keys_are_optional_checked_and_hidden() {
        const KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
        const OLD: &str = "Hx4dHBsaGRgXFhUUExIREA8ODQwLCgkIBwYFBAMCAQA=";
        assert_eq!(config(&[DB, JWT]).unwrap().secrets_keys, None);
        assert_eq!(
            config(&[DB, JWT, ("FORGESHELF_SECRETS_KEY", "")])
                .unwrap()
                .secrets_keys,
            None
        );
        let c = config(&[
            DB,
            JWT,
            ("FORGESHELF_SECRETS_KEY", KEY),
            ("FORGESHELF_SECRETS_OLD_KEYS", &format!(" {OLD} ,")),
        ])
        .unwrap();
        let keys = c.secrets_keys.clone().unwrap();
        assert_eq!(keys.current, super::Secret(KEY.into()));
        assert_eq!(keys.previous, vec![super::Secret(OLD.into())]);
        assert!(keys.keyring().is_ok());
        let shown = format!("{c:?}");
        assert!(!shown.contains(KEY) && !shown.contains(OLD));

        let err = config(&[DB, JWT, ("FORGESHELF_SECRETS_KEY", "too-short")]).unwrap_err();
        assert!(err.contains("openssl rand -base64 32"), "{err}");
        assert!(!err.contains("too-short"), "{err}");
        let err = config(&[DB, JWT, ("FORGESHELF_SECRETS_OLD_KEYS", OLD)]).unwrap_err();
        assert!(err.contains("needs FORGESHELF_SECRETS_KEY"), "{err}");

        let blank = secret_file(" \n");
        let err = config(&[DB, JWT, ("FORGESHELF_SECRETS_KEY_FILE", &blank)]).unwrap_err();
        assert!(
            err.contains("FORGESHELF_SECRETS_KEY_FILE names an empty file"),
            "{err}"
        );
        let err = config(&[
            DB,
            JWT,
            ("FORGESHELF_SECRETS_KEY", KEY),
            ("FORGESHELF_SECRETS_OLD_KEYS_FILE", &blank),
        ])
        .unwrap_err();
        assert!(
            err.contains("FORGESHELF_SECRETS_OLD_KEYS_FILE names an empty file"),
            "{err}"
        );

        let file = secret_file(&format!("{KEY}\n"));
        assert_eq!(
            config(&[DB, JWT, ("FORGESHELF_SECRETS_KEY_FILE", &file)])
                .unwrap()
                .secrets_keys
                .unwrap()
                .current,
            super::Secret(KEY.into())
        );
    }

    #[test]
    fn recipes_are_for_admins_unless_opened() {
        assert!(!config(&[DB, JWT]).unwrap().recipes_for_maintainers);
        assert!(
            config(&[DB, JWT, ("FORGESHELF_RECIPES", "Maintainers")])
                .unwrap()
                .recipes_for_maintainers
        );
        assert!(config(&[DB, JWT, ("FORGESHELF_RECIPES", "all")]).is_err());
    }

    #[test]
    fn local_login_is_all_or_admins() {
        assert!(!config(&[DB, JWT]).unwrap().local_login_admins_only);
        assert!(
            config(&[DB, JWT, ("FORGESHELF_LOCAL_LOGIN", "Admins")])
                .unwrap()
                .local_login_admins_only
        );
        assert!(
            !config(&[DB, JWT, ("FORGESHELF_LOCAL_LOGIN", "all")])
                .unwrap()
                .local_login_admins_only
        );
        assert!(config(&[DB, JWT, ("FORGESHELF_LOCAL_LOGIN", "none")]).is_err());
    }

    #[test]
    fn oidc_settings_go_together_and_need_the_public_url() {
        assert!(config(&[DB, JWT]).unwrap().oidc.is_none());
        let oidc = [
            ("FORGESHELF_OIDC_ISSUER", "https://sso.example/realms/main"),
            ("FORGESHELF_OIDC_CLIENT_ID", "forgeshelf"),
            ("FORGESHELF_OIDC_CLIENT_SECRET", "cl1ent-s3cret"),
            ("FORGESHELF_OIDC_AUTO_CREATE", "1"),
        ];
        let mut vars = vec![DB, JWT, ("FORGESHELF_PUBLIC_URL", "https://pkg.example")];
        vars.extend(oidc);
        let c = config(&vars).unwrap();
        let o = c.oidc.as_ref().unwrap();
        assert!(o.auto_create);
        assert_eq!(o.groups_claim, "groups");
        assert_eq!(o.scopes, ["profile", "email"]);
        assert!(!format!("{c:?}").contains("cl1ent-s3cret"));
        let mut without_url = vec![DB, JWT];
        without_url.extend(oidc);
        assert!(
            config(&without_url)
                .unwrap_err()
                .contains("FORGESHELF_PUBLIC_URL")
        );
        assert!(config(&[DB, JWT, ("FORGESHELF_OIDC_ISSUER", "https://x")]).is_err());
    }

    #[test]
    fn smtp_settings_go_together_and_hide_their_password() {
        assert!(config(&[DB, JWT]).unwrap().smtp.is_none());
        let c = config(&[
            DB,
            JWT,
            ("FORGESHELF_SMTP_URL", "smtp://bot:p4ss@mail.example:587"),
            ("FORGESHELF_SMTP_FROM", "Forgeshelf <bot@example.org>"),
        ])
        .unwrap();
        assert_eq!(
            c.smtp.as_ref().unwrap().from,
            "Forgeshelf <bot@example.org>"
        );
        assert!(!format!("{c:?}").contains("p4ss"));
        assert!(config(&[DB, JWT, ("FORGESHELF_SMTP_URL", "smtp://x")]).is_err());
    }

    #[test]
    fn redacted_urls_never_show_a_password() {
        use super::redact_url;
        assert_eq!(
            redact_url("postgres://forgeshelf:s3cret@db:5432/forgeshelf"),
            "postgres://forgeshelf:***@db:5432/forgeshelf"
        );
        assert_eq!(
            redact_url("sqlite://forgeshelf.db?mode=rwc"),
            "sqlite://forgeshelf.db?mode=rwc"
        );
        assert_eq!(redact_url("smtp://bot@mail:25"), "smtp://***@mail:25");
        assert_eq!(
            redact_url("postgres://db/forgeshelf?user=bot&password=s3cret&sslpassword=k3y#x"),
            "postgres://db/forgeshelf?user=bot&password=***&sslpassword=***"
        );
        assert_eq!(
            redact_url("postgres:forgeshelf?Password=s3cret"),
            "postgres:forgeshelf?Password=***"
        );
        assert_eq!(
            redact_url("postgres://db/x?pass%77ord=s3cret&ssl%50assword=k3y"),
            "postgres://db/x?pass%77ord=***&ssl%50assword=***"
        );
        assert_eq!(
            redact_url("postgres://db/x?password=s3#cr3t&user=bot"),
            "postgres://db/x?password=***&user=bot"
        );
        for (url, secret) in [
            ("bot:s3cret@socks:1080", "s3cret"),
            ("socks5://bot:a://s3cret@socks:1080", "s3cret"),
            ("http://bot:12/s3cret@squid:3128", "s3cret"),
            ("http://bot:p@ss:s3cret@squid:3128", "s3cret"),
            ("smtp://bot:s3cret@mail:587", "s3cret"),
        ] {
            let redacted = redact_url(url);
            assert!(!redacted.contains(secret), "{url}: {redacted}");
            assert!(redacted.contains('@'), "{url}: {redacted}");
        }
    }

    #[test]
    fn invalid_notification_proxies_never_show_a_password() {
        for refused in [
            "bot:pr0xy@squid:3128",
            "bot:pr0xy://squid",
            "ftp://bot:pr0xy@squid:3128",
            "http://bot:pr0xy@",
        ] {
            let err = config(&[DB, JWT, ("FORGESHELF_NOTIFY_PROXY", refused)]).unwrap_err();
            assert!(err.starts_with("FORGESHELF_NOTIFY_PROXY: "), "{err}");
            assert!(!err.contains("pr0xy"), "{err}");
        }
        let err =
            config(&[DB, JWT, ("FORGESHELF_NOTIFY_PROXY", "squid.example:3128")]).unwrap_err();
        assert!(err.contains("expected scheme://host:port"), "{err}");
        let err = config(&[
            DB,
            JWT,
            ("FORGESHELF_NOTIFY_PROXY", "http://3232235777:3128"),
        ]);
        assert!(
            err.is_ok(),
            "http:// rewrites numeric addresses itself: {err:?}"
        );
        let err = config(&[
            DB,
            JWT,
            ("FORGESHELF_NOTIFY_PROXY", "socks5h://3232235777:1080"),
        ])
        .unwrap_err();
        assert!(err.contains("dotted"), "{err}");
    }

    #[test]
    fn the_forge_proxy_is_socks5_only_and_hides_its_password() {
        assert_eq!(config(&[DB, JWT]).unwrap().forge_proxy, None);
        assert_eq!(
            config(&[DB, JWT, ("FORGESHELF_FORGE_PROXY", " ")])
                .unwrap()
                .forge_proxy,
            None
        );
        let c = config(&[
            DB,
            JWT,
            ("FORGESHELF_FORGE_PROXY", "socks5://bot:pr0xy@socks:1080"),
        ])
        .unwrap();
        assert_eq!(
            c.forge_proxy.as_deref(),
            Some("socks5://bot:pr0xy@socks:1080")
        );
        assert!(!format!("{c:?}").contains("pr0xy"));
        for refused in [
            "http://bot:pr0xy@squid:3128",
            "https://bot:pr0xy@squid:3128",
            "socks5h://bot:pr0xy@socks:1080",
            "socks4://bot:pr0xy@socks:1080",
            "bot:pr0xy@socks:1080",
            "bot:pr0xy://socks:1080",
            "socks5://bot:a://pr0xy@socks:1080",
            "socks5://bot:pr0xy@",
            "not a url",
        ] {
            let err = config(&[DB, JWT, ("FORGESHELF_FORGE_PROXY", refused)]).unwrap_err();
            assert!(err.starts_with("FORGESHELF_FORGE_PROXY: "), "{err}");
            assert!(!err.contains("pr0xy"), "{err}");
        }
        let err = config(&[DB, JWT, ("FORGESHELF_FORGE_PROXY", "http://squid:3128")]).unwrap_err();
        assert!(err.contains("only socks5://"), "{err}");
    }

    #[test]
    fn notification_egress_is_read_and_hides_the_proxy_password() {
        assert_eq!(
            config(&[DB, JWT]).unwrap().notify_egress,
            crate::notify::Egress::default()
        );
        let c = config(&[
            DB,
            JWT,
            ("FORGESHELF_NOTIFY_ALLOWED_HOSTS", " Hooks.LAN, 10.0.0.5 ,"),
            ("FORGESHELF_NOTIFY_PROXY", "http://bot:pr0xy@squid:3128"),
        ])
        .unwrap();
        assert_eq!(c.notify_egress.allowed_hosts, ["hooks.lan", "10.0.0.5"]);
        assert_eq!(
            c.notify_egress.proxy.as_deref(),
            Some("http://bot:pr0xy@squid:3128")
        );
        assert!(!format!("{c:?}").contains("pr0xy"));
        assert!(config(&[DB, JWT, ("FORGESHELF_NOTIFY_PROXY", "not a url")]).is_err());
        let c = config(&[
            DB,
            JWT,
            (
                "FORGESHELF_NOTIFY_ALLOWED_HOSTS",
                "Bücher.LAN.,[FD00:0::1],fd00::2",
            ),
        ])
        .unwrap();
        assert_eq!(
            c.notify_egress.allowed_hosts,
            ["xn--bcher-kva.lan", "fd00::1", "fd00::2"]
        );
        for bad in [
            "*.lan",
            "10.0.0.0/8",
            "ntfy:80",
            "http://ntfy",
            "a b",
            "hooks\\evil",
            "hooks%2eevil",
        ] {
            assert!(
                config(&[DB, JWT, ("FORGESHELF_NOTIFY_ALLOWED_HOSTS", bad)]).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn the_public_url_is_checked_and_trimmed() {
        assert_eq!(config(&[DB, JWT]).unwrap().public_url, None);
        let c = config(&[
            DB,
            JWT,
            ("FORGESHELF_PUBLIC_URL", "https://pkg.example.org/"),
        ])
        .unwrap();
        assert_eq!(c.public_url.as_deref(), Some("https://pkg.example.org"));
        assert!(config(&[DB, JWT, ("FORGESHELF_PUBLIC_URL", "pkg.example.org")]).is_err());
    }

    #[test]
    fn cache_limits_are_read_with_units() {
        let c = config(&[DB, JWT]).unwrap();
        assert_eq!(c.cache_policy, Default::default());
        let c = config(&[
            DB,
            JWT,
            ("FORGESHELF_CACHE_MAX_SIZE", "50G"),
            ("FORGESHELF_CACHE_MAX_IDLE_DAYS", "90"),
        ])
        .unwrap();
        assert_eq!(c.cache_policy.max_bytes, Some(50 << 30));
        assert_eq!(c.cache_policy.max_idle, Some(chrono::Duration::days(90)));
        assert_eq!(super::parse_size("512MiB"), Some(512 << 20));
        assert_eq!(super::parse_size("1234"), Some(1234));
        for bad in ["", "G", "12X", "-1G", "99999999999T"] {
            assert_eq!(super::parse_size(bad), None, "{bad}");
        }
        assert!(config(&[DB, JWT, ("FORGESHELF_CACHE_MAX_SIZE", "lots")]).is_err());
        assert!(config(&[DB, JWT, ("FORGESHELF_CACHE_MAX_IDLE_DAYS", "0")]).is_err());
    }

    #[test]
    fn the_spool_sits_next_to_the_cache_unless_set() {
        let c = config(&[DB, JWT]).unwrap();
        assert_eq!(c.spool.dir, std::path::PathBuf::from("data/spool"));
        assert_eq!(
            c.spool.store_dir,
            Some(std::path::PathBuf::from("data/cache"))
        );
        assert_eq!(c.spool.max_downloads, crate::cache::DEFAULT_MAX_DOWNLOADS);
        let c = config(&[
            DB,
            JWT,
            ("FORGESHELF_STORAGE", "s3"),
            ("FORGESHELF_S3_BUCKET", "b"),
        ])
        .unwrap();
        assert_eq!(c.spool.dir, std::env::temp_dir());
        assert_eq!(c.spool.min_free, crate::cache::DEFAULT_MIN_FREE);
        assert_eq!(
            c.spool.max_per_client,
            crate::cache::DEFAULT_MAX_DOWNLOADS_PER_CLIENT
        );
        let c = config(&[DB, JWT, ("FORGESHELF_MAX_DOWNLOADS_PER_CLIENT", "2")]).unwrap();
        assert_eq!(c.spool.max_per_client, 2);
        assert!(config(&[DB, JWT, ("FORGESHELF_MAX_DOWNLOADS_PER_CLIENT", "0")]).is_err());
        assert_eq!(
            config(&[DB, JWT]).unwrap().spool.max_per_origin,
            crate::cache::DEFAULT_MAX_DOWNLOADS_PER_ORIGIN
        );
        let c = config(&[DB, JWT, ("FORGESHELF_MAX_DOWNLOADS_PER_ORIGIN", "16")]).unwrap();
        assert_eq!(c.spool.max_per_origin, 16);
        assert!(config(&[DB, JWT, ("FORGESHELF_MAX_DOWNLOADS_PER_ORIGIN", "none")]).is_err());
        let c = config(&[DB, JWT, ("FORGESHELF_MIN_FREE_SPACE", "5G")]).unwrap();
        assert_eq!(c.spool.min_free, 5 << 30);
        assert!(config(&[DB, JWT, ("FORGESHELF_MIN_FREE_SPACE", "lots")]).is_err());
        let c = config(&[
            DB,
            JWT,
            ("FORGESHELF_SPOOL_DIR", "/var/spool/forgeshelf"),
            ("FORGESHELF_MAX_DOWNLOADS", "4"),
        ])
        .unwrap();
        assert_eq!(
            c.spool.dir,
            std::path::PathBuf::from("/var/spool/forgeshelf")
        );
        assert_eq!(c.spool.max_downloads, 4);
        for bad in ["0", "many", "5000"] {
            assert!(
                config(&[DB, JWT, ("FORGESHELF_MAX_DOWNLOADS", bad)]).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn secrets_never_show_in_debug_output() {
        let c = config(&[
            (
                "DATABASE_URL",
                "postgres://forgeshelf:pg-s3cret@db:5432/forgeshelf",
            ),
            ("JWT_SECRET", "jwt-secret-jwt-secret-jwt-secret-xx"),
            ("FORGESHELF_GITHUB_TOKEN", "ghp_token"),
        ])
        .unwrap();
        let debug = format!("{c:?}");
        for secret in ["pg-s3cret", "jwt-secret", "ghp_token"] {
            assert!(!debug.contains(secret), "{secret} in {debug}");
        }
        assert!(debug.contains("postgres://forgeshelf:***@db:5432/forgeshelf"));
    }

    #[test]
    fn storage_is_a_local_directory_or_an_s3_bucket() {
        let c = config(&[DB, JWT]).unwrap();
        assert_eq!(
            c.storage,
            shelf_storage::StorageConfig::Fs {
                root: "data/cache".into()
            }
        );
        let c = config(&[
            DB,
            JWT,
            ("FORGESHELF_STORAGE", "s3"),
            ("FORGESHELF_S3_BUCKET", "cache"),
            ("FORGESHELF_S3_ENDPOINT", "https://s3.example"),
            ("FORGESHELF_S3_SECRET_ACCESS_KEY", "s3cret"),
        ])
        .unwrap();
        assert!(
            matches!(&c.storage, shelf_storage::StorageConfig::S3 { bucket, prefix, .. } if bucket == "cache" && prefix == "forgeshelf")
        );
        assert!(!format!("{c:?}").contains("s3cret"));
        assert!(config(&[DB, JWT, ("FORGESHELF_STORAGE", "s3")]).is_err());
        assert!(config(&[DB, JWT, ("FORGESHELF_STORAGE", "ftp")]).is_err());
    }

    #[test]
    fn session_lifetime_is_bounded() {
        assert!(config(&[DB, JWT, ("JWT_TTL_HOURS", "99999999999")]).is_err());
        assert_eq!(
            config(&[DB, JWT, ("JWT_TTL_HOURS", "8784")])
                .unwrap()
                .jwt_ttl_hours,
            8784
        );
    }

    #[test]
    fn the_signing_passphrase_never_shows_in_debug_output() {
        let c = config(&[
            DB,
            JWT,
            ("FORGESHELF_SIGNING_KEY_FILE", " /run/secrets/key.asc "),
            ("FORGESHELF_SIGNING_KEY_PASSPHRASE", "hunter2"),
        ])
        .unwrap();
        assert_eq!(c.signing_key_file.as_deref(), Some("/run/secrets/key.asc"));
        assert_eq!(
            c.signing_key_passphrase.as_ref().map(|p| p.0.as_str()),
            Some("hunter2")
        );
        assert!(!format!("{c:?}").contains("hunter2"));
    }

    #[test]
    fn defaults_are_local_and_strict() {
        let c = config(&[DB, JWT]).unwrap();
        assert_eq!(c.jwt_ttl_hours, 168);
        assert_eq!(c.initial_admin, None);
        assert_eq!(c.bind_addr, "127.0.0.1:8080");
        assert_eq!(c.database_url, "sqlite://test.db?mode=rwc");
        assert!(!c.dev_mode);
        assert!(c.allowed_origins.is_empty());
    }

    #[test]
    fn origins_are_trimmed_and_empty_entries_dropped() {
        let c = config(&[
            DB,
            JWT,
            (
                "FORGESHELF_ALLOWED_ORIGINS",
                " https://a.example , ,https://b.example",
            ),
        ])
        .unwrap();
        assert_eq!(
            c.allowed_origins,
            ["https://a.example", "https://b.example"]
        );
    }

    #[test]
    fn dev_mode_is_refused_on_a_public_bind() {
        let err =
            config(&[("FORGESHELF_DEV_MODE", "1"), ("BIND_ADDR", "0.0.0.0:8080")]).unwrap_err();
        assert!(err.contains("loopback"), "{err}");
        assert!(
            config(&[
                ("FORGESHELF_DEV_MODE", "true"),
                ("BIND_ADDR", "127.0.0.1:9000")
            ])
            .unwrap()
            .dev_mode
        );
    }

    #[test]
    fn unknown_flag_values_mean_off() {
        assert!(
            !config(&[DB, JWT, ("FORGESHELF_DEV_MODE", "maybe")])
                .unwrap()
                .dev_mode
        );
    }

    #[test]
    fn jwt_secret_is_required_and_long_outside_dev_mode() {
        assert!(
            config(&[DB])
                .unwrap_err()
                .contains("JWT_SECRET is required")
        );
        assert!(
            config(&[DB, ("JWT_SECRET", "short")])
                .unwrap_err()
                .contains("at least 32")
        );
        assert_eq!(
            config(&[("FORGESHELF_DEV_MODE", "1")]).unwrap().jwt_secret,
            super::DEV_JWT_SECRET
        );
    }

    #[test]
    fn jwt_ttl_must_be_positive() {
        assert!(config(&[DB, JWT, ("JWT_TTL_HOURS", "0")]).is_err());
        assert_eq!(
            config(&[DB, JWT, ("JWT_TTL_HOURS", "12")])
                .unwrap()
                .jwt_ttl_hours,
            12
        );
    }

    #[test]
    fn initial_admin_needs_a_password() {
        let c = config(&[DB, JWT, ("FORGESHELF_ADMIN_USERNAME", "root")]).unwrap();
        assert_eq!(c.initial_admin, None);
        let c = config(&[DB, JWT, ("FORGESHELF_ADMIN_PASSWORD", "s3cret")]).unwrap();
        let admin = c.initial_admin.unwrap();
        assert_eq!(admin.username, "admin");
        assert!(
            !format!("{admin:?}").contains("s3cret"),
            "password never logged"
        );
    }

    #[test]
    fn polling_is_on_unless_disabled() {
        assert!(config(&[DB, JWT]).unwrap().polling);
        assert!(
            !config(&[DB, JWT, ("FORGESHELF_POLLING", "off")])
                .unwrap()
                .polling
        );
        assert_eq!(
            config(&[DB, JWT, ("FORGESHELF_GITHUB_TOKEN", " ")])
                .unwrap()
                .github_token,
            None
        );
    }

    #[test]
    fn database_url_is_required_outside_dev_mode() {
        assert!(config(&[JWT]).unwrap_err().contains("DATABASE_URL"));
        assert_eq!(
            config(&[("FORGESHELF_DEV_MODE", "1")])
                .unwrap()
                .database_url,
            super::IN_MEMORY_DATABASE_URL
        );
    }
}
