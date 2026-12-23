//! Notifications ignore `HTTP_PROXY`: a proxy resolves destinations out
//! of the guard's reach. Alone in its binary, as it sets the environment.

mod common;

use std::sync::Arc;

use shelf_core::notify::{ChannelInput, NotifyTarget};
use shelf_core::repository::NotificationRepository;
use shelf_http::notify::{Announcement, Egress, Notifier};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

#[test]
fn deliveries_ignore_the_proxy_environment() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy_uri = format!("http://{}", listener.local_addr().unwrap());
    // SAFETY: the only test of this binary, and no runtime runs yet: no
    // other thread reads the environment.
    unsafe {
        std::env::set_var("HTTP_PROXY", &proxy_uri);
        std::env::set_var("http_proxy", &proxy_uri);
        std::env::remove_var("NO_PROXY");
        std::env::remove_var("no_proxy");
    }
    actix_web::rt::System::new().block_on(check(listener));
}

async fn check(listener: std::net::TcpListener) {
    let proxy = MockServer::builder().listener(listener).start().await;
    let hook = MockServer::start().await;
    for server in [&proxy, &hook] {
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(204))
            .mount(server)
            .await;
    }
    let url = format!("{}/hook", hook.uri());

    reqwest::Client::new().post(&url).send().await.unwrap();
    assert_eq!(
        proxy.received_requests().await.unwrap().len(),
        1,
        "a default client goes through HTTP_PROXY"
    );

    let repo = common::repo().await;
    let notifier = Notifier::with_egress(
        Arc::new(repo.clone()),
        None,
        &Egress {
            allowed_hosts: vec!["127.0.0.1".into()],
            proxy: None,
        },
    )
    .unwrap();
    let channel = repo
        .create_channel(ChannelInput {
            name: "c".into(),
            target: NotifyTarget::Webhook { url, secret: None },
            enabled: true,
            include_prereleases: false,
            source_ids: vec![],
        })
        .await
        .unwrap();
    assert_eq!(
        notifier.deliver(&channel, &Announcement::sample()).await,
        Ok(())
    );
    assert_eq!(proxy.received_requests().await.unwrap().len(), 1);
    assert_eq!(hook.received_requests().await.unwrap().len(), 1);
}
