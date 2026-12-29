//! The daily LDAP check against a directory stand-in.

mod common;

use shelf_core::group_rule::RuleGives;
use shelf_core::model::Role;
use shelf_core::repository::UserRepository;
use shelf_core::user::{ExternalIdentity, NewExternalUser, User};
use shelf_http::handlers::error::ApiError;
use shelf_http::handlers::ldap::{Directory, check_accounts_with};
use shelf_http::oidc::ProviderIdentity;
use shelf_http::rbac::Rbac;
use shelf_persistence::SeaOrmRepository;

async fn ldap_admin(repo: &SeaOrmRepository, name: &str) -> User {
    repo.create_external_user(NewExternalUser {
        username: name.into(),
        display_name: name.into(),
        role: Role::Admin,
        identity: ExternalIdentity {
            provider: "ldap".into(),
            subject: name.into(),
        },
    })
    .await
    .unwrap()
}

/// A directory knowing these subjects, in no group.
struct Known(&'static [&'static str]);

impl Directory for Known {
    fn find(
        &self,
        subject: &str,
    ) -> impl Future<Output = Result<Option<ProviderIdentity>, shelf_http::ldap::LdapError>> + Send
    {
        let found = self.0.contains(&subject).then(|| ProviderIdentity {
            subject: subject.to_owned(),
            username: Some(subject.to_owned()),
            name: None,
            email: None,
            groups: Vec::new(),
        });
        std::future::ready(Ok(found))
    }
}

#[actix_web::test]
async fn the_administrator_still_in_the_directory_is_the_one_kept() {
    let repo = common::repo().await;
    repo.create_group_rule(
        "ldap",
        "cn=admins,ou=groups,dc=example,dc=org",
        RuleGives::Admin,
    )
    .await
    .unwrap();
    let gone = ldap_admin(&repo, "gone").await;
    let present = ldap_admin(&repo, "present").await;
    let rbac = Rbac::bootstrap(&repo).await.unwrap();

    let report = check_accounts_with(&repo, &rbac, None, &Known(&["present"]))
        .await
        .unwrap();
    assert_eq!(report.disabled, ["gone"]);
    assert!(report.kept.is_empty());
    assert!(
        repo.find_user(gone.id)
            .await
            .unwrap()
            .unwrap()
            .is_disabled()
    );
    let present = repo.find_user(present.id).await.unwrap().unwrap();
    assert!(present.is_admin() && !present.is_disabled());
}

#[actix_web::test]
async fn the_last_administrator_is_kept_even_gone() {
    let repo = common::repo().await;
    let only = ldap_admin(&repo, "only").await;
    let rbac = Rbac::bootstrap(&repo).await.unwrap();

    let report = check_accounts_with(&repo, &rbac, None, &Known(&[]))
        .await
        .unwrap();
    assert_eq!(report.kept, ["only"]);
    assert!(report.disabled.is_empty());
    assert!(
        !repo
            .find_user(only.id)
            .await
            .unwrap()
            .unwrap()
            .is_disabled()
    );
}

#[actix_web::test]
async fn a_check_losing_most_accounts_changes_nothing() {
    let repo = common::repo().await;
    common::create_user(&repo, "root", Role::Admin).await;
    for name in ["a", "b", "c"] {
        ldap_admin(&repo, name).await;
    }
    let rbac = Rbac::bootstrap(&repo).await.unwrap();
    let refused = check_accounts_with(&repo, &rbac, None, &Known(&["a"])).await;
    assert!(matches!(refused, Err(ApiError::Conflict(_))), "{refused:?}");
    assert!(
        repo.list_users()
            .await
            .unwrap()
            .iter()
            .all(|u| !u.is_disabled())
    );
}

/// A directory where every subject is in `group` only.
struct InGroup(&'static str);

impl Directory for InGroup {
    fn find(
        &self,
        subject: &str,
    ) -> impl Future<Output = Result<Option<ProviderIdentity>, shelf_http::ldap::LdapError>> + Send
    {
        std::future::ready(Ok(Some(ProviderIdentity {
            subject: subject.to_owned(),
            username: Some(subject.to_owned()),
            name: None,
            email: None,
            groups: shelf_http::ldap::groups(&[self.0.to_owned()]),
        })))
    }
}

const ADMINS: &str = "cn=admins,ou=groups,dc=example,dc=org";
const TRAP: &str =
    "cn=cn\\=admins\\,ou\\=groups\\,dc\\=example\\,dc\\=org,ou=selfservice,dc=example,dc=org";

#[actix_web::test]
async fn an_escaped_rdn_spelling_a_dn_neither_matches_rules_nor_the_required_group() {
    let repo = common::repo().await;
    common::create_user(&repo, "root", Role::Admin).await;
    repo.create_group_rule("ldap", ADMINS, RuleGives::Admin)
        .await
        .unwrap();
    let mallory = repo
        .create_external_user(NewExternalUser {
            username: "mallory".into(),
            display_name: "mallory".into(),
            role: Role::User,
            identity: ExternalIdentity {
                provider: "ldap".into(),
                subject: "mallory".into(),
            },
        })
        .await
        .unwrap();
    let rbac = Rbac::bootstrap(&repo).await.unwrap();

    let report = check_accounts_with(&repo, &rbac, None, &InGroup(TRAP))
        .await
        .unwrap();
    assert!(report.disabled.is_empty());
    assert_eq!(
        repo.find_user(mallory.id).await.unwrap().unwrap().role,
        Role::User
    );

    let report = check_accounts_with(&repo, &rbac, Some(ADMINS), &InGroup(ADMINS))
        .await
        .unwrap();
    assert!(report.disabled.is_empty(), "in the required group");

    let report = check_accounts_with(&repo, &rbac, Some(ADMINS), &InGroup(TRAP))
        .await
        .unwrap();
    assert_eq!(report.disabled, ["mallory"], "not in the required group");
}
