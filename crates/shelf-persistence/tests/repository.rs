use shelf_core::access::{Object, Subject};
use shelf_core::model::{GrantLevel, Role, Visibility};
use shelf_core::repository::{AccessRepository, PersistenceError, UserRepository};
use shelf_core::user::NewUser;
use shelf_persistence::{SeaOrmRepository, connect, run_migrations};

async fn repo() -> SeaOrmRepository {
    let conn = connect("sqlite::memory:").await.unwrap();
    run_migrations(&conn).await.unwrap();
    SeaOrmRepository::new(conn)
}

fn admin() -> NewUser {
    NewUser {
        username: "admin".into(),
        display_name: "Admin".into(),
        password_hash: "$argon2id$placeholder".into(),
        role: Role::Admin,
    }
}

#[tokio::test]
async fn users_are_created_and_found() {
    let repo = repo().await;
    assert_eq!(repo.count_users().await.unwrap(), 0);

    let created = repo.create_user(admin()).await.unwrap();
    assert_eq!(created.role, Role::Admin);
    assert_eq!(repo.count_users().await.unwrap(), 1);
    assert_eq!(
        repo.find_user(created.id).await.unwrap(),
        Some(created.clone())
    );
    assert_eq!(
        repo.find_user_by_username("admin").await.unwrap(),
        Some(created)
    );
    assert_eq!(repo.find_user_by_username("nobody").await.unwrap(), None);
}

#[tokio::test]
async fn usernames_are_unique() {
    let repo = repo().await;
    repo.create_user(admin()).await.unwrap();
    assert_eq!(
        repo.create_user(admin()).await.unwrap_err(),
        PersistenceError::UniqueViolation("this username is already taken".into())
    );
}

#[tokio::test]
async fn seeded_shelves_are_public_and_have_no_stored_grant() {
    let repo = repo().await;
    let shelves = repo.list_shelf_access().await.unwrap();
    assert_eq!(shelves.len(), 3);
    assert!(shelves.iter().all(|s| s.visibility == Visibility::Public));
    let implicit: Vec<_> = shelves.iter().filter_map(|s| s.implicit_grant()).collect();
    assert_eq!(implicit.len(), 3);
    assert!(implicit.iter().all(|g| g.subject == Subject::Anonymous
        && matches!(g.object, Object::Shelf(_))
        && g.level == GrantLevel::Read));
    assert!(repo.list_grants().await.unwrap().is_empty());
}
