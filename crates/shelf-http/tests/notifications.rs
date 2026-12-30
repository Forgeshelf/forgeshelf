//! Release notifications: channels through the API, deliveries.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use actix_web::http::Method;
use actix_web::test;
use chrono::Utc;
use serde_json::{Value, json};
use shelf_core::event::{Event, EventPayload, ReleasePublished};
use shelf_core::model::Role;
use shelf_core::notify::{ChannelInput, NotifyTarget};
use shelf_core::repository::NotificationRepository;
use shelf_http::notify::{Announcement, Egress, EmailError, EmailSender, Notifier, signature};
use shelf_http::task_hub::TaskHub;
use uuid::Uuid;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn req(method: Method, uri: &str, token: &str, body: Option<Value>) -> actix_http::Request {
    let mut r = test::TestRequest::default()
        .method(method)
        .uri(uri)
        .insert_header(("Authorization", format!("Bearer {token}")));
    if let Some(body) = body {
        r = r.set_json(body);
    }
    r.to_request()
}

#[actix_web::test]
async fn channels_are_managed_without_ever_reading_secrets_back() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let viewer = common::token(&common::create_user(&repo, "viewer", Role::User).await);
    let app = common::app(repo.clone()).await;

    assert_eq!(
        test::call_service(
            &app,
            req(Method::GET, "/api/v1/notifications", &viewer, None)
        )
        .await
        .status(),
        403
    );
    let create = json!({"name": "ci", "target": {"kind": "webhook", "url": "https://1.1.1.1/hook", "secret": "whsec_1"}});
    let resp = test::call_service(
        &app,
        req(Method::POST, "/api/v1/notifications", &admin, Some(create)),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let created: Value = test::read_body_json(resp).await;
    assert_eq!(
        created["target"],
        json!({"kind": "webhook", "url": "https://1.1.1.1/…", "hasSecret": true})
    );
    assert!(!created.to_string().contains("whsec_1"));
    let uri = format!("/api/v1/notifications/{}", created["id"].as_str().unwrap());

    // Absent: kept. Empty: removed.
    let keep =
        json!({"name": "ci builds", "target": {"kind": "webhook", "url": "https://1.1.1.1/hook"}});
    let resp = test::call_service(&app, req(Method::PUT, &uri, &admin, Some(keep))).await;
    let kept: Value = test::read_body_json(resp).await;
    assert_eq!(kept["target"]["hasSecret"], true);
    assert_eq!(kept["name"], "ci builds");
    let id: Uuid = created["id"].as_str().unwrap().parse().unwrap();
    match repo.find_channel(id).await.unwrap().unwrap().input.target {
        NotifyTarget::Webhook { secret, .. } => assert_eq!(secret.as_deref(), Some("whsec_1")),
        other => panic!("{other:?}"),
    }
    // Without a URL: the stored one, with its secret.
    let same = json!({"name": "ci", "target": {"kind": "webhook"}});
    let resp = test::call_service(&app, req(Method::PUT, &uri, &admin, Some(same))).await;
    assert_eq!(resp.status(), 200);
    match repo.find_channel(id).await.unwrap().unwrap().input.target {
        NotifyTarget::Webhook { url, secret } => {
            assert_eq!(url, "https://1.1.1.1/hook");
            assert_eq!(secret.as_deref(), Some("whsec_1"));
        }
        other => panic!("{other:?}"),
    }
    let clear = json!({"name": "ci", "target": {"kind": "webhook", "url": "https://1.1.1.1/hook", "secret": ""}});
    let resp = test::call_service(&app, req(Method::PUT, &uri, &admin, Some(clear))).await;
    let cleared: Value = test::read_body_json(resp).await;
    assert_eq!(cleared["target"]["hasSecret"], false);

    for bad in [
        json!({"name": "", "target": {"kind": "email", "to": ["a@example.org"]}}),
        json!({"name": "x", "target": {"kind": "webhook", "url": "ftp://x"}}),
        json!({"name": "x", "target": {"kind": "webhook"}}),
        // 2046 bytes typed, 2066 once percent-encoded.
        json!({"name": "x", "target": {"kind": "webhook", "url": format!("https://1.1.1.1/{}{}", "a".repeat(2020), "\u{e9}".repeat(5))}}),
        json!({"name": "x", "target": {"kind": "ntfy", "server": "https://ntfy.sh", "topic": "a b"}}),
        json!({"name": "x", "target": {"kind": "ntfy", "server": "https://bot:pw@1.0.0.1", "topic": "a"}}),
        json!({"name": "x", "target": {"kind": "ntfy", "server": "https://1.0.0.1/prefix", "topic": "a"}}),
        json!({"name": "x", "target": {"kind": "ntfy", "server": "https://1.0.0.1/?auth=tk", "topic": "a"}}),
        json!({"name": "x", "target": {"kind": "email", "to": ["not an address"]}}),
        json!({"name": "x", "target": {"kind": "email", "to": []}}),
        json!({"name": "x", "target": {"kind": "email", "to": ["a@example.org"]}, "sourceIds": [Uuid::now_v7()]}),
    ] {
        let resp = test::call_service(
            &app,
            req(
                Method::POST,
                "/api/v1/notifications",
                &admin,
                Some(bad.clone()),
            ),
        )
        .await;
        assert_eq!(resp.status(), 400, "{bad}");
    }

    let list: Value = test::read_body_json(
        test::call_service(
            &app,
            req(Method::GET, "/api/v1/notifications", &admin, None),
        )
        .await,
    )
    .await;
    assert_eq!(list["emailConfigured"], false);
    assert_eq!(list["channels"].as_array().unwrap().len(), 1);
    assert_eq!(
        test::call_service(&app, req(Method::DELETE, &uri, &admin, None))
            .await
            .status(),
        204
    );
}

#[actix_web::test]
async fn test_deliveries_reach_webhooks_signed_and_ntfy_with_its_token() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/hook"))
        .and(header("x-forgeshelf-event", "release.published"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/releases"))
        .and(header("authorization", "Bearer tk_1"))
        .and(header("tags", "package"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let app = common::app(repo.clone()).await;
    let create = |body: Value| req(Method::POST, "/api/v1/notifications", &admin, Some(body));
    let hook: Value = test::read_body_json(
        test::call_service(
            &app,
            create(json!({"name": "hook", "target": {"kind": "webhook", "url": format!("{}/hook", server.uri()), "secret": "s3"}})),
        )
        .await,
    )
    .await;
    let ntfy: Value = test::read_body_json(
        test::call_service(
            &app,
            create(json!({"name": "ntfy", "enabled": false, "target": {"kind": "ntfy", "server": server.uri(), "topic": "releases", "token": "tk_1"}})),
        )
        .await,
    )
    .await;

    for channel in [&hook, &ntfy] {
        let uri = format!(
            "/api/v1/notifications/{}/test",
            channel["id"].as_str().unwrap()
        );
        let resp = test::call_service(&app, req(Method::POST, &uri, &admin, None)).await;
        let outcome: Value = test::read_body_json(resp).await;
        assert_eq!(
            outcome,
            json!({"ok": true, "error": null}),
            "{}",
            channel["name"]
        );
    }
    let requests = server.received_requests().await.unwrap();
    let webhook = requests.iter().find(|r| r.url.path() == "/hook").unwrap();
    let body: Value = serde_json::from_slice(&webhook.body).unwrap();
    assert_eq!(body["release"]["tag"], "v1.0.0");
    assert_eq!(
        webhook
            .headers
            .get("x-forgeshelf-signature")
            .unwrap()
            .to_str()
            .unwrap(),
        signature("s3", &webhook.body)
    );
    let push = requests
        .iter()
        .find(|r| r.url.path() == "/releases")
        .unwrap();
    assert!(String::from_utf8_lossy(&push.body).contains("forgeshelf/test"));

    // A failing endpoint: the error is reported and recorded.
    let gone = json!({"name": "gone", "target": {"kind": "webhook", "url": format!("{}/missing", server.uri())}});
    let gone: Value = test::read_body_json(test::call_service(&app, create(gone)).await).await;
    let uri = format!(
        "/api/v1/notifications/{}/test",
        gone["id"].as_str().unwrap()
    );
    let outcome: Value =
        test::read_body_json(test::call_service(&app, req(Method::POST, &uri, &admin, None)).await)
            .await;
    assert_eq!(outcome["ok"], false);
    assert_eq!(outcome["error"], "HTTP 404");
    let id: Uuid = gone["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(
        repo.find_channel(id)
            .await
            .unwrap()
            .unwrap()
            .last_error
            .as_deref(),
        Some("HTTP 404")
    );
}

#[derive(Default)]
struct Outbox(Mutex<Vec<(Vec<String>, String, String)>>);

#[async_trait::async_trait]
impl EmailSender for Outbox {
    async fn send(&self, to: &[String], subject: &str, body: &str) -> Result<(), EmailError> {
        self.0
            .lock()
            .unwrap()
            .push((to.to_vec(), subject.into(), body.into()));
        Ok(())
    }
}

fn input(
    name: &str,
    target: NotifyTarget,
    source_ids: Vec<Uuid>,
    include_prereleases: bool,
) -> ChannelInput {
    ChannelInput {
        name: name.into(),
        target,
        enabled: true,
        include_prereleases,
        source_ids,
    }
}

#[actix_web::test]
async fn new_releases_on_the_bus_reach_the_channels_that_want_them() {
    let repo = common::repo().await;
    let source = Uuid::now_v7();
    let other = Uuid::now_v7();
    let email = |to: &str| NotifyTarget::Email {
        to: vec![to.into()],
    };
    repo.create_channel(input("all", email("all@example.org"), vec![], false))
        .await
        .unwrap();
    repo.create_channel(input("pre", email("pre@example.org"), vec![], true))
        .await
        .unwrap();
    repo.create_channel(input(
        "other",
        email("other@example.org"),
        vec![other],
        true,
    ))
    .await
    .unwrap();

    let outbox = Arc::new(Outbox::default());
    let notifier = Arc::new(Notifier::new(Arc::new(repo.clone()), Some(outbox.clone())));
    let bus = shelf_sync::EventBus::default();
    let hub = TaskHub::new(Arc::new(repo.clone()));
    notifier.spawn(&bus, hub);

    let release = |tag: &str, prerelease: bool| Event {
        id: Uuid::now_v7(),
        source_id: Some(source),
        payload: EventPayload::ReleasePublished(ReleasePublished {
            owner: "cli".into(),
            repo: "cli".into(),
            tag: tag.into(),
            name: None,
            prerelease,
            published_at: Utc::now(),
            packages: 3,
            url: None,
        }),
        created_at: Utc::now(),
    };
    bus.publish(release("v2.0.0", false));
    bus.publish(release("v2.1.0-rc1", true));
    let mut sent = Vec::new();
    for _ in 0..100 {
        sent = outbox.0.lock().unwrap().clone();
        if sent.len() >= 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut summary: Vec<(String, String)> = sent
        .iter()
        .map(|(to, subject, _)| (to[0].clone(), subject.clone()))
        .collect();
    summary.sort();
    assert_eq!(
        summary,
        [
            (
                "all@example.org".to_owned(),
                "cli/cli v2.0.0 (release)".to_owned()
            ),
            (
                "pre@example.org".to_owned(),
                "cli/cli v2.0.0 (release)".to_owned()
            ),
            (
                "pre@example.org".to_owned(),
                "cli/cli v2.1.0-rc1 (prerelease)".to_owned()
            ),
        ]
    );
    assert!(
        sent.iter()
            .find(|(_, subject, _)| subject.contains("v2.0.0"))
            .unwrap()
            .2
            .contains("https://github.com/cli/cli/releases/tag/v2.0.0")
    );
    let _ = Announcement::sample();
}

#[actix_web::test]
async fn failures_that_may_pass_are_retried_and_the_others_are_not() {
    let server = MockServer::start().await;
    Mock::given(path("/busy"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(2)
        .mount(&server)
        .await;
    Mock::given(path("/busy"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    Mock::given(path("/gone"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(path("/down"))
        .respond_with(ResponseTemplate::new(502))
        .mount(&server)
        .await;
    let repo = common::repo().await;
    let notifier = Notifier::with_egress(
        Arc::new(repo.clone()),
        None,
        &Egress {
            allowed_hosts: vec!["127.0.0.1".into()],
            proxy: None,
        },
    )
    .unwrap()
    .with_retry_delays(vec![Duration::from_millis(10); 2]);
    let a = Announcement::sample();
    let hits = |p: &'static str| {
        let server = &server;
        async move {
            server
                .received_requests()
                .await
                .unwrap()
                .iter()
                .filter(|r| r.url.path() == p)
                .count()
        }
    };

    let busy = repo
        .create_channel(input(
            "busy",
            webhook(format!("{}/busy", server.uri())),
            vec![],
            false,
        ))
        .await
        .unwrap();
    assert_eq!(notifier.deliver_with_retries(&busy, &a).await, Ok(()));
    assert_eq!(hits("/busy").await, 3);

    let gone = repo
        .create_channel(input(
            "gone",
            webhook(format!("{}/gone", server.uri())),
            vec![],
            false,
        ))
        .await
        .unwrap();
    assert_eq!(
        notifier.deliver_with_retries(&gone, &a).await,
        Err("HTTP 404".into())
    );
    assert_eq!(hits("/gone").await, 1);

    let down = repo
        .create_channel(input(
            "down",
            webhook(format!("{}/down", server.uri())),
            vec![],
            false,
        ))
        .await
        .unwrap();
    assert_eq!(
        notifier.deliver_with_retries(&down, &a).await,
        Err("HTTP 502".into())
    );
    assert_eq!(hits("/down").await, 3, "one attempt, then one per delay");
}

#[actix_web::test]
async fn a_slow_channel_holds_up_neither_the_others_nor_the_bus() {
    let server = MockServer::start().await;
    Mock::given(path("/slow"))
        .respond_with(ResponseTemplate::new(204).set_delay(Duration::from_secs(5)))
        .mount(&server)
        .await;
    Mock::given(path("/fast"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    let repo = common::repo().await;
    for (name, p) in [("slow", "/slow"), ("fast", "/fast")] {
        repo.create_channel(input(
            name,
            webhook(format!("{}{p}", server.uri())),
            vec![],
            false,
        ))
        .await
        .unwrap();
    }
    let notifier = Arc::new(
        Notifier::with_egress(
            Arc::new(repo.clone()),
            None,
            &Egress {
                allowed_hosts: vec!["127.0.0.1".into()],
                proxy: None,
            },
        )
        .unwrap(),
    );
    let bus = shelf_sync::EventBus::new(2);
    notifier.spawn(&bus, TaskHub::new(Arc::new(repo.clone())));
    let event = |tag: String| Event {
        id: Uuid::now_v7(),
        source_id: None,
        payload: EventPayload::ReleasePublished(ReleasePublished {
            owner: "cli".into(),
            repo: "cli".into(),
            tag,
            name: None,
            prerelease: false,
            published_at: Utc::now(),
            packages: 1,
            url: None,
        }),
        created_at: Utc::now(),
    };
    for i in 0..4 {
        bus.publish(event(format!("v{i}")));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let mut fast = 0;
    for _ in 0..100 {
        fast = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path() == "/fast")
            .count();
        if fast == 4 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        fast, 4,
        "every event reached the fast channel, none was dropped"
    );
}

/// Fails every email the same way, counting the attempts.
struct Refusing(EmailError, std::sync::atomic::AtomicUsize);

#[async_trait::async_trait]
impl EmailSender for Refusing {
    async fn send(&self, _: &[String], _: &str, _: &str) -> Result<(), EmailError> {
        self.1.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Err(self.0.clone())
    }
}

#[actix_web::test]
async fn only_emails_refused_for_now_are_retried() {
    let repo = common::repo().await;
    let c = repo
        .create_channel(input(
            "mail",
            NotifyTarget::Email {
                to: vec!["ops@example.org".into()],
            },
            vec![],
            false,
        ))
        .await
        .unwrap();
    for (error, attempts) in [
        (EmailError::Permanent("SMTP: 550 no such user".into()), 1),
        (EmailError::Transient("SMTP: 451 try later".into()), 3),
    ] {
        let sender = Arc::new(Refusing(error, Default::default()));
        let notifier = Notifier::new(Arc::new(repo.clone()), Some(sender.clone()))
            .with_retry_delays(vec![Duration::from_millis(10); 2]);
        assert!(
            notifier
                .deliver_with_retries(&c, &Announcement::sample())
                .await
                .is_err()
        );
        assert_eq!(
            sender.1.load(std::sync::atomic::Ordering::Relaxed),
            attempts
        );
    }
}

#[actix_web::test]
async fn a_dead_channel_retrying_holds_up_no_other_delivery() {
    let server = MockServer::start().await;
    Mock::given(path("/dead"))
        .respond_with(ResponseTemplate::new(503).set_delay(Duration::from_secs(1)))
        .mount(&server)
        .await;
    Mock::given(path("/fast"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    let repo = common::repo().await;
    for (name, p) in [("dead", "/dead"), ("fast", "/fast")] {
        repo.create_channel(input(
            name,
            webhook(format!("{}{p}", server.uri())),
            vec![],
            false,
        ))
        .await
        .unwrap();
    }
    let notifier = Arc::new(
        Notifier::with_egress(
            Arc::new(repo.clone()),
            None,
            &Egress {
                allowed_hosts: vec!["127.0.0.1".into()],
                proxy: None,
            },
        )
        .unwrap()
        .with_retry_delays(vec![Duration::from_secs(2); 2]),
    );
    let bus = shelf_sync::EventBus::default();
    notifier.spawn(&bus, TaskHub::new(Arc::new(repo.clone())));
    for i in 0..8 {
        bus.publish(Event {
            id: Uuid::now_v7(),
            source_id: None,
            payload: EventPayload::ReleasePublished(ReleasePublished {
                owner: "cli".into(),
                repo: "cli".into(),
                tag: format!("v{i}"),
                name: None,
                prerelease: false,
                published_at: Utc::now(),
                packages: 1,
                url: None,
            }),
            created_at: Utc::now(),
        });
    }
    let started = std::time::Instant::now();
    let mut fast = 0;
    while started.elapsed() < Duration::from_secs(3) {
        fast = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path() == "/fast")
            .count();
        if fast == 8 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(fast, 8, "every release reached the fast channel promptly");
}

/// Against a real SMTP server: `FORGESHELF_TEST_SMTP=smtp://127.0.0.1:1025`
/// (e.g. Mailpit) and its API at `FORGESHELF_TEST_SMTP_API`.
#[actix_web::test]
#[ignore = "needs an SMTP server"]
async fn emails_go_through_a_real_smtp_server() {
    let url = std::env::var("FORGESHELF_TEST_SMTP").unwrap();
    let api = std::env::var("FORGESHELF_TEST_SMTP_API").unwrap();
    let sender = shelf_http::notify::SmtpSender::new(&url, "Forgeshelf <bot@example.org>").unwrap();
    sender
        .send(
            &["ops@example.org".into()],
            "cli/cli v2.0.0 (release)",
            "Body",
        )
        .await
        .unwrap();
    let messages: Value = reqwest::get(format!("{api}/api/v1/messages"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let first = &messages["messages"][0];
    assert_eq!(first["Subject"], "cli/cli v2.0.0 (release)");
    assert_eq!(first["To"][0]["Address"], "ops@example.org");
    assert_eq!(first["From"]["Address"], "bot@example.org");
}

#[actix_web::test]
async fn announcements_link_to_the_forge_release_page() {
    use shelf_http::notify::Announcement;
    let mut a = Announcement::sample();
    assert!(
        a.url().starts_with("https://github.com/"),
        "GitHub address by default"
    );
    a.page = Some("https://codeberg.org/acme/tool/releases/tag/v1.0.0".into());
    assert_eq!(
        a.url(),
        "https://codeberg.org/acme/tool/releases/tag/v1.0.0"
    );
}

#[actix_web::test]
async fn a_new_destination_does_not_inherit_the_stored_secret() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let app = common::app(repo.clone()).await;
    let put = |uri: &str, target: Value| {
        req(
            Method::PUT,
            uri,
            &admin,
            Some(json!({"name": "c", "target": target})),
        )
    };
    let stored = |id: Uuid| {
        let repo = repo.clone();
        async move {
            match repo.find_channel(id).await.unwrap().unwrap().input.target {
                NotifyTarget::Webhook { secret, .. } => secret,
                NotifyTarget::Ntfy { token, .. } => token,
                other => panic!("{other:?}"),
            }
        }
    };

    let hook: Value = test::read_body_json(
        test::call_service(
            &app,
            req(
                Method::POST,
                "/api/v1/notifications",
                &admin,
                Some(json!({"name": "c", "target": {"kind": "webhook", "url": "https://1.1.1.1/hook", "secret": "whsec_1"}})),
            ),
        )
        .await,
    )
    .await;
    let id: Uuid = hook["id"].as_str().unwrap().parse().unwrap();
    let uri = format!("/api/v1/notifications/{id}");
    let resp = test::call_service(
        &app,
        put(
            &uri,
            json!({"kind": "webhook", "url": "https://9.9.9.9/hook"}),
        ),
    )
    .await;
    let moved: Value = test::read_body_json(resp).await;
    assert_eq!(moved["target"]["hasSecret"], false);
    assert_eq!(stored(id).await, None);
    test::call_service(
        &app,
        put(
            &uri,
            json!({"kind": "webhook", "url": "https://1.1.1.1/other", "secret": "whsec_2"}),
        ),
    )
    .await;
    assert_eq!(stored(id).await.as_deref(), Some("whsec_2"));

    let ntfy: Value = test::read_body_json(
        test::call_service(
            &app,
            req(
                Method::POST,
                "/api/v1/notifications",
                &admin,
                Some(json!({"name": "n", "target": {"kind": "ntfy", "server": "https://1.0.0.1", "topic": "a", "token": "tk_1"}})),
            ),
        )
        .await,
    )
    .await;
    let id: Uuid = ntfy["id"].as_str().unwrap().parse().unwrap();
    let uri = format!("/api/v1/notifications/{id}");
    test::call_service(
        &app,
        put(
            &uri,
            json!({"kind": "ntfy", "server": "https://1.0.0.1/", "topic": "a"}),
        ),
    )
    .await;
    assert_eq!(
        stored(id).await.as_deref(),
        Some("tk_1"),
        "same destination"
    );
    test::call_service(
        &app,
        put(
            &uri,
            json!({"kind": "ntfy", "server": "https://1.0.0.1", "topic": "b"}),
        ),
    )
    .await;
    assert_eq!(stored(id).await, None, "new topic");
    test::call_service(
        &app,
        put(
            &uri,
            json!({"kind": "ntfy", "server": "https://1.0.0.1", "topic": "b", "token": "tk_2"}),
        ),
    )
    .await;
    test::call_service(
        &app,
        put(
            &uri,
            json!({"kind": "ntfy", "server": "https://9.9.9.9", "topic": "b"}),
        ),
    )
    .await;
    assert_eq!(stored(id).await, None, "new server");
}

#[actix_web::test]
async fn internal_destinations_are_refused_unless_allowed() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let app = common::app(repo.clone()).await;
    for target in [
        json!({"kind": "webhook", "url": "http://10.0.0.5:6379/"}),
        json!({"kind": "webhook", "url": "http://169.254.169.254/latest/meta-data"}),
        json!({"kind": "webhook", "url": "http://[::ffff:192.168.1.1]/"}),
        json!({"kind": "webhook", "url": "http://localhost:5432/"}),
        json!({"kind": "webhook", "url": "http://"}),
        json!({"kind": "ntfy", "server": "http://172.17.0.1", "topic": "t"}),
    ] {
        let resp = test::call_service(
            &app,
            req(
                Method::POST,
                "/api/v1/notifications",
                &admin,
                Some(json!({"name": "x", "target": target.clone()})),
            ),
        )
        .await;
        assert_eq!(resp.status(), 400, "{target}");
    }
}

fn webhook(url: String) -> NotifyTarget {
    NotifyTarget::Webhook { url, secret: None }
}

#[actix_web::test]
async fn deliveries_stay_off_internal_addresses_and_report_no_details() {
    let server = MockServer::start().await;
    Mock::given(path("/moved"))
        .respond_with(
            ResponseTemplate::new(307).insert_header("Location", format!("{}/hook", server.uri())),
        )
        .mount(&server)
        .await;
    Mock::given(path("/hook"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    let port = server.address().port();
    let repo = common::repo().await;
    let strict = Notifier::new(Arc::new(repo.clone()), None);
    let allowed = Notifier::with_egress(
        Arc::new(repo.clone()),
        None,
        &Egress {
            allowed_hosts: vec!["127.0.0.1".into()],
            proxy: None,
        },
    )
    .unwrap();
    let channel = |target| async {
        repo.create_channel(input("c", target, vec![], false))
            .await
            .unwrap()
    };
    let a = Announcement::sample();
    let unreachable = "the destination could not be reached (details in the server logs)";

    // Stored before the check, or resolving elsewhere since: refused at
    // send time.
    for url in [
        format!("http://127.0.0.1:{port}/hook"),
        format!("http://localhost:{port}/hook"),
    ] {
        let c = channel(webhook(url.clone())).await;
        assert_eq!(
            strict.deliver(&c, &a).await,
            Err(unreachable.into()),
            "{url}"
        );
    }
    assert!(server.received_requests().await.unwrap().is_empty());

    // Redirects are not followed.
    let c = channel(webhook(format!("{}/moved", server.uri()))).await;
    assert_eq!(allowed.deliver(&c, &a).await, Err("HTTP 307".into()));
    let paths: Vec<String> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| r.url.path().to_owned())
        .collect();
    assert_eq!(paths, ["/moved"]);

    // Connection errors are not told apart.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let closed_port = closed.local_addr().unwrap().port();
    drop(closed);
    let c = channel(webhook(format!("http://127.0.0.1:{closed_port}/"))).await;
    assert_eq!(allowed.deliver(&c, &a).await, Err(unreachable.into()));
}

/// Lookups through the proxy take turns, 2 at a time, and a lookup that
/// hangs past the check's 5 s keeps its turn until it ends: a delivery
/// waits for a turn instead of finding no slot free.
#[actix_web::test]
async fn proxied_lookups_take_turns_and_hold_them_until_they_end() {
    const LOOKUP: Duration = Duration::from_millis(200);
    const SEND: Duration = Duration::from_millis(1500);
    use shelf_forge::test_hooks::{FakeLookup, fake_lookup};
    let public: std::net::IpAddr = "8.8.8.8".parse().unwrap();
    let proxy = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(204).set_delay(SEND))
        .mount(&proxy)
        .await;
    let repo = common::repo().await;
    let notifier = Arc::new(
        Notifier::with_egress(
            Arc::new(repo.clone()),
            None,
            &Egress {
                allowed_hosts: vec![],
                proxy: Some(proxy.uri()),
            },
        )
        .unwrap(),
    );
    let channel = |name: String, host: String| {
        let repo = repo.clone();
        async move {
            repo.create_channel(input(
                &name,
                webhook(format!("http://{host}/hook")),
                vec![],
                false,
            ))
            .await
            .unwrap()
        }
    };
    let a = Announcement::sample();

    // Six lookups, 2 at a time; the slow sends overlap.
    let quick = FakeLookup::new(LOOKUP, vec![public]);
    let mut channels = Vec::new();
    for i in 0..6 {
        let host = format!("c{i}.turns.test");
        fake_lookup(&host, quick.clone());
        channels.push(channel(format!("c{i}"), host).await);
    }
    let started = std::time::Instant::now();
    let mut deliveries = Vec::new();
    for c in &channels {
        deliveries.push(notifier.deliver(c, &a));
    }
    let outcomes = futures_util::future::join_all(deliveries).await;
    assert!(outcomes.iter().all(Result::is_ok), "{outcomes:?}");
    assert_eq!(quick.most_at_once(), 2, "lookups two at a time");
    // Sends taking the lookup turns would need 3 rounds of lookup and
    // send (5.1 s); overlapping, the last send ends after 3 lookups and
    // one send (2.1 s). Halfway leaves room for a loaded machine.
    let serialized = (LOOKUP + SEND) * 3;
    let overlapping = LOOKUP * 3 + SEND;
    assert!(
        started.elapsed() < (serialized + overlapping) / 2,
        "sends took turns too: {:?}",
        started.elapsed()
    );

    // Two lookups hanging 12 s hold both slots well past the check's 5 s.
    fake_lookup(
        "hung.turns.test",
        FakeLookup::new(Duration::from_secs(12), vec![public]),
    );
    fake_lookup(
        "ok.turns.test",
        FakeLookup::new(Duration::ZERO, vec![public]),
    );
    let hung = channel("hung".into(), "hung.turns.test".into()).await;
    let ok = channel("ok".into(), "ok.turns.test".into()).await;
    let mut hanging = Vec::new();
    for _ in 0..2 {
        let (notifier, hung, a) = (notifier.clone(), hung.clone(), a.clone());
        hanging.push(tokio::spawn(
            async move { notifier.deliver(&hung, &a).await },
        ));
    }
    tokio::time::sleep(Duration::from_millis(5500)).await;
    assert_eq!(
        notifier.deliver(&ok, &a).await,
        Ok(()),
        "waited for a turn, not refused for want of a slot"
    );
    for h in hanging {
        assert_eq!(h.await.unwrap(), Ok(()));
    }
}

#[actix_web::test]
async fn deliveries_go_through_the_configured_proxy() {
    let proxy = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&proxy)
        .await;
    let repo = common::repo().await;
    let notifier = Notifier::with_egress(
        Arc::new(repo.clone()),
        None,
        &Egress {
            allowed_hosts: vec![],
            proxy: Some(proxy.uri()),
        },
    )
    .unwrap();
    let c = repo
        .create_channel(input(
            "c",
            webhook("http://8.8.4.4/hook".into()),
            vec![],
            false,
        ))
        .await
        .unwrap();
    assert_eq!(notifier.deliver(&c, &Announcement::sample()).await, Ok(()));
    let received = proxy.received_requests().await.unwrap();
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].url.host_str(), Some("8.8.4.4"));

    // The proxy's host is reached as the proxy, never as a destination.
    let port = proxy.address().port();
    for url in [
        format!("http://127.0.0.1:{port}/hook"),
        "http://127.0.0.1:6379/".to_owned(),
    ] {
        assert!(notifier.check_destination(&url).await.is_err(), "{url}");
    }
}

#[actix_web::test]
async fn a_proxy_named_on_the_internal_network_is_reached_but_not_allowed() {
    let proxy = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&proxy)
        .await;
    let port = proxy.address().port();
    let repo = common::repo().await;
    let notifier = Notifier::with_egress(
        Arc::new(repo.clone()),
        None,
        &Egress {
            allowed_hosts: vec![],
            proxy: Some(format!("http://localhost:{port}")),
        },
    )
    .unwrap();
    assert!(
        notifier
            .check_destination(&format!("http://localhost:{port}/"))
            .await
            .is_err()
    );
    let c = repo
        .create_channel(input(
            "c",
            webhook("http://8.8.4.4/hook".into()),
            vec![],
            false,
        ))
        .await
        .unwrap();
    assert_eq!(notifier.deliver(&c, &Announcement::sample()).await, Ok(()));
    assert_eq!(proxy.received_requests().await.unwrap().len(), 1);
}

#[actix_web::test]
async fn webhook_urls_are_listed_without_their_path() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let app = common::app(repo.clone()).await;
    for (url, shown) in [
        (
            "https://8.8.8.8/services/T000/B000/XXXXXXXX",
            "https://8.8.8.8/…",
        ),
        (
            "https://1.1.1.1:8443/?token=s3cr3t",
            "https://1.1.1.1:8443/…",
        ),
        ("https://bot:pa55w0rd@1.1.1.1/", "https://1.1.1.1/"),
    ] {
        let resp = test::call_service(
            &app,
            req(
                Method::POST,
                "/api/v1/notifications",
                &admin,
                Some(json!({"name": "x", "target": {"kind": "webhook", "url": url}})),
            ),
        )
        .await;
        assert_eq!(resp.status(), 201, "{url}");
        let created: Value = test::read_body_json(resp).await;
        assert_eq!(created["target"]["url"], shown, "{url}");
    }
    let list: Value = test::read_body_json(
        test::call_service(
            &app,
            req(Method::GET, "/api/v1/notifications", &admin, None),
        )
        .await,
    )
    .await;
    let listed = list.to_string();
    for secret in ["XXXXXXXX", "s3cr3t", "pa55w0rd"] {
        assert!(!listed.contains(secret), "{secret}");
    }
}

#[actix_web::test]
async fn ntfy_topics_are_never_listed_and_kept_when_left_out() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let app = common::app(repo.clone()).await;
    let resp = test::call_service(
        &app,
        req(
            Method::POST,
            "/api/v1/notifications",
            &admin,
            Some(json!({"name": "n", "target": {"kind": "ntfy", "server": "https://1.0.0.1", "topic": "s3cr3t-topic", "token": "tk_1"}})),
        ),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let created: Value = test::read_body_json(resp).await;
    assert_eq!(
        created["target"],
        json!({"kind": "ntfy", "server": "https://1.0.0.1", "hasToken": true, "serverNeedsTopic": false})
    );
    let id: Uuid = created["id"].as_str().unwrap().parse().unwrap();
    let uri = format!("/api/v1/notifications/{id}");
    let resp = test::call_service(
        &app,
        req(
            Method::PUT,
            &uri,
            &admin,
            Some(json!({"name": "n", "target": {"kind": "ntfy", "server": "https://1.0.0.1"}})),
        ),
    )
    .await;
    assert_eq!(resp.status(), 200);
    match repo.find_channel(id).await.unwrap().unwrap().input.target {
        NotifyTarget::Ntfy { topic, token, .. } => {
            assert_eq!(topic, "s3cr3t-topic");
            assert_eq!(token.as_deref(), Some("tk_1"));
        }
        other => panic!("{other:?}"),
    }
    let list = test::call_service(
        &app,
        req(Method::GET, "/api/v1/notifications", &admin, None),
    )
    .await;
    let list: Value = test::read_body_json(list).await;
    assert!(!list.to_string().contains("s3cr3t-topic"));
    // The kept topic never leaves for another server.
    let resp = test::call_service(
        &app,
        req(
            Method::PUT,
            &uri,
            &admin,
            Some(json!({"name": "n", "target": {"kind": "ntfy", "server": "https://9.9.9.9"}})),
        ),
    )
    .await;
    assert_eq!(resp.status(), 400);
    match repo.find_channel(id).await.unwrap().unwrap().input.target {
        NotifyTarget::Ntfy { server, .. } => assert_eq!(server, "https://1.0.0.1"),
        other => panic!("{other:?}"),
    }
    let resp = test::call_service(
        &app,
        req(
            Method::POST,
            "/api/v1/notifications",
            &admin,
            Some(json!({"name": "n", "target": {"kind": "ntfy", "server": "https://1.0.0.1"}})),
        ),
    )
    .await;
    assert_eq!(resp.status(), 400);
}

#[actix_web::test]
async fn ntfy_servers_stored_with_credentials_are_listed_without_them() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let app = common::app(repo.clone()).await;
    let legacy = repo
        .create_channel(input(
            "legacy",
            NotifyTarget::Ntfy {
                server: "https://alice:pa55@1.0.0.1".into(),
                topic: "s3cr3t-topic".into(),
                token: Some("tk_1".into()),
            },
            vec![],
            false,
        ))
        .await
        .unwrap();
    let list: Value = test::read_body_json(
        test::call_service(
            &app,
            req(Method::GET, "/api/v1/notifications", &admin, None),
        )
        .await,
    )
    .await;
    assert_eq!(
        list["channels"][0]["target"],
        json!({"kind": "ntfy", "server": "https://1.0.0.1", "hasToken": true, "serverNeedsTopic": true})
    );
    assert!(!list.to_string().contains("pa55"));

    // Saving it back as listed is a server change: topic and token again.
    let uri = format!("/api/v1/notifications/{}", legacy.id);
    let same = json!({"name": "legacy", "target": {"kind": "ntfy", "server": "https://1.0.0.1"}});
    let resp = test::call_service(&app, req(Method::PUT, &uri, &admin, Some(same))).await;
    assert_eq!(resp.status(), 400);
    let again = json!({"name": "legacy", "target": {"kind": "ntfy", "server": "https://1.0.0.1", "topic": "s3cr3t-topic"}});
    let resp = test::call_service(&app, req(Method::PUT, &uri, &admin, Some(again))).await;
    assert_eq!(resp.status(), 200);
    match repo
        .find_channel(legacy.id)
        .await
        .unwrap()
        .unwrap()
        .input
        .target
    {
        NotifyTarget::Ntfy { server, token, .. } => {
            assert_eq!(server, "https://1.0.0.1");
            assert_eq!(token, None);
        }
        other => panic!("{other:?}"),
    }
}

#[actix_web::test]
async fn urls_are_stored_as_parsed() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let app = common::app(repo.clone()).await;
    let resp = test::call_service(
        &app,
        req(
            Method::POST,
            "/api/v1/notifications",
            &admin,
            Some(json!({"name": "x", "target": {"kind": "webhook", "url": "https://1.1.1.1\\hook\\s3cr3t"}})),
        ),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let created: Value = test::read_body_json(resp).await;
    assert_eq!(created["target"]["url"], "https://1.1.1.1/…");
    let id: Uuid = created["id"].as_str().unwrap().parse().unwrap();
    match repo.find_channel(id).await.unwrap().unwrap().input.target {
        NotifyTarget::Webhook { url, .. } => assert_eq!(url, "https://1.1.1.1/hook/s3cr3t"),
        other => panic!("{other:?}"),
    }
}

#[actix_web::test]
async fn through_a_proxy_internal_names_are_refused_before_sending() {
    let proxy = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&proxy)
        .await;
    let repo = common::repo().await;
    let notifier = Notifier::with_egress(
        Arc::new(repo.clone()),
        None,
        &Egress {
            allowed_hosts: vec![],
            proxy: Some(proxy.uri()),
        },
    )
    .unwrap();
    let c = repo
        .create_channel(input(
            "c",
            webhook("http://localhost:9/hook".into()),
            vec![],
            false,
        ))
        .await
        .unwrap();
    assert_eq!(
        notifier.deliver(&c, &Announcement::sample()).await,
        Err("the destination could not be reached (details in the server logs)".into())
    );
    assert!(proxy.received_requests().await.unwrap().is_empty());
}

#[actix_web::test]
async fn ntfy_servers_lose_their_trailing_slashes() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let app = common::app(repo.clone()).await;
    let resp = test::call_service(
        &app,
        req(
            Method::POST,
            "/api/v1/notifications",
            &admin,
            Some(json!({"name": "n", "target": {"kind": "ntfy", "server": "https://1.0.0.1//", "topic": "t"}})),
        ),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let created: Value = test::read_body_json(resp).await;
    assert_eq!(created["target"]["server"], "https://1.0.0.1");
}

#[actix_web::test]
async fn ntfy_servers_written_another_way_keep_their_topic() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let app = common::app(repo.clone()).await;
    let legacy = repo
        .create_channel(input(
            "legacy",
            NotifyTarget::Ntfy {
                server: "HTTPS://1.0.0.1:443".into(),
                topic: "t".into(),
                token: Some("tk_1".into()),
            },
            vec![],
            false,
        ))
        .await
        .unwrap();
    let list: Value = test::read_body_json(
        test::call_service(
            &app,
            req(Method::GET, "/api/v1/notifications", &admin, None),
        )
        .await,
    )
    .await;
    assert_eq!(list["channels"][0]["target"]["serverNeedsTopic"], false);
    let uri = format!("/api/v1/notifications/{}", legacy.id);
    let same = json!({"name": "legacy", "target": {"kind": "ntfy", "server": "https://1.0.0.1"}});
    let resp = test::call_service(&app, req(Method::PUT, &uri, &admin, Some(same))).await;
    assert_eq!(resp.status(), 200);
    match repo
        .find_channel(legacy.id)
        .await
        .unwrap()
        .unwrap()
        .input
        .target
    {
        NotifyTarget::Ntfy { topic, token, .. } => {
            assert_eq!(topic, "t");
            assert_eq!(token.as_deref(), Some("tk_1"));
        }
        other => panic!("{other:?}"),
    }
}

#[actix_web::test]
async fn channels_that_do_not_decrypt_say_so_and_take_new_settings() {
    use shelf_persistence::secrets::Keyring;
    const LOST: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
    const KEY: &str = "Hx4dHBsaGRgXFhUUExIREA8ODQwLCgkIBwYFBAMCAQA=";
    let plain = common::repo().await;
    let lost = plain.clone().with_keyring(Keyring::new(LOST, &[]).unwrap());
    let channel = lost
        .create_channel(ChannelInput {
            name: "ci".into(),
            target: NotifyTarget::Webhook {
                url: "https://1.1.1.1/hook".into(),
                secret: Some("whsec_1".into()),
            },
            enabled: true,
            include_prereleases: false,
            source_ids: vec![],
        })
        .await
        .unwrap();
    let repo = plain.with_keyring(Keyring::new(KEY, &[]).unwrap());
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let app = common::app(repo.clone()).await;

    let list: Value = test::read_body_json(
        test::call_service(
            &app,
            req(Method::GET, "/api/v1/notifications", &admin, None),
        )
        .await,
    )
    .await;
    let listed = &list["channels"][0];
    assert_eq!(
        listed["target"],
        json!({"kind": "webhook", "url": "…", "hasSecret": false})
    );
    let reason = listed["unreadable"].as_str().unwrap();
    assert!(reason.contains("not configured"), "{reason}");
    assert!(reason.contains("FORGESHELF_SECRETS_OLD_KEYS"), "{reason}");

    let uri = format!("/api/v1/notifications/{}", channel.id);
    let sent: Value = test::read_body_json(
        test::call_service(
            &app,
            req(Method::POST, &format!("{uri}/test"), &admin, None),
        )
        .await,
    )
    .await;
    assert_eq!(sent["ok"], false);
    assert!(sent["error"].as_str().unwrap().contains("do not decrypt"));

    let keep = json!({"name": "ci", "target": {"kind": "webhook"}});
    let resp = test::call_service(&app, req(Method::PUT, &uri, &admin, Some(keep))).await;
    assert_eq!(resp.status(), 400);
    let again = json!({"name": "ci", "target": {"kind": "webhook", "url": "https://1.1.1.1/hook"}});
    let resp = test::call_service(&app, req(Method::PUT, &uri, &admin, Some(again))).await;
    assert_eq!(resp.status(), 200);
    let saved: Value = test::read_body_json(resp).await;
    assert_eq!(saved["unreadable"], Value::Null);
    assert_eq!(
        saved["target"]["hasSecret"], false,
        "the lost secret is gone"
    );
}
