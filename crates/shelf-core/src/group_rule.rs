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

/// `s` without its surrounding spaces, but an escaped one (`x\\ `) kept.
pub fn trim_unescaped(s: &str) -> &str {
    // Only U+0020: the one space RFC 4514 escapes, and one byte long.
    let s = s.trim_start_matches(' ');
    let end = s.trim_end_matches(' ');
    let backslashes = end.bytes().rev().take_while(|b| *b == b'\\').count();
    if backslashes % 2 == 1 && end.len() < s.len() {
        &s[..end.len() + 1]
    } else {
        end
    }
}

/// An LDAP group name as compared: a DN with its attribute types and
/// values lowercased and the unescaped spaces around `,` and `=` dropped (`CN=Domain
/// Admins, DC=corp` and `cn=domain admins,dc=corp` are one group, as for
/// the directory's cn, ou and dc); any other name trimmed and lowercased.
pub fn normalize_ldap_group(group: &str) -> String {
    let rdns = split_unescaped(trim_unescaped(group), ',');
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
            .map(|(k, v)| format!("{}={}", k.trim_matches(' '), trim_unescaped(v)).to_lowercase())
            .collect::<Vec<_>>()
            .join(","),
        None => trim_unescaped(group).to_lowercase(),
    }
}

/// Whether an LDAP group, as a rule or `FORGESHELF_LDAP_REQUIRED_GROUP`
/// names it, is a DN (`cn=ops,ou=groups,…`: two RDNs or more, each
/// `type=value`) rather than a short name, which matches the first RDN of a
/// group in any branch of the directory.
pub fn is_dn(group: &str) -> bool {
    let rdns = split_unescaped(trim_unescaped(group), ',');
    rdns.len() >= 2
        && rdns.iter().all(|rdn| {
            let parts = split_unescaped(rdn, '=');
            parts.len() >= 2
                && !parts[0].trim_matches(' ').is_empty()
                && !trim_unescaped(&rdn[parts[0].len() + 1..]).is_empty()
        })
}

/// The value of a DN's first RDN, unescaped: `ops` for `cn=ops,ou=groups`.
/// Only unescaped U+0020 spaces around it are dropped.
pub fn first_rdn_value(dn: &str) -> Option<String> {
    let rdn = split_unescaped(dn, ',')[0];
    let key = split_unescaped(rdn, '=');
    if key.len() < 2 {
        return None;
    }
    let raw = trim_unescaped(&rdn[key[0].len() + 1..]);
    let mut value = String::new();
    let mut escaped = false;
    for c in raw.chars() {
        match c {
            _ if escaped => {
                value.push(c);
                escaped = false;
            }
            '\\' => escaped = true,
            _ => value.push(c),
        }
    }
    (!value.is_empty()).then_some(value)
}

/// How two rules' groups compare: normalized for LDAP, as is otherwise.
pub fn group_key(provider: &str, group: &str) -> String {
    if provider == LDAP {
        normalize_ldap_group(group)
    } else {
        group.to_owned()
    }
}

/// Whether `group`, as a rule or setting names it, is among `groups`, as
/// the provider sent them (normalized for LDAP). With LDAP, a DN matches
/// only a group's full DN, and a short name only a group's first RDN value
/// (also of a single-RDN group like `cn=ops`), or a group sent as a bare
/// name: an escaped first RDN spelling out
/// another DN never stands for that DN.
pub fn in_groups(provider: &str, group: &str, groups: &[String]) -> bool {
    if provider != LDAP {
        return groups.iter().any(|g| g == group);
    }
    let wanted = normalize_ldap_group(group);
    if is_dn(group) {
        groups.iter().any(|g| is_dn(g) && *g == wanted)
    } else {
        if split_unescaped(&wanted, '=').len() >= 2 {
            // Written as an RDN (`cn=ops`): the groups' first RDN, still
            // escaped, so that `cn=cn\\=ops` does not pass for it.
            return groups
                .iter()
                .any(|g| split_unescaped(g, ',').first() == Some(&wanted.as_str()));
        }
        groups.iter().any(|g| {
            // A single RDN (`cn=ops`) is no DN, but still names `ops`.
            (!is_dn(g) && *g == wanted) || first_rdn_value(g).is_some_and(|v| v == wanted)
        })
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

    #[test]
    fn other_whitespace_is_kept_and_never_splits_a_character() {
        for odd in [
            "x\\\u{a0}",
            "x\\\u{3000}",
            "\u{a0}x\\\u{2003}",
            "x\\ \u{a0}",
            "\u{a0}",
        ] {
            assert_eq!(trim_unescaped(odd), odd, "{odd:?}");
            let _ = normalize_ldap_group(odd);
            let _ = normalize_ldap_group(&format!("cn={odd},ou=g"));
            let _ = is_dn(odd);
        }
        assert_eq!(trim_unescaped("  x\\  "), "x\\ ");
        assert_eq!(normalize_ldap_group("cn=\u{a0}x ,ou=g"), "cn=\u{a0}x,ou=g");
    }

    #[test]
    fn only_ascii_spaces_are_ignored_in_dns() {
        assert!(is_dn("cn=\u{a0},ou=g"));
        assert!(is_dn("cn=\\ ,ou=g"), "an escaped space is a value");
        assert!(!is_dn("cn= ,ou=g"));
        assert!(!is_dn(" , ou=g"));
        assert_eq!(normalize_ldap_group(" CN =x, OU = g "), "cn=x,ou=g");
        assert_eq!(normalize_ldap_group("\u{a0}cn=x,ou=g"), "\u{a0}cn=x,ou=g");
    }

    #[test]
    fn escaped_spaces_are_part_of_the_value() {
        let n = normalize_ldap_group;
        assert_eq!(n("cn=x\\ ,ou=g,dc=e"), "cn=x\\ ,ou=g,dc=e");
        assert_eq!(n("cn=x\\  , ou=g"), "cn=x\\ ,ou=g");
        assert_ne!(n("cn=x\\ ,ou=g,dc=e"), n("cn=x,ou=g,dc=e"));
        assert_eq!(
            n("cn=x\\\\ ,ou=g"),
            "cn=x\\\\,ou=g",
            "an escaped backslash, then a space"
        );
        assert_eq!(n("cn= \\ x,ou=g"), "cn=\\ x,ou=g");
        assert_eq!(n("cn=\\#x,ou=g"), "cn=\\#x,ou=g");
        assert_eq!(n("dc=e\\ "), "dc=e\\ ");
    }

    #[test]
    fn dns_and_short_names_never_cross() {
        let admins = "cn=admins,ou=groups,dc=example,dc=org";
        let trap = vec![normalize_ldap_group(
            "cn=cn\\=admins\\,ou\\=groups\\,dc\\=example\\,dc\\=org,ou=selfservice,dc=example,dc=org",
        )];
        assert!(!in_groups(LDAP, admins, &trap), "an escaped RDN is no DN");
        assert!(!in_groups(LDAP, "admins", &trap));
        let real = vec![normalize_ldap_group(admins)];
        assert!(in_groups(LDAP, admins, &real));
        assert!(in_groups(LDAP, "Admins", &real), "short names, deprecated");
        assert!(!in_groups(LDAP, admins, &["cn=admins".to_owned()]));
        assert!(in_groups(LDAP, "admins", &["admins".to_owned()]));
        let single = vec![normalize_ldap_group("CN=Ops")];
        assert!(
            in_groups(LDAP, "ops", &single),
            "a single RDN names its value"
        );
        assert!(!in_groups(LDAP, "cn=ops,ou=groups", &single));
        let n = |g: &str| vec![normalize_ldap_group(g)];
        assert!(
            in_groups(LDAP, "cn=ops", &n("cn=ops,ou=groups")),
            "a short name as an RDN"
        );
        assert!(in_groups(LDAP, "CN = Ops", &n("cn=ops,ou=groups")));
        assert!(in_groups(LDAP, "cn=ops", &n("cn=ops")));
        assert!(!in_groups(LDAP, "cn=ops", &n("cn=cn\\=ops,ou=x")));
        assert!(!in_groups(LDAP, "cn=ops", &n("CN=cn\\=ops,OU=anything")));
        assert!(!in_groups(LDAP, "cn=ops", &n("cn=cn\\=ops")));
        assert!(
            !in_groups(LDAP, "cn=ops", &n("ou=ops,dc=x")),
            "another attribute"
        );
        assert!(is_dn(admins));
        assert!(is_dn("cn=R\\, D,ou=groups"));
        for short in [
            "ops",
            "a=b",
            "cn=a\\,b",
            "cn=ops,ou",
            "cn=ops,=x",
            "cn=,ou=g",
            "R, D",
        ] {
            assert!(!is_dn(short), "{short}");
        }
        assert_eq!(first_rdn_value("noequals"), None);
        assert_eq!(first_rdn_value("cn=x\\ ,ou=g").as_deref(), Some("x "));
        assert_eq!(first_rdn_value("cn= ops ,ou=g").as_deref(), Some("ops"));
        assert_eq!(
            first_rdn_value("cn=\u{a0}ops\u{a0},ou=g").as_deref(),
            Some("\u{a0}ops\u{a0}")
        );
        assert_eq!(first_rdn_value("cn= ,ou=g"), None);
        assert_eq!(first_rdn_value("cn=R\\, D,ou=g").as_deref(), Some("R, D"));
    }
}
