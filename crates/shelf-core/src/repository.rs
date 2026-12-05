//! Storage interfaces implemented by `shelf-persistence`.

use async_trait::async_trait;
use uuid::Uuid;

use crate::access::{Grant, ShelfAccess};
use crate::user::{NewUser, User};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PersistenceError {
    #[error("not found")]
    NotFound,
    /// A unique constraint rejected the write; the message names the field.
    #[error("{0}")]
    UniqueViolation(String),
    /// A concurrent write won; reload and retry.
    #[error("{0}")]
    Conflict(String),
    /// A stored value does not map to the domain (unknown enum, bad JSON).
    #[error("mapping error: {0}")]
    Mapping(String),
    #[error("database error: {0}")]
    Db(String),
}

pub type Result<T> = std::result::Result<T, PersistenceError>;

#[async_trait]
pub trait UserRepository: Send + Sync {
    async fn count_users(&self) -> Result<u64>;
    async fn find_user(&self, id: Uuid) -> Result<Option<User>>;
    async fn find_user_by_username(&self, username: &str) -> Result<Option<User>>;
    async fn create_user(&self, user: NewUser) -> Result<User>;
}

/// Everything the permission layer loads into casbin.
#[async_trait]
pub trait AccessRepository: Send + Sync {
    async fn list_grants(&self) -> Result<Vec<Grant>>;
    async fn list_shelf_access(&self) -> Result<Vec<ShelfAccess>>;
}
