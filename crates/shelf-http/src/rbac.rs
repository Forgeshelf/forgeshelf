//! Permission checks, backed by an in-memory casbin enforcer rebuilt from
//! the database (stored grants + anonymous read on public shelves).

use casbin::{CoreApi, DefaultModel, Enforcer, MemoryAdapter, MgmtApi};
use shelf_core::access::{Grant, Object, Subject, clamp_token_grants};
use shelf_core::model::GrantLevel;
use shelf_core::repository::AccessRepository;
use tokio::sync::{Mutex, RwLock};

use crate::handlers::error::ApiError;

const MODEL_CONF: &str = include_str!("../casbin/model.conf");

pub struct Rbac {
    enforcer: RwLock<Enforcer>,
    // Serializes snapshot + apply: two interleaved reloads could otherwise
    // apply an older snapshot last and resurrect a revoked grant.
    reload_lock: Mutex<()>,
}

#[derive(Debug, thiserror::Error)]
pub enum RbacError {
    #[error("casbin: {0}")]
    Casbin(#[from] casbin::Error),
    #[error("loading policies: {0}")]
    Repository(#[from] shelf_core::repository::PersistenceError),
}

impl Rbac {
    /// Build the enforcer and load every policy from `repo`.
    pub async fn bootstrap(repo: &dyn AccessRepository) -> Result<Self, RbacError> {
        let model = DefaultModel::from_str(MODEL_CONF).await?;
        let enforcer = Enforcer::new(model, MemoryAdapter::default()).await?;
        let rbac = Self {
            enforcer: RwLock::new(enforcer),
            reload_lock: Mutex::new(()),
        };
        rbac.reload(repo).await?;
        Ok(rbac)
    }

    /// Rebuild every policy from `repo`. Call after any grant, role, account
    /// or shelf visibility change.
    pub async fn reload(&self, repo: &dyn AccessRepository) -> Result<(), RbacError> {
        let _guard = self.reload_lock.lock().await;
        // Read tokens read only what their creator still reads.
        let mut grants = clamp_token_grants(
            repo.list_grants().await?,
            &repo.list_token_creators().await?,
        );
        grants.extend(
            repo.list_shelf_access()
                .await?
                .into_iter()
                .filter_map(|shelf| shelf.implicit_grant()),
        );
        // The same grant may come from several origins (by hand, from a
        // provider): casbin refuses a batch holding a duplicate.
        let policies: Vec<Vec<String>> = grants
            .iter()
            .flat_map(expand)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();

        let mut enforcer = self.enforcer.write().await;
        enforcer.clear_policy().await?;
        if !policies.is_empty() {
            enforcer.add_policies(policies).await?;
        }
        Ok(())
    }

    /// Whether `subject` holds at least `level` on `object`.
    pub async fn allows(&self, subject: Subject, object: Object, level: GrantLevel) -> bool {
        let enforcer = self.enforcer.read().await;
        enforcer
            .enforce((subject.to_string(), object.to_string(), level.as_str()))
            .unwrap_or(false)
    }

    /// Like `allows`, as a handler guard. The 403 is the same whether the
    /// object exists or not.
    pub async fn require(
        &self,
        subject: Subject,
        object: Object,
        level: GrantLevel,
    ) -> Result<(), ApiError> {
        if self.allows(subject, object, level).await {
            Ok(())
        } else {
            Err(ApiError::forbidden())
        }
    }
}

/// One policy line per implied level.
fn expand(grant: &Grant) -> impl Iterator<Item = Vec<String>> + '_ {
    grant.level.implied().iter().map(move |level| {
        vec![
            grant.subject.to_string(),
            grant.object.to_string(),
            level.as_str().to_owned(),
        ]
    })
}
