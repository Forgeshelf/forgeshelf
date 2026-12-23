//! Notifications ignore `HTTP_PROXY`: a proxy resolves destinations out
//! of the guard's reach. Alone in its binary, as it sets the environment.

mod common;

use std::sync::Arc;

use shelf_core::notify::{ChannelInput, NotifyTarget};
use shelf_core::repository::NotificationRepository;
use shelf_http::notify::{Announcement, Egress, Notifier};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

#[actix_web::test]
async fn deliveries_ignore_the_proxy_environment() {
    let proxy = MockServer::start().await;
    let hook = MockServer::start().await;
    for server in [&proxy, &hook] {
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(204))
            .mount(server)
            .await;
    }
    // SAFETY: the only test of this binary; set before any client exists.
    unsafe {
        std::env::set_var("HTTP_PROXY", proxy.uri());
        std::env::set_var("http_proxy", proxy.uri());
        std::env::remove_var("NO_PROXY");
        std::env::remove_var("no_proxy");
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
