//! Rules from an identity provider's groups to Forgeshelf access.

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::access::Object;
use crate::model::{GrantLevel, Role};

/// What a group gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleGives {
    /// The `admin` role.
    Admin,
    Grant(Object, GrantLevel),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupRule {
    pub id: Uuid,
    pub provider: String,
    pub group: String,
    pub gives: RuleGives,
    pub created_at: DateTime<Utc>,
}

/// What deleting a rule took back from the accounts of its provider.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleRemoval {
    /// Grants from the provider on the rule's object, at the rule's level.
    pub grants: u64,
    /// Accounts of the provider that lost the `admin` role.
    pub demoted: Vec<String>,
    /// The one kept as administrator, all the others being demoted.
    pub kept: Option<String>,
}

/// The access a set of rules gives to someone in `groups`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderAccess {
    /// `admin` when a rule gives it, else `user`.
    pub role: Role,
    /// One grant per object, the highest level.
    pub grants: Vec<(Object, GrantLevel)>,
}

impl Default for ProviderAccess {
    fn default() -> Self {
        Self {
            role: Role::User,
            grants: Vec::new(),
        }
    }
}

/// Applies the rules of `provider` to `groups`.
pub fn access_from(rules: &[GroupRule], provider: &str, groups: &[String]) -> ProviderAccess {
    let mut access = ProviderAccess::default();
    for rule in rules
        .iter()
        .filter(|r| r.provider == provider && groups.contains(&r.group))
    {
        match rule.gives {
            RuleGives::Admin => access.role = Role::Admin,
            RuleGives::Grant(object, level) => {
                match access.grants.iter_mut().find(|(o, _)| *o == object) {
                    Some((_, current)) if current.implied().len() < level.implied().len() => {
                        *current = level;
                    }
                    Some(_) => {}
                    None => access.grants.push((object, level)),
                }
            }
        }
    }
    access
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(provider: &str, group: &str, gives: RuleGives) -> GroupRule {
        GroupRule {
            id: Uuid::now_v7(),
            provider: provider.into(),
            group: group.into(),
            gives,
            created_at: Utc::now(),
        }
    }

    #[test]
    fn rules_give_the_role_and_the_highest_grants() {
        let shelf = Object::Shelf(Uuid::now_v7());
        let rules = [
            rule("oidc", "admins", RuleGives::Admin),
            rule(
                "oidc",
                "dev",
                RuleGives::Grant(Object::Instance, GrantLevel::Read),
            ),
            rule(
                "oidc",
                "ops",
                RuleGives::Grant(Object::Instance, GrantLevel::Maintain),
            ),
            rule("oidc", "dev", RuleGives::Grant(shelf, GrantLevel::Admin)),
            rule("github", "dev", RuleGives::Grant(shelf, GrantLevel::Read)),
        ];
        let groups = |g: &[&str]| g.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let dev = access_from(&rules, "oidc", &groups(&["dev", "ops"]));
        assert_eq!(dev.role, Role::User);
        assert_eq!(
            dev.grants,
            [
                (Object::Instance, GrantLevel::Maintain),
                (shelf, GrantLevel::Admin)
            ]
        );
        assert_eq!(
            access_from(&rules, "oidc", &groups(&["admins"])).role,
            Role::Admin
        );
        assert_eq!(access_from(&rules, "oidc", &[]), ProviderAccess::default());
    }
}
