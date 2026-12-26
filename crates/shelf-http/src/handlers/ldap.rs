//! LDAP accounts: sign-in through the password form, and the check that
//! disables accounts gone from the directory.

use actix_web::web;
use chrono::Utc;
use shelf_core::access::Object;
use shelf_core::model::GrantLevel;
use shelf_core::repository::{PersistenceError, UserRepository};
use shelf_core::user::{User, UserUpdate};
use shelf_persistence::SeaOrmRepository;

use crate::auth::AuthUser;
use crate::handlers::error::ApiError;
use crate::handlers::oidc::{Policy, account, apply_rules};
use crate::handlers::tokens::reload;
use crate::ldap::{CheckReport, LdapAuth, PROVIDER};
use crate::oidc::ProviderIdentity;
use crate::rbac::Rbac;
use crate::throttle::LoginThrottle;

/// Signs `username` in through the directory. None: unknown, wrong
/// password, not in the required group, or no account may be created.
/// The entry found is throttled too, whatever name reached it.
pub async fn sign_in(
    ldap: &LdapAuth,
    repo: &SeaOrmRepository,
    rbac: &Rbac,
    throttle: &LoginThrottle,
    address: &str,
    username: &str,
    password: &str,
) -> Result<Option<User>, ApiError> {
    let unavailable = |e: crate::ldap::LdapError| {
        log::error!("{e}");
        ApiError::Unavailable("the directory cannot be reached".into())
    };
    if username.is_empty() || password.is_empty() {
        return Ok(None);
    }
    let Some(candidate) = ldap.find_user(username).await.map_err(unavailable)? else {
        return Ok(None);
    };
    let subject = candidate.identity.subject.clone();
    if let Err(wait) = throttle.check_directory(&subject, username, address) {
        return Err(ApiError::TooManyRequests(
            "too many failed sign-in attempts, retry later".into(),
            wait.as_secs(),
        ));
    }
    let identity = match ldap.bind(candidate, password).await {
        Ok(Some(identity)) => identity,
        Ok(None) => return Ok(None),
        Err(e) => {
            throttle.release_directory(&subject, address);
            return Err(unavailable(e));
        }
    };
    let accepted = accept(ldap, repo, rbac, &identity).await;
    match outcome(&accepted, |user| !user.is_disabled()) {
        Outcome::Success => throttle.record_directory_success(&subject, address),
        Outcome::Failure => {}
        Outcome::Release => throttle.release_directory(&subject, address),
    }
    accepted
}

/// What a bound sign-in leaves on its directory entry's counters.
#[derive(Debug, PartialEq)]
enum Outcome {
    /// Clears the entry's failures from the address, and vouches for it.
    Success,
    /// Stays counted.
    Failure,
    /// Taken back: the attempt was not about credentials.
    Release,
}

/// Only an account that may sign in is a success; one turned away (out of
/// the required group, not creatable, disabled) stays a failure.
fn outcome<T>(accepted: &Result<Option<T>, ApiError>, enabled: impl Fn(&T) -> bool) -> Outcome {
    match accepted {
        Ok(Some(user)) if enabled(user) => Outcome::Success,
        Ok(_) => Outcome::Failure,
        Err(_) => Outcome::Release,
    }
}

/// The account of a directory identity whose password was accepted, with
/// its group rules applied. None: not in the required group, or no account
/// may be created.
async fn accept(
    ldap: &LdapAuth,
    repo: &SeaOrmRepository,
    rbac: &Rbac,
    identity: &crate::oidc::ProviderIdentity,
) -> Result<Option<User>, ApiError> {
    let config = ldap.config();
    let policy = Policy {
        provider: PROVIDER,
        auto_create: config.auto_create,
        required_group: config.required_group.as_deref(),
    };
    let Some(user) = account(repo, &policy, identity).await? else {
        return Ok(None);
    };
    apply_rules(repo, rbac, &user, &identity.groups)
        .await
        .map(Some)
}

/// Whether the check would disable too many accounts to be trusted: more
/// than half of them, and more than one. A service account that lost read
/// access finds nobody, and would otherwise disable everyone.
fn too_many_gone(checked: usize, gone: usize) -> bool {
    gone > 1 && gone * 2 > checked
}

/// Looks up every active LDAP account: those gone from the directory or
/// out of the required group are disabled, the others get their group
/// rules again. A directory that cannot be reached, or that would have most
/// accounts disabled, changes nothing; the last active administrator is
/// never disabled.
pub async fn check_accounts(
    ldap: &LdapAuth,
    repo: &SeaOrmRepository,
    rbac: &Rbac,
) -> Result<CheckReport, ApiError> {
    let required = ldap.config().required_group.as_deref();
    check_accounts_with(repo, rbac, required, ldap).await
}

/// Where the check finds a subject: the directory, or a stand-in.
pub trait Directory: Sync {
    fn find(
        &self,
        subject: &str,
    ) -> impl Future<Output = Result<Option<ProviderIdentity>, crate::ldap::LdapError>> + Send;
}

impl Directory for LdapAuth {
    fn find(
        &self,
        subject: &str,
    ) -> impl Future<Output = Result<Option<ProviderIdentity>, crate::ldap::LdapError>> + Send {
        self.lookup(subject)
    }
}

/// `check_accounts` against `directory`.
pub async fn check_accounts_with(
    repo: &SeaOrmRepository,
    rbac: &Rbac,
    required: Option<&str>,
    directory: &impl Directory,
) -> Result<CheckReport, ApiError> {
    let mut report = CheckReport::default();
    let users: Vec<User> = repo
        .list_users()
        .await?
        .into_iter()
        .filter(|u| !u.is_disabled() && u.external.as_ref().is_some_and(|e| e.provider == PROVIDER))
        .collect();
    let mut found = Vec::new();
    let mut gone = Vec::new();
    for user in users {
        let subject = &user.external.as_ref().expect("filtered").subject;
        let identity = directory.find(subject).await.map_err(|e| {
            log::error!("{e}");
            ApiError::Unavailable("the directory cannot be reached".into())
        })?;
        report.checked += 1;
        match identity {
            Some(identity)
                if required.is_none_or(|g| {
                    shelf_core::group_rule::in_groups(PROVIDER, g, &identity.groups)
                }) =>
            {
                found.push((user, identity));
            }
            _ => gone.push(user),
        }
    }
    if too_many_gone(report.checked, gone.len()) {
        log::error!(
            "LDAP check: {} of {} accounts gone from the directory or its group, nothing changed; \
             check the service account's read access, or disable them by hand",
            gone.len(),
            report.checked
        );
        return Err(ApiError::Conflict(format!(
            "{} of {} LDAP accounts would be disabled: nothing changed. Check the service \
             account's read access, or disable them by hand",
            gone.len(),
            report.checked
        )));
    }
    for user in gone {
        let disabled = repo
            .update_user(
                user.id,
                UserUpdate {
                    display_name: user.display_name.clone(),
                    role: user.role,
                    disabled: true,
                    password_hash: None,
                    role_pinned: None,
                    local_password_only: false,
                },
                Utc::now(),
            )
            .await;
        match disabled {
            Ok(_) => {
                log::info!(
                    "LDAP: disabling {}, gone from the directory or its group",
                    user.username
                );
                report.disabled.push(user.username.clone());
            }
            Err(PersistenceError::LastAdmin) => {
                log::warn!(
                    "LDAP: {} is gone from the directory or its group, but kept: the last active administrator",
                    user.username
                );
                report.kept.push(user.username.clone());
            }
            Err(e) => return Err(e.into()),
        }
    }
    // After the disablements: an administrator gone from the directory
    // is not kept as the last one at the expense of one still there.
    for (user, identity) in found {
        apply_rules(repo, rbac, &user, &identity.groups).await?;
    }
    if !report.disabled.is_empty() {
        reload(rbac, repo).await?;
    }
    Ok(report)
}

/// `POST /api/v1/auth/ldap/check` (administrators): the daily check, now.
pub async fn check(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    ldap: Option<web::Data<LdapAuth>>,
) -> Result<web::Json<CheckReport>, ApiError> {
    auth.require(&rbac, &[Object::Instance], GrantLevel::Admin)
        .await?;
    let ldap = ldap.ok_or_else(|| ApiError::Unavailable("LDAP is not configured".into()))?;
    Ok(web::Json(check_accounts(&ldap, &repo, &rbac).await?))
}

/// Runs the check every day, the first time a minute after startup.
pub fn spawn_daily_check(ldap: web::Data<LdapAuth>, repo: SeaOrmRepository, rbac: web::Data<Rbac>) {
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        let mut every = tokio::time::interval(std::time::Duration::from_secs(24 * 3600));
        loop {
            every.tick().await;
            match check_accounts(&ldap, &repo, &rbac).await {
                Ok(report) => log::info!(
                    "LDAP check: {} accounts, {} disabled",
                    report.checked,
                    report.disabled.len()
                ),
                Err(e) => log::warn!("LDAP check skipped: {e:?}"),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{Outcome, outcome, too_many_gone};
    use crate::handlers::error::ApiError;

    #[test]
    fn a_check_losing_most_accounts_is_not_trusted() {
        assert!(!too_many_gone(1, 1), "one account gone of one");
        assert!(!too_many_gone(4, 2), "half");
        assert!(!too_many_gone(10, 1));
        assert!(too_many_gone(2, 2));
        assert!(too_many_gone(5, 3));
        assert!(!too_many_gone(0, 0));
    }

    #[test]
    fn only_an_enabled_account_clears_the_entry() {
        let enabled = |e: &bool| *e;
        assert_eq!(outcome(&Ok(Some(true)), enabled), Outcome::Success);
        assert_eq!(outcome(&Ok(Some(false)), enabled), Outcome::Failure);
        assert_eq!(outcome(&Ok(None), enabled), Outcome::Failure);
        let error: Result<Option<bool>, ApiError> = Err(ApiError::Internal("db".into()));
        assert_eq!(outcome(&error, enabled), Outcome::Release);
    }
}
