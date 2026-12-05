#![allow(dead_code)]

use std::sync::Arc;

use actix_web::dev::{Service, ServiceResponse};
use actix_web::{App, test, web};
use shelf_core::model::Role;
use shelf_core::repository::UserRepository;
use shelf_core::user::{NewUser, User};
use shelf_http::auth::{AuthSettings, hash_password};
use shelf_http::rbac::Rbac;
use shelf_http::signing::InstanceKey;
use shelf_http::worker::PollTrigger;
use shelf_persistence::{SeaOrmRepository, connect, run_migrations};

pub const JWT_SECRET: &str = "0123456789abcdef0123456789abcdef";
pub const PASSWORD: &str = "correct horse battery staple";

pub async fn repo() -> SeaOrmRepository {
    let conn = connect("sqlite::memory:").await.unwrap();
    run_migrations(&conn).await.unwrap();
    SeaOrmRepository::new(conn)
}

pub async fn create_user(repo: &SeaOrmRepository, username: &str, role: Role) -> User {
    repo.create_user(NewUser {
        username: username.into(),
        display_name: username.into(),
        password_hash: hash_password(PASSWORD).unwrap(),
        role,
    })
    .await
    .unwrap()
}

/// The full application over `repo`, as `main` wires it, without the
/// polling worker.
pub async fn app(
    repo: SeaOrmRepository,
) -> impl Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error> {
    app_with_trigger(repo, None).await
}

/// Same, with a poll trigger (the worker side is the test's receiver).
pub async fn app_with_trigger(
    repo: SeaOrmRepository,
    trigger: Option<PollTrigger>,
) -> impl Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error> {
    let rbac = Rbac::bootstrap(&repo).await.unwrap();
    test::init_service(
        App::new()
            .app_data(web::Data::new(repo))
            .app_data(web::Data::from(Arc::new(rbac)))
            .app_data(web::Data::new(AuthSettings::new(JWT_SECRET, 1).unwrap()))
            .app_data(web::Data::new(test_key()))
            .app_data(web::Data::new(
                shelf_http::throttle::LoginThrottle::default(),
            ))
            .configure(|cfg| {
                if let Some(trigger) = trigger {
                    cfg.app_data(web::Data::new(trigger));
                }
            })
            .configure(shelf_http::configure),
    )
    .await
}

/// A session token for `user`, as the login endpoint would issue it.
pub fn token(user: &User) -> String {
    AuthSettings::new(JWT_SECRET, 1)
        .unwrap()
        .issue(user.id)
        .unwrap()
        .0
}

/// One key per test binary: generating is cheap, but keep tests fast.
pub fn test_key() -> InstanceKey {
    static SIGNER: std::sync::OnceLock<shelf_signing::Signer> = std::sync::OnceLock::new();
    InstanceKey {
        signer: SIGNER
            .get_or_init(|| shelf_signing::Signer::generate("test <test@example.test>").unwrap())
            .clone(),
        created_at: chrono::Utc::now(),
    }
}
