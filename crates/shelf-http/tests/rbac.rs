mod common;

use chrono::Utc;
use sea_orm::{ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter};
use shelf_core::access::{Object, Subject};
use shelf_core::model::{GrantLevel, ObjectKind, ShelfFormat, SubjectKind, Visibility};
use shelf_core::repository::ReadTokenRepository;
use shelf_http::rbac::Rbac;
use shelf_persistence::SeaOrmRepository;
use shelf_persistence::entity::{grant, shelf};
use uuid::Uuid;

async fn apt_shelf(repo: &SeaOrmRepository) -> shelf::Model {
    shelf::Entity::find()
        .filter(shelf::Column::Format.eq(ShelfFormat::Apt.as_str()))
        .one(repo.connection())
        .await
        .unwrap()
        .unwrap()
}

async fn grant(repo: &SeaOrmRepository, subject: Subject, object: Object, level: GrantLevel) {
    grant::ActiveModel {
        id: Set(Uuid::now_v7()),
        subject_kind: Set(subject.kind().as_str().into()),
        subject_id: Set(subject.id()),
        object_kind: Set(object.kind().as_str().into()),
        object_id: Set(object.id()),
        level: Set(level.as_str().into()),
        created_by: Set(None),
        origin: sea_orm::ActiveValue::Set("local".into()),
        created_at: Set(Utc::now()),
    }
    .insert(repo.connection())
    .await
    .unwrap();
}

#[tokio::test]
async fn anonymous_reads_public_shelves_only() {
    let repo = common::repo().await;
    let apt = apt_shelf(&repo).await;
    let rbac = Rbac::bootstrap(&repo).await.unwrap();
    let shelf = Object::Shelf(apt.id);

    assert!(
        rbac.allows(Subject::Anonymous, shelf, GrantLevel::Read)
            .await
    );
    assert!(
        !rbac
            .allows(Subject::Anonymous, shelf, GrantLevel::Maintain)
            .await
    );

    let mut row: shelf::ActiveModel = apt.into();
    row.visibility = Set(Visibility::Private.as_str().into());
    row.update(repo.connection()).await.unwrap();
    rbac.reload(&repo).await.unwrap();

    assert!(
        !rbac
            .allows(Subject::Anonymous, shelf, GrantLevel::Read)
            .await
    );
}

#[tokio::test]
async fn grants_imply_lower_levels_and_stay_on_their_object() {
    let repo = common::repo().await;
    let apt = Object::Shelf(apt_shelf(&repo).await.id);
    let other = Object::Shelf(Uuid::now_v7());
    let user = Subject::User(Uuid::now_v7());
    // A token reads through its creator: an administrator here.
    let creator = common::create_user(&repo, "root", shelf_core::model::Role::Admin).await;
    let token = repo
        .create_read_token(shelf_core::token::NewReadToken {
            name: "ci".into(),
            created_by: creator.id,
            token_hash: "h".repeat(64),
            expires_at: None,
            shelf_ids: vec![],
        })
        .await
        .unwrap();
    let token = Subject::Token(token.id);
    grant(&repo, user, apt, GrantLevel::Maintain).await;
    grant(&repo, token, apt, GrantLevel::Read).await;
    let rbac = Rbac::bootstrap(&repo).await.unwrap();

    assert!(rbac.allows(user, apt, GrantLevel::Read).await);
    assert!(rbac.allows(user, apt, GrantLevel::Maintain).await);
    assert!(!rbac.allows(user, apt, GrantLevel::Admin).await);
    assert!(!rbac.allows(user, other, GrantLevel::Read).await);
    assert!(rbac.allows(token, apt, GrantLevel::Read).await);
    assert!(!rbac.allows(token, apt, GrantLevel::Maintain).await);
    assert!(
        rbac.require(token, apt, GrantLevel::Maintain)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn reload_drops_revoked_grants() {
    let repo = common::repo().await;
    let user = Subject::User(Uuid::now_v7());
    grant(&repo, user, Object::Instance, GrantLevel::Admin).await;
    let rbac = Rbac::bootstrap(&repo).await.unwrap();
    assert!(rbac.allows(user, Object::Instance, GrantLevel::Admin).await);

    grant::Entity::delete_many()
        .filter(grant::Column::SubjectKind.eq(SubjectKind::User.as_str()))
        .filter(grant::Column::ObjectKind.eq(ObjectKind::Instance.as_str()))
        .exec(repo.connection())
        .await
        .unwrap();
    rbac.reload(&repo).await.unwrap();

    assert!(!rbac.allows(user, Object::Instance, GrantLevel::Read).await);
}

#[actix_web::test]
async fn the_same_grant_from_two_origins_loads_once() {
    let repo = common::repo().await;
    let user = common::create_user(&repo, "bob", shelf_core::model::Role::User).await;
    for origin in ["local", "oidc"] {
        grant::ActiveModel {
            id: Set(uuid::Uuid::now_v7()),
            subject_kind: Set("user".into()),
            subject_id: Set(user.id),
            object_kind: Set("instance".into()),
            object_id: Set(uuid::Uuid::nil()),
            level: Set("read".into()),
            created_by: Set(None),
            origin: Set(origin.into()),
            created_at: Set(chrono::Utc::now()),
        }
        .insert(repo.connection())
        .await
        .unwrap();
    }
    let rbac = shelf_http::rbac::Rbac::bootstrap(&repo).await.unwrap();
    assert!(
        rbac.allows(
            shelf_core::access::Subject::User(user.id),
            shelf_core::access::Object::Instance,
            shelf_core::model::GrantLevel::Read
        )
        .await
    );
}
