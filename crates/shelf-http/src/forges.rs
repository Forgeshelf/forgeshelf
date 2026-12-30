//! The forges' guards at startup, through `FORGESHELF_FORGE_PROXY`.

use std::time::Duration;

use shelf_forge::{Checked, Guard};

use crate::config::redact_url;

/// The guards of the forges, in configuration order, and the checks that
/// could not conclude.
pub struct ForgeGuards {
    pub guards: Vec<Guard>,
    pub warnings: Vec<String>,
}

/// The guards of the forges at `base_urls`, through `proxy` if any. A
/// forge on the proxy's own host cannot be reached through it: the first
/// one, in configuration order, is refused. Its name is compared first,
/// without lookups; then the addresses, all forges at once and within
/// `deadline`. A check that cannot conclude gives a warning: every
/// request is checked again anyway.
pub async fn forge_guards(
    base_urls: &[&str],
    proxy: Option<&str>,
    deadline: Duration,
) -> Result<ForgeGuards, String> {
    let guards = base_urls
        .iter()
        .map(|url| {
            let guard = Guard::for_forge(url);
            match proxy {
                Some(proxy) => guard
                    .through(proxy)
                    .map_err(|e| format!("FORGESHELF_FORGE_PROXY: {e}")),
                None => Ok(guard),
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut warnings = Vec::new();
    if proxy.is_none() {
        return Ok(ForgeGuards { guards, warnings });
    }
    let refused = |url: &str, e: shelf_forge::ForgeError| {
        format!(
            "forge {} is on the host of FORGESHELF_FORGE_PROXY, which cannot reach it: {e}",
            redact_url(url)
        )
    };
    for (guard, url) in guards.iter().zip(base_urls) {
        guard.check(url).map_err(|e| refused(url, e))?;
    }
    let deadline = tokio::time::Instant::now() + deadline;
    let checks = guards.iter().zip(base_urls).map(|(guard, url)| {
        tokio::time::timeout_at(deadline, guard.check_resolved_conclusively(url))
    });
    let outcomes = futures_util::future::join_all(checks).await;
    for (url, outcome) in base_urls.iter().zip(outcomes) {
        let reason = match outcome {
            Ok(Ok(Checked::Clear)) => continue,
            Ok(Ok(Checked::Inconclusive(reason))) => reason,
            Ok(Err(e)) => return Err(refused(url, e)),
            Err(_) => "its lookup took too long".to_owned(),
        };
        warnings.push(format!(
            "forge {}: not checked against FORGESHELF_FORGE_PROXY: {reason}",
            redact_url(url)
        ));
    }
    Ok(ForgeGuards { guards, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEADLINE: Duration = Duration::from_secs(10);

    /// Tests taking lookup slots run one at a time: any test using the
    /// guard's waiting lookup slots must hold it.
    static SLOTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[tokio::test]
    async fn a_forge_named_like_the_proxy_is_refused_even_past_the_deadline() {
        let Err(err) = forge_guards(
            &["https://example.org", "https://git.invalid"],
            Some("socks5://git.invalid:1080"),
            Duration::ZERO,
        )
        .await
        else {
            panic!("accepted");
        };
        assert!(err.contains("https://git.invalid"), "{err}");
    }

    #[tokio::test]
    async fn a_forge_resolving_to_the_proxy_is_refused_first_in_order() {
        let _slots = SLOTS.lock().await;
        let Err(err) = forge_guards(
            &["http://localhost:3000", "http://localhost:4000"],
            Some("socks5://127.0.0.1:1080"),
            DEADLINE,
        )
        .await
        else {
            panic!("accepted");
        };
        assert!(err.contains("http://localhost:3000"), "{err}");
    }

    #[tokio::test]
    async fn checks_that_cannot_conclude_are_warnings() {
        let _slots = SLOTS.lock().await;
        // .invalid never resolves (RFC 6761).
        let started = forge_guards(
            &["https://forge.invalid", "https://bot:s3cret@127.0.0.3"],
            Some("socks5://127.0.0.2:1080"),
            DEADLINE,
        )
        .await
        .unwrap();
        assert_eq!(started.guards.len(), 2);
        assert_eq!(started.warnings.len(), 1, "{:?}", started.warnings);
        assert!(
            started.warnings[0].contains("forge.invalid"),
            "{:?}",
            started.warnings
        );
        let late = forge_guards(
            &["https://bot:s3cret@forge.invalid"],
            Some("socks5://127.0.0.2:1080"),
            Duration::ZERO,
        )
        .await
        .unwrap();
        // Past the deadline, the lookup may still conclude first.
        assert_eq!(late.warnings.len(), 1, "{:?}", late.warnings);
        let warning = &late.warnings[0];
        assert!(
            warning.contains("forge.invalid")
                && warning.contains(": not checked against FORGESHELF_FORGE_PROXY: "),
            "{warning}"
        );
        assert!(
            [
                "its lookup took too long",
                "forge.invalid does not resolve",
                "the lookup timed out",
                "no lookup slot was free",
            ]
            .iter()
            .any(|reason| warning.ends_with(reason)),
            "{warning}"
        );
        assert!(!late.warnings[0].contains("s3cret"), "{:?}", late.warnings);
    }

    #[tokio::test]
    async fn a_proxy_name_that_does_not_resolve_is_a_warning() {
        let _slots = SLOTS.lock().await;
        let started = forge_guards(
            &["http://localhost:3000"],
            Some("socks5://proxy.invalid:1080"),
            DEADLINE,
        )
        .await
        .unwrap();
        assert_eq!(started.warnings.len(), 1, "{:?}", started.warnings);
        assert!(
            started.warnings[0].contains("http://localhost:3000"),
            "{:?}",
            started.warnings
        );
    }

    #[tokio::test(start_paused = true)]
    async fn no_free_lookup_slot_is_a_warning() {
        use shelf_forge::test_hooks::{FakeLookup, fake_lookup};
        let _slots = SLOTS.lock().await;
        let public: std::net::IpAddr = "140.82.112.3".parse().unwrap();
        fake_lookup(
            "hung.forges.test",
            FakeLookup::new(Duration::from_secs(7), vec![public]),
        );
        fake_lookup(
            "drained.forges.test",
            FakeLookup::new(Duration::ZERO, vec![public]),
        );
        let strict = Guard::strict();
        let hung: Vec<_> = (0..shelf_forge::WAITING_LOOKUP_SLOTS)
            .map(|_| {
                let strict = strict.clone();
                tokio::spawn(async move {
                    strict
                        .check_resolved_conclusively("http://hung.forges.test/")
                        .await
                })
            })
            .collect();
        tokio::time::sleep(Duration::from_millis(200)).await;
        let started = forge_guards(
            &["https://slots.forges.test"],
            Some("socks5://127.0.0.2:1080"),
            DEADLINE,
        )
        .await
        .unwrap();
        assert_eq!(started.warnings.len(), 1, "{:?}", started.warnings);
        assert!(
            started.warnings[0].contains("no lookup slot was free"),
            "{:?}",
            started.warnings
        );
        for h in hung {
            h.await.unwrap().unwrap();
        }
        let drained = futures_util::future::join_all(
            (0..shelf_forge::WAITING_LOOKUP_SLOTS)
                .map(|_| strict.check_resolved_conclusively("http://drained.forges.test/")),
        )
        .await;
        assert!(
            drained.iter().all(|c| matches!(c, Ok(Checked::Clear))),
            "{drained:?}"
        );
    }

    #[tokio::test]
    async fn without_a_proxy_nothing_is_looked_up() {
        let started = forge_guards(&["https://forge.invalid"], None, Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(started.guards.len(), 1);
        assert!(started.warnings.is_empty());
    }
}
