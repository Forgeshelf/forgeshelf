//! Sign-in against an LDAP directory, for directories without an OpenID
//! Connect front: Forgeshelf binds with a service account, finds the user,
//! binds as them to check the password, then reads their groups. A daily
//! check disables accounts gone from the directory or out of the required
//! group.
//!
//! TLS is required (LDAPS or StartTLS) unless explicitly turned off for
//! tests; user input is escaped in filters; empty passwords never reach
//! the directory, since an empty password makes an unauthenticated bind
//! that many servers accept.

use std::collections::HashMap;
use std::time::Duration;

use ldap3::{Ldap, LdapConnAsync, LdapConnSettings, Scope, SearchEntry, ldap_escape};
use shelf_core::group_rule::normalize_ldap_group;

use crate::oidc::ProviderIdentity;

/// A directory entry found for a name, before its password is checked.
pub struct Candidate {
    pub identity: ProviderIdentity,
    dn: String,
}

pub const PROVIDER: &str = "ldap";
const TIMEOUT: Duration = Duration::from_secs(10);

/// `FORGESHELF_LDAP_*` settings.
#[derive(Clone, PartialEq, Eq)]
pub struct LdapConfig {
    /// `ldaps://host:636` or `ldap://host:389` (StartTLS).
    pub url: String,
    /// Plain `ldap://` without StartTLS: tests only.
    pub insecure: bool,
    /// Service account that searches users.
    pub bind_dn: String,
    pub bind_password: String,
    /// Where users are searched (`ou=people,dc=example,dc=org`).
    pub user_base: String,
    /// Filter with `{username}`, escaped before use.
    pub user_filter: String,
    /// Stable identifier of an entry (`entryUUID`, `objectGUID`…).
    pub subject_attribute: String,
    pub username_attribute: String,
    pub name_attribute: String,
    pub email_attribute: String,
    /// Group DNs of a user (`memberOf`).
    pub group_attribute: String,
    /// Label of the directory on the sign-in page.
    pub name: String,
    pub auto_create: bool,
    /// Only members of this group (its `cn` or full DN).
    pub required_group: Option<String>,
}

/// Never prints the service password.
impl std::fmt::Debug for LdapConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LdapConfig")
            .field("url", &self.url)
            .field("insecure", &self.insecure)
            .field("bind_dn", &self.bind_dn)
            .field("bind_password", &"***")
            .field("user_base", &self.user_base)
            .field("user_filter", &self.user_filter)
            .field("subject_attribute", &self.subject_attribute)
            .field("group_attribute", &self.group_attribute)
            .field("name", &self.name)
            .field("auto_create", &self.auto_create)
            .field("required_group", &self.required_group)
            .finish()
    }
}

#[derive(Debug, thiserror::Error)]
#[error("LDAP: {0}")]
pub struct LdapError(String);

impl From<ldap3::LdapError> for LdapError {
    fn from(e: ldap3::LdapError) -> Self {
        Self(e.to_string())
    }
}

/// What happened to the accounts the daily check looked at.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckReport {
    pub checked: usize,
    /// User names disabled: gone from the directory or out of the group.
    pub disabled: Vec<String>,
    /// Gone too, but kept: the last active administrator.
    pub kept: Vec<String>,
}

pub struct LdapAuth {
    config: LdapConfig,
}

impl LdapAuth {
    pub fn new(config: LdapConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &LdapConfig {
        &self.config
    }

    /// A connection bound as the service account.
    async fn service(&self) -> Result<Ldap, LdapError> {
        let mut ldap = self.connect().await?;
        ldap.simple_bind(&self.config.bind_dn, &self.config.bind_password)
            .await?
            .success()
            .map_err(|e| LdapError(format!("service bind: {e}")))?;
        Ok(ldap)
    }

    async fn connect(&self) -> Result<Ldap, LdapError> {
        let starttls = self.config.url.starts_with("ldap://") && !self.config.insecure;
        let settings = LdapConnSettings::new()
            .set_conn_timeout(TIMEOUT)
            .set_starttls(starttls);
        let (conn, mut ldap) = LdapConnAsync::with_settings(settings, &self.config.url).await?;
        ldap3::drive!(conn);
        ldap.with_timeout(TIMEOUT);
        Ok(ldap)
    }

    fn attributes(&self) -> Vec<&str> {
        let c = &self.config;
        vec![
            c.subject_attribute.as_str(),
            c.username_attribute.as_str(),
            c.name_attribute.as_str(),
            c.email_attribute.as_str(),
            c.group_attribute.as_str(),
        ]
    }

    /// The single entry matching `filter`, if exactly one does.
    async fn find(&self, ldap: &mut Ldap, filter: &str) -> Result<Option<SearchEntry>, LdapError> {
        let (entries, _) = ldap
            .search(
                &self.config.user_base,
                Scope::Subtree,
                filter,
                self.attributes(),
            )
            .await?
            .success()?;
        let mut entries: Vec<SearchEntry> =
            entries.into_iter().map(SearchEntry::construct).collect();
        Ok(match entries.len() {
            1 => entries.pop(),
            0 => None,
            n => {
                log::warn!("LDAP: {n} entries match {filter:?}: none used");
                None
            }
        })
    }

    /// The entry `username` designates, found with the service account.
    pub async fn find_user(&self, username: &str) -> Result<Option<Candidate>, LdapError> {
        let mut ldap = self.service().await?;
        let filter = user_filter(&self.config.user_filter, username);
        let entry = self.find(&mut ldap, &filter).await;
        let _ = ldap.unbind().await;
        let Some(entry) = entry? else {
            return Ok(None);
        };
        Ok(Some(Candidate {
            identity: self.identity(&entry)?,
            dn: entry.dn,
        }))
    }

    /// Binds as `candidate` with `password`, on a connection of its own.
    /// None: the wrong password.
    pub async fn bind(
        &self,
        candidate: Candidate,
        password: &str,
    ) -> Result<Option<ProviderIdentity>, LdapError> {
        if password.is_empty() {
            return Ok(None);
        }
        let mut user = self.connect().await?;
        let bound = user
            .simple_bind(&candidate.dn, password)
            .await?
            .success()
            .is_ok();
        let _ = user.unbind().await;
        Ok(bound.then_some(candidate.identity))
    }

    /// The entry whose subject attribute is `subject`, for the daily check.
    pub async fn lookup(&self, subject: &str) -> Result<Option<ProviderIdentity>, LdapError> {
        let mut ldap = self.service().await?;
        let attr = &self.config.subject_attribute;
        let mut entry = self
            .find(&mut ldap, &format!("({attr}={})", ldap_escape(subject)))
            .await?;
        // A binary subject (objectGUID) is kept in hex: match its bytes.
        if entry.is_none()
            && let Some(bytes) = from_hex(subject)
        {
            entry = self
                .find(&mut ldap, &format!("({attr}={})", escape_bytes(&bytes)))
                .await?;
        }
        let _ = ldap.unbind().await;
        entry.map(|e| self.identity(&e)).transpose()
    }

    fn identity(&self, entry: &SearchEntry) -> Result<ProviderIdentity, LdapError> {
        let c = &self.config;
        let first = |name: &str| attribute(&entry.attrs, name).and_then(|v| v.first().cloned());
        // Binary values (Active Directory's objectGUID) are in `bin_attrs`.
        let binary = || {
            entry
                .bin_attrs
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(&c.subject_attribute))
                .and_then(|(_, v)| v.first())
                .map(|bytes| to_hex(bytes))
        };
        let subject = first(&c.subject_attribute)
            .or_else(binary)
            .ok_or_else(|| LdapError(format!("{} has no {}", entry.dn, c.subject_attribute)))?;
        Ok(ProviderIdentity {
            subject,
            username: first(&c.username_attribute),
            name: first(&c.name_attribute),
            email: first(&c.email_attribute),
            groups: groups(attribute(&entry.attrs, &c.group_attribute).unwrap_or(&[])),
        })
    }
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Bytes from lowercase hex of at least 16 bytes (a GUID), as `to_hex`
/// writes them.
fn from_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() < 32
        || !s.len().is_multiple_of(2)
        || !s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

/// Every byte escaped (`\xx`), as filters take binary values.
fn escape_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("\\{b:02x}")).collect()
}

/// Attribute names are case-insensitive.
fn attribute<'a>(attrs: &'a HashMap<String, Vec<String>>, name: &str) -> Option<&'a [String]> {
    attrs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_slice())
}

/// The user filter with the escaped user name.
pub fn user_filter(template: &str, username: &str) -> String {
    template.replace("{username}", &ldap_escape(username))
}

/// Whether a group as named in a rule or `FORGESHELF_LDAP_REQUIRED_GROUP` is
/// a DN (`cn=ops,ou=groups,…`: two RDNs or more, each `type=value`) rather
/// than a short name, which matches the first RDN of a group in any branch
/// of the directory.
pub fn is_dn(group: &str) -> bool {
    use shelf_core::group_rule::split_unescaped;
    let rdns = split_unescaped(group.trim(), ',');
    rdns.len() >= 2
        && rdns.iter().all(|rdn| {
            let parts = split_unescaped(rdn, '=');
            parts.len() >= 2
                && !parts[0].trim().is_empty()
                && !rdn[parts[0].len() + 1..].trim().is_empty()
        })
}

/// Each group as its full DN and as the value of its first RDN
/// (`cn=ops,ou=groups,…` gives `ops` too), for rules to name either; both
/// normalized (`normalize_ldap_group`).
pub fn groups(dns: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for dn in dns {
        for name in first_rdn_value(dn).into_iter().chain([dn.clone()]) {
            let name = normalize_ldap_group(&name);
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

fn first_rdn_value(dn: &str) -> Option<String> {
    let mut rdn = String::new();
    let mut escaped = false;
    for c in dn.chars() {
        match c {
            _ if escaped => {
                rdn.push(c);
                escaped = false;
            }
            '\\' => escaped = true,
            ',' => break,
            _ => rdn.push(c),
        }
    }
    let (_, value) = rdn.split_once('=')?;
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_names_are_escaped_in_filters() {
        let template = "(&(objectClass=person)(uid={username}))";
        assert_eq!(
            user_filter(template, "alice"),
            "(&(objectClass=person)(uid=alice))"
        );
        assert_eq!(
            user_filter(template, "*)(uid=*"),
            "(&(objectClass=person)(uid=\\2a\\29\\28uid=\\2a))"
        );
    }

    #[test]
    fn groups_are_named_by_dn_and_first_rdn() {
        let dns = vec![
            "cn=ops,ou=groups,dc=example,dc=org".to_owned(),
            "cn=R\\, D,ou=groups,dc=example,dc=org".to_owned(),
        ];
        assert_eq!(
            groups(&dns),
            [
                "ops",
                "cn=ops,ou=groups,dc=example,dc=org",
                "r, d",
                "cn=r\\, d,ou=groups,dc=example,dc=org"
            ]
        );
        assert_eq!(first_rdn_value("noequals"), None);
        assert!(is_dn("cn=ops,ou=groups,dc=example,dc=org"));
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
    }

    #[test]
    fn binary_subjects_round_trip_through_hex() {
        let guid = [
            0x01u8, 0x2a, 0xff, 0x00, 0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x80, 0x90, 0xa0,
            0xb0, 0xc0,
        ];
        let hex = to_hex(&guid);
        assert_eq!(hex, "012aff00102030405060708090a0b0c0");
        assert_eq!(from_hex(&hex).unwrap(), guid);
        assert_eq!(escape_bytes(&guid[..3]), "\\01\\2a\\ff");
        assert_eq!(from_hex("not-hex"), None);
        assert_eq!(from_hex("abcd"), None, "too short for a GUID");
    }

    #[test]
    fn attributes_are_found_whatever_their_case() {
        let attrs = HashMap::from([("entryuuid".to_owned(), vec!["u-1".to_owned()])]);
        assert_eq!(
            attribute(&attrs, "entryUUID"),
            Some(&["u-1".to_owned()][..])
        );
    }
}
