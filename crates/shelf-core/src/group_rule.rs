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

/// The provider whose group names are DNs, compared as LDAP does.
pub const LDAP: &str = "ldap";

/// `s` cut at each `sep` that no backslash escapes; the escapes stay.
pub fn split_unescaped(s: &str, sep: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut escaped) = (0, false);
    for (i, c) in s.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            _ if c == sep => {
                parts.push(&s[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}

/// An LDAP group name as compared: a DN with its attribute types and
/// values lowercased and the spaces around `,` and `=` dropped (`CN=Domain
/// Admins, DC=corp` and `cn=domain admins,dc=corp` are one group, as for
/// the directory's cn, ou and dc); any other name trimmed and lowercased.
pub fn normalize_ldap_group(group: &str) -> String {
    let rdns = split_unescaped(group.trim(), ',');
    let pairs: Option<Vec<(&str, &str)>> = rdns
        .iter()
        .map(|rdn| {
            let mut kv = split_unescaped(rdn, '=').into_iter();
            let key = kv.next()?;
            kv.next()?;
            Some((key, &rdn[key.len() + 1..]))
        })
        .collect();
    match pairs {
        Some(pairs) => pairs
            .iter()
            .map(|(k, v)| format!("{}={}", k.trim(), v.trim()).to_lowercase())
            .collect::<Vec<_>>()
            .join(","),
        None => group.trim().to_lowercase(),
    }
}

/// Whether `group`, as a rule or setting names it, is among `groups`, as
/// the provider sent them (already normalized for LDAP).
pub fn in_groups(provider: &str, group: &str, groups: &[String]) -> bool {
    if provider == LDAP {
        groups.contains(&normalize_ldap_group(group))
    } else {
        groups.iter().any(|g| g == group)
    }
}

/// Applies the rules of `provider` to `groups`.
pub fn access_from(rules: &[GroupRule], provider: &str, groups: &[String]) -> ProviderAccess {
    let mut access = ProviderAccess::default();
    for rule in rules
        .iter()
        .filter(|r| r.provider == provider && in_groups(provider, &r.group, groups))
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

    #[test]
    fn ldap_group_names_compare_as_the_directory_does() {
        let n = normalize_ldap_group;
        assert_eq!(
            n("CN=Domain Admins, CN=Users ,DC=corp,DC=example"),
            "cn=domain admins,cn=users,dc=corp,dc=example"
        );
        assert_eq!(n(" cn = ops ,ou=groups"), "cn=ops,ou=groups");
        assert_eq!(n("cn=R\\, D,ou=g"), "cn=r\\, d,ou=g");
        assert_eq!(n(" Ops "), "ops");
        assert_eq!(n("R, D"), "r, d", "not a DN: kept whole");
        let groups = vec![n("cn=Domain Admins,cn=Users,dc=corp,dc=example")];
        assert!(in_groups(
            LDAP,
            "CN=Domain Admins, CN=Users, DC=corp, DC=example",
            &groups
        ));
        assert!(!in_groups(
            "oidc",
            "CN=Domain Admins,CN=Users,DC=corp,DC=example",
            &groups
        ));
        let rules = [rule(LDAP, "CN=Ops,OU=Groups,DC=x", RuleGives::Admin)];
        assert_eq!(
            access_from(&rules, LDAP, &[n("cn=ops,ou=groups,dc=x")]).role,
            Role::Admin
        );
    }
}
