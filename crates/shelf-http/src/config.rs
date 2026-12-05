//! Server configuration, read from environment variables.

use std::net::ToSocketAddrs;

const DEFAULT_BIND_ADDR: &str = "127.0.0.1:8080";
/// Dev-mode default: wiped on every restart.
pub const IN_MEMORY_DATABASE_URL: &str = "sqlite::memory:";

/// Runtime configuration of the HTTP server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// `BIND_ADDR`, default `127.0.0.1:8080`.
    pub bind_addr: String,
    /// `DATABASE_URL`: `sqlite://…?mode=rwc` or `postgres://…`. Required,
    /// except in dev mode where it defaults to an in-memory SQLite database.
    pub database_url: String,
    /// `FORGESHELF_DEV_MODE`: permissive CORS. Only allowed on a loopback bind.
    pub dev_mode: bool,
    /// `FORGESHELF_ALLOWED_ORIGINS`: comma-separated origins allowed by CORS
    /// outside dev mode. Empty means same-origin only (the web front is served
    /// behind the same reverse proxy).
    pub allowed_origins: Vec<String>,
}

impl Config {
    /// Read the configuration from the process environment.
    pub fn from_env() -> Result<Self, String> {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    /// Read the configuration through `lookup`, so tests never touch the
    /// process environment.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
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
        let allowed_origins = lookup("FORGESHELF_ALLOWED_ORIGINS")
            .map(|raw| {
                raw.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();

        let config = Self {
            bind_addr,
            database_url,
            dev_mode,
            allowed_origins,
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

    #[test]
    fn defaults_are_local_and_strict() {
        let c = config(&[DB]).unwrap();
        assert_eq!(c.bind_addr, "127.0.0.1:8080");
        assert_eq!(c.database_url, "sqlite://test.db?mode=rwc");
        assert!(!c.dev_mode);
        assert!(c.allowed_origins.is_empty());
    }

    #[test]
    fn origins_are_trimmed_and_empty_entries_dropped() {
        let c = config(&[
            DB,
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
            !config(&[DB, ("FORGESHELF_DEV_MODE", "maybe")])
                .unwrap()
                .dev_mode
        );
    }

    #[test]
    fn database_url_is_required_outside_dev_mode() {
        assert!(config(&[]).unwrap_err().contains("DATABASE_URL"));
        assert_eq!(
            config(&[("FORGESHELF_DEV_MODE", "1")])
                .unwrap()
                .database_url,
            super::IN_MEMORY_DATABASE_URL
        );
    }
}
