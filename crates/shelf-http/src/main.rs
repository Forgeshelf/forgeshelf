//! `forgeshelf` binary: starts the HTTP server.

use std::sync::Arc;

use actix_web::middleware::{Condition, Logger, from_fn};
use actix_web::{App, HttpServer, web};
use shelf_core::model::{ForgeKind, Role};
use shelf_core::repository::{ForgeRepository, UserRepository};
use shelf_core::user::NewUser;
use shelf_http::auth::{AuthSettings, hash_password};
use shelf_http::config::{Config, DEV_JWT_SECRET, IN_MEMORY_DATABASE_URL, InitialAdmin};
use shelf_http::rbac::Rbac;
use shelf_http::worker::{self, IndexTrigger, PollTrigger};
use shelf_http::{build_cors, configure, request_id};
use shelf_persistence::SeaOrmRepository;

fn fatal(message: impl std::fmt::Display) -> std::io::Error {
    std::io::Error::other(message.to_string())
}

/// Startup checks of the forges against the forge proxy share this
/// deadline: a DNS server that does not answer must not hold the start.
const FORGE_CHECKS: std::time::Duration = std::time::Duration::from_secs(10);

/// Encrypts the channels stored in clear or with an earlier key. Those
/// that do not decrypt are reported, and fail their deliveries.
async fn seal_channels(repo: &SeaOrmRepository, keyed: bool) -> std::io::Result<()> {
    let report = repo
        .seal_channels()
        .await
        .map_err(|e| fatal(format!("encrypting notification channels: {e}")))?;
    if report.sealed > 0 {
        log::info!(
            "encrypted the settings of {} notification channel(s)",
            report.sealed
        );
    }
    if !keyed {
        log::warn!(
            "FORGESHELF_SECRETS_KEY not set: notification channel settings are stored \
             in clear in the database ({} webhook or ntfy channel(s) now)",
            report.in_clear
        );
        if !report.unreadable.is_empty() {
            log::warn!(
                "notification channels were encrypted before: without FORGESHELF_SECRETS_KEY, \
                 those created or edited from now on are stored unencrypted"
            );
        }
    }
    for channel in &report.unreadable {
        log::error!(
            "notification channel {:?} ({}): {}",
            channel.name,
            channel.id,
            shelf_http::notify::unreadable(&channel.reason)
        );
    }
    Ok(())
}

/// Create the first administrator when the database holds no user.
async fn ensure_initial_admin(
    repo: &SeaOrmRepository,
    admin: Option<&InitialAdmin>,
) -> std::io::Result<()> {
    if repo.count_users().await.map_err(fatal)? > 0 {
        return Ok(());
    }
    let Some(admin) = admin else {
        log::warn!(
            "no user yet: set FORGESHELF_ADMIN_PASSWORD (and optionally \
             FORGESHELF_ADMIN_USERNAME) to create the first administrator"
        );
        return Ok(());
    };
    let password = admin.password.clone();
    let password_hash = web::block(move || hash_password(&password))
        .await
        .map_err(fatal)?
        .map_err(fatal)?;
    let user = repo
        .create_user(NewUser {
            username: admin.username.clone(),
            display_name: admin.username.clone(),
            password_hash,
            role: Role::Admin,
        })
        .await
        .map_err(fatal)?;
    log::info!("created initial administrator {:?}", user.username);
    Ok(())
}

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    env_logger::init_from_env(env_logger::Env::new().default_filter_or("info"));

    let config = Config::from_env().unwrap_or_else(|message| {
        eprintln!("{message}");
        std::process::exit(1);
    });
    if config.dev_mode {
        log::warn!("FORGESHELF_DEV_MODE is on: CORS accepts any origin");
    }
    if config.database_url == IN_MEMORY_DATABASE_URL {
        log::warn!("using an in-memory database, wiped on every restart");
    }
    if let Some(dir) = &config.web_dir {
        shelf_http::web_ui::check_dir(dir).map_err(fatal)?;
        log::info!("serving the web interface from {}", dir.display());
    }
    if config.jwt_secret == DEV_JWT_SECRET {
        log::warn!("JWT_SECRET not set: signing sessions with the public dev key");
    }

    let db = shelf_persistence::connect(&config.database_url)
        .await
        .map_err(|e| fatal(format!("database connection failed: {e}")))?;
    shelf_persistence::run_migrations(&db)
        .await
        .map_err(|e| fatal(format!("migrations failed: {e}")))?;
    log::info!("database ready, migrations applied");
    let repo = match &config.secrets_keys {
        Some(keys) => {
            let keyring = keys.keyring().map_err(fatal)?;
            log::info!(
                "notification channel settings encrypted with key {}",
                keyring.current_id()
            );
            SeaOrmRepository::new(db).with_keyring(keyring)
        }
        None => SeaOrmRepository::new(db),
    };
    seal_channels(&repo, config.secrets_keys.is_some()).await?;

    ensure_initial_admin(&repo, config.initial_admin.as_ref()).await?;
    let rbac = Rbac::bootstrap(&repo)
        .await
        .map_err(|e| fatal(format!("permission bootstrap failed: {e}")))?;
    let mut auth = AuthSettings::new(&config.jwt_secret, config.jwt_ttl_hours).map_err(fatal)?;
    auth.trust_proxy = config.trusted_proxy;
    auth.public_https = config
        .public_url
        .as_deref()
        .is_some_and(|url| url.starts_with("https://"));
    auth.local_login_admins_only = config.local_login_admins_only;
    auth.external_ttl = chrono::Duration::hours(config.external_session_hours);
    auth.external_token_max_days = config.external_token_max_days;

    let store = shelf_storage::BlobStore::open(&config.storage)
        .map_err(|e| fatal(format!("binary cache storage: {e}")))?;
    log::info!("binary cache in {}", store.describe());

    let signing = shelf_http::signing::load_instance_key(&repo, &config)
        .await
        .map_err(fatal)?;
    log::info!(
        "repositories signed with {} key {}",
        signing.signer.algorithm(),
        signing.signer.fingerprint()
    );

    let github = repo.find_forge(ForgeKind::Github).await.map_err(fatal)?;
    let base_urls: Vec<&str> = std::iter::once(github.base_url.as_str())
        .chain(config.forges.iter().map(|f| f.url.as_str()))
        .collect();
    let started =
        shelf_http::forges::forge_guards(&base_urls, config.forge_proxy.as_deref(), FORGE_CHECKS)
            .await
            .map_err(fatal)?;
    for warning in &started.warnings {
        log::warn!("{warning}");
    }
    let mut guards = started.guards.into_iter();
    let mut entries = vec![shelf_forge::ForgeEntry {
        id: github.id,
        name: github.name.clone(),
        client: Arc::new(
            shelf_forge::GitHub::with_guard(
                &github.base_url,
                config.github_token.clone(),
                guards.next().expect("one guard per forge"),
            )
            .map_err(fatal)?,
        ),
    }];
    for forge in &config.forges {
        // Lost to a concurrent write (deadlock, serialization failure, locked
        // database), or another instance inserted the forge first: once more.
        let info = match repo.upsert_forge(forge.kind, &forge.name, &forge.url).await {
            Ok(info) => info,
            Err(
                e @ (shelf_core::repository::PersistenceError::Conflict(_)
                | shelf_core::repository::PersistenceError::UniqueViolation(_)),
            ) => {
                log::warn!(
                    "updating forge {} lost a race, trying again: {e}",
                    forge.name
                );
                repo.upsert_forge(forge.kind, &forge.name, &forge.url)
                    .await
                    .map_err(fatal)?
            }
            Err(e) => return Err(fatal(e)),
        };
        let guard = guards.next().expect("one guard per forge");
        let client: Arc<dyn shelf_forge::Forge> = match forge.kind {
            ForgeKind::Forgejo => Arc::new(
                shelf_forge::Forgejo::with_guard(&forge.url, forge.token.clone(), guard)
                    .map_err(fatal)?,
            ),
            ForgeKind::Gitlab => Arc::new(
                shelf_forge::GitLab::with_guard(&forge.url, forge.token.clone(), guard)
                    .map_err(fatal)?,
            ),
            ForgeKind::Github => {
                return Err(fatal("GitHub is configured with FORGESHELF_GITHUB_TOKEN"));
            }
        };
        log::info!(
            "forge {} ({}, {})",
            forge.name,
            forge.kind.as_str(),
            shelf_http::config::redact_url(&forge.url)
        );
        entries.push(shelf_forge::ForgeEntry {
            id: info.id,
            name: info.name,
            client,
        });
    }
    let forges = Arc::new(shelf_forge::ForgeSet::new(entries).map_err(fatal)?);
    let forge: Arc<dyn shelf_forge::Forge> = forges.clone();
    if config.public_url.is_none() {
        log::warn!(
            "FORGESHELF_PUBLIC_URL not set: F-Droid indexes announce a relative address, \
             from which F-Droid clients cannot download"
        );
    }
    if config.github_token.is_none() {
        log::warn!("FORGESHELF_GITHUB_TOKEN not set: GitHub allows 60 requests per hour");
    }
    let icons = web::Data::new(shelf_http::icons::IconCache::new(
        store.clone(),
        forge.clone(),
        Arc::new(repo.clone()),
    ));
    // The Sigstore trust root of the keyless upstream checks: embedded,
    // then refreshed with TUF at startup and every day.
    let trust_root = Arc::new(shelf_signing::sigstore::TrustRoot::new(
        config.sigstore_tuf.clone(),
    ));
    if config.sigstore_tuf.enabled {
        worker::spawn_trust_root_refresh(trust_root.clone());
    } else {
        log::info!("FORGESHELF_SIGSTORE_TUF is off: keyless checks use the embedded Sigstore root");
    }
    let builder = Arc::new(
        shelf_sync::Builder::new(
            Arc::new(repo.clone()),
            forge.clone(),
            Arc::new(store.clone()),
        )
        .with_trust_root(trust_root),
    );
    let built_forge: Arc<dyn shelf_forge::Forge> = Arc::new(
        shelf_http::built::BuiltAwareForge::new(forge.clone(), store.clone()),
    );
    // Earlier versions spooled to the temporary directory.
    let mut stale = shelf_http::cache::remove_stale_spools(&config.spool.dir);
    if config.spool.dir != std::env::temp_dir() {
        stale += shelf_http::cache::remove_stale_spools(&std::env::temp_dir());
    }
    if stale > 0 {
        log::info!("removed {stale} spool directories left by an earlier run");
    }
    let cache = Arc::new(
        shelf_http::cache::PackageCache::new(store, forge.clone(), Arc::new(repo.clone()))
            .with_spool(config.spool.clone()),
    );
    let spool = cache.prepare_spool().map_err(|e| {
        fatal(format!(
            "spool directory {} (FORGESHELF_SPOOL_DIR): {e}",
            config.spool.dir.display()
        ))
    })?;
    log::info!("download spool: {}", spool.display());
    let janitor = Arc::new(
        shelf_http::janitor::Janitor::new(
            cache.clone(),
            Arc::new(repo.clone()),
            Arc::new(repo.clone()),
            Arc::new(repo.clone()),
            config.cache_policy,
        )
        .with_builder(builder.clone())
        .with_history(shelf_http::janitor::History {
            events: Arc::new(repo.clone()),
            package_meta: Arc::new(repo.clone()),
        }),
    );
    let hub = shelf_http::task_hub::TaskHub::new(Arc::new(repo.clone()));
    let cache = web::Data::from(cache);
    let hub_data = web::Data::new(hub.clone());
    let ldap_data = config.ldap.clone().map(|ldap| {
        if ldap.insecure {
            log::warn!(
                "LDAP without TLS (FORGESHELF_LDAP_INSECURE): passwords cross the network in clear"
            );
        }
        log::info!("sign-in against {} ({})", ldap.name, ldap.url);
        if let Some(group) = ldap
            .required_group
            .as_deref()
            .filter(|g| !shelf_http::ldap::is_dn(g))
        {
            log::warn!(
                "FORGESHELF_LDAP_REQUIRED_GROUP={group:?} is a short name: it matches that group \
                 in any branch of the directory; name its full DN"
            );
        }
        web::Data::new(shelf_http::ldap::LdapAuth::new(ldap))
    });
    let github_data = match config.github_login.clone() {
        Some(github) => {
            log::info!("sign-in with GitHub ({})", github.web_url);
            let public_url = config
                .public_url
                .clone()
                .expect("checked with the configuration");
            Some(web::Data::new(
                shelf_http::github_login::GithubLogin::new(github, &public_url).map_err(fatal)?,
            ))
        }
        None => None,
    };
    let oidc_data = config.oidc.clone().map(|oidc| {
        log::info!("sign-in with {} ({})", oidc.name, oidc.issuer);
        web::Data::new(shelf_http::oidc::OidcService::new(
            oidc,
            config
                .public_url
                .clone()
                .expect("checked with the configuration"),
        ))
    });
    let http_metrics = web::Data::new(shelf_http::metrics::HttpMetrics::default());
    let metrics_access = web::Data::new(shelf_http::handlers::metrics::MetricsAccess {
        token: config.metrics_token.as_ref().map(|t| t.0.clone()),
    });
    let policy_data = web::Data::new(config.cache_policy);
    let recipe_access = web::Data::new(shelf_http::handlers::recipes::RecipeAccess {
        maintainers: config.recipes_for_maintainers,
    });
    if config.recipes_for_maintainers {
        log::warn!(
            "FORGESHELF_RECIPES=maintainers: the maintainers of a source write its recipe, so its clients run what they package as root"
        );
    }
    let forge_data: web::Data<dyn shelf_forge::Forge> = web::Data::from(forge.clone());
    let forges_data = web::Data::from(forges.clone());

    let publisher = Arc::new(
        shelf_sync::Publisher::new(Arc::new(repo.clone()), signing.signer.clone())
            .with_public_url(config.public_url.clone())
            .with_jar_signer(signing.jar.clone())
            .with_source_shelves(config.source_shelves)
            .with_passphrase(config.signing_key_passphrase.as_ref().map(|p| p.0.clone()))
            .with_apt_valid_days(config.apt_valid_days),
    );
    let publisher_data = web::Data::from(publisher.clone());

    // Before anything is served: sources from before private sources
    // existed must not keep publishing private repositories.
    match shelf_http::visibility::check_existing_sources_and_publish(&repo, &forges, &publisher)
        .await
    {
        Ok(0) => {}
        Ok(n) => log::warn!("{n} existing source(s) made private, see the warnings above"),
        Err(e) => return Err(fatal(e)),
    }

    // Header indexing and publication run even without polling: they serve
    // what is already stored.
    let index = IndexTrigger::default();
    let index_data = web::Data::new(index.clone());
    let builder_data = web::Data::from(builder.clone());
    worker::spawn_indexer(
        builder,
        Arc::new(shelf_sync::Indexer::new(
            Arc::new(repo.clone()),
            built_forge,
        )),
        publisher.clone(),
        janitor,
        index.clone(),
        hub.clone(),
    );

    // Live events (new releases); later consumed by notifications and SSE.
    let events = shelf_sync::EventBus::default();
    let email: Option<Arc<dyn shelf_http::notify::EmailSender>> = match &config.smtp {
        Some(smtp) => Some(Arc::new(
            shelf_http::notify::SmtpSender::new(&smtp.url.0, &smtp.from).map_err(fatal)?,
        )),
        None => None,
    };
    let notifier = Arc::new(
        shelf_http::notify::Notifier::with_egress(
            Arc::new(repo.clone()),
            email,
            &config.notify_egress,
        )
        .map_err(fatal)?,
    );
    notifier.clone().spawn(&events, hub.clone());
    let notifier = web::Data::from(notifier);
    let trigger = if config.polling {
        let poller = shelf_sync::Poller::with_forges(
            Arc::new(repo.clone()),
            forges.clone(),
            Arc::new(shelf_sync::DbReleaseSink::new(
                Arc::new(repo.clone()),
                Arc::new(repo.clone()),
                Arc::new(repo.clone()),
                events.clone(),
            )),
        );
        let (trigger, requests) = PollTrigger::channel();
        worker::spawn(Arc::new(poller), requests, index, hub.clone());
        log::info!(
            "background polling started (every {}s)",
            worker::TICK.as_secs()
        );
        Some(web::Data::new(trigger))
    } else {
        log::warn!("FORGESHELF_POLLING is off: sources are not polled");
        None
    };
    let signing = web::Data::new(signing);

    let repo = web::Data::new(repo);
    let rbac = web::Data::from(Arc::new(rbac));
    if ldap_data.is_some() {
        let rules = repo.list_group_rules().await.unwrap_or_else(|e| {
            log::error!("reading the group rules to check for short LDAP names failed: {e}");
            Vec::new()
        });
        let short: Vec<String> = rules
            .into_iter()
            .filter(shelf_http::handlers::group_rules::is_deprecated)
            .map(|r| r.group)
            .collect();
        if !short.is_empty() {
            log::warn!(
                "LDAP group rules naming a short name, deprecated (they match that name in any \
                 branch of the directory; replace them with rules on the full DN): {short:?}"
            );
        }
    }
    if let Some(ldap) = &ldap_data {
        shelf_http::handlers::ldap::spawn_daily_check(
            ldap.clone(),
            repo.get_ref().clone(),
            rbac.clone(),
        );
    }
    let auth = web::Data::new(auth);
    let throttle = web::Data::new(shelf_http::throttle::LoginThrottle::default());

    log::info!(
        "Forgeshelf {} listening on {}",
        env!("CARGO_PKG_VERSION"),
        config.bind_addr
    );
    let bind_addr = config.bind_addr.clone();
    let web_dir = config.web_dir.clone();
    HttpServer::new(move || {
        App::new()
            .wrap(Condition::new(
                web_dir.is_some(),
                shelf_http::web_ui::security_headers(config.hsts),
            ))
            .wrap(build_cors(&config))
            .wrap(from_fn(shelf_http::metrics::track))
            .wrap(from_fn(request_id::assign))
            .wrap(Logger::new("%r %s %Dms %{x-request-id}o"))
            .app_data(repo.clone())
            .app_data(rbac.clone())
            .app_data(auth.clone())
            .app_data(signing.clone())
            .app_data(throttle.clone())
            .app_data(cache.clone())
            .app_data(forge_data.clone())
            .app_data(forges_data.clone())
            .app_data(hub_data.clone())
            .app_data(policy_data.clone())
            .app_data(recipe_access.clone())
            .app_data(builder_data.clone())
            .app_data(index_data.clone())
            .app_data(icons.clone())
            .app_data(notifier.clone())
            .app_data(http_metrics.clone())
            .app_data(metrics_access.clone())
            .app_data(publisher_data.clone())
            .configure(|cfg| {
                if let Some(oidc) = &oidc_data {
                    cfg.app_data(oidc.clone());
                }
                if let Some(github) = &github_data {
                    cfg.app_data(github.clone());
                }
                if let Some(ldap) = &ldap_data {
                    cfg.app_data(ldap.clone());
                }
            })
            .configure(|cfg| {
                // Registered only when polling is on: handlers take an
                // `Option<Data<PollTrigger>>`.
                if let Some(trigger) = &trigger {
                    cfg.app_data(trigger.clone());
                }
            })
            .configure(configure)
            // Last: the interface answers every path no route took.
            .configure(|cfg| {
                if let Some(dir) = &web_dir {
                    shelf_http::web_ui::configure(cfg, dir);
                }
            })
    })
    .bind(&bind_addr)?
    .run()
    .await
}
