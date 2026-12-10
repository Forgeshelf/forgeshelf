//! Permission vocabulary: who (`Subject`) may do what (`GrantLevel`) on
//! which object (`Object`).

use std::fmt;

use uuid::Uuid;

use crate::model::{GrantLevel, ObjectKind, SubjectKind, Visibility};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Subject {
    User(Uuid),
    /// A read token used by apt, dnf or F-Droid clients.
    Token(Uuid),
    Anonymous,
}

impl Subject {
    pub fn kind(self) -> SubjectKind {
        match self {
            Self::User(_) => SubjectKind::User,
            Self::Token(_) => SubjectKind::Token,
            Self::Anonymous => SubjectKind::Anonymous,
        }
    }

    /// Stored id; the nil UUID for `Anonymous`.
    pub fn id(self) -> Uuid {
        match self {
            Self::User(id) | Self::Token(id) => id,
            Self::Anonymous => Uuid::nil(),
        }
    }

    pub fn from_parts(kind: SubjectKind, id: Uuid) -> Self {
        match kind {
            SubjectKind::User => Self::User(id),
            SubjectKind::Token => Self::Token(id),
            SubjectKind::Anonymous => Self::Anonymous,
        }
    }
}

/// Casbin subject string: `user:<id>`, `token:<id>` or `anonymous`.
impl fmt::Display for Subject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Anonymous => f.write_str("anonymous"),
            other => write!(f, "{}:{}", other.kind(), other.id()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Object {
    Instance,
    Shelf(Uuid),
    Source(Uuid),
}

impl Object {
    pub fn kind(self) -> ObjectKind {
        match self {
            Self::Instance => ObjectKind::Instance,
            Self::Shelf(_) => ObjectKind::Shelf,
            Self::Source(_) => ObjectKind::Source,
        }
    }

    /// Stored id; the nil UUID for `Instance`.
    pub fn id(self) -> Uuid {
        match self {
            Self::Shelf(id) | Self::Source(id) => id,
            Self::Instance => Uuid::nil(),
        }
    }

    pub fn from_parts(kind: ObjectKind, id: Uuid) -> Self {
        match kind {
            ObjectKind::Instance => Self::Instance,
            ObjectKind::Shelf => Self::Shelf(id),
            ObjectKind::Source => Self::Source(id),
        }
    }
}

/// Casbin object string: `instance`, `shelf:<id>` or `source:<id>`.
impl fmt::Display for Object {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Instance => f.write_str("instance"),
            other => write!(f, "{}:{}", other.kind(), other.id()),
        }
    }
}

impl GrantLevel {
    /// Levels granted by this one: `admin` implies `maintain` and `read`.
    pub fn implied(self) -> &'static [GrantLevel] {
        match self {
            Self::Admin => &[Self::Read, Self::Maintain, Self::Admin],
            Self::Maintain => &[Self::Read, Self::Maintain],
            Self::Read => &[Self::Read],
        }
    }
}

/// What a user may do, summed up from their grants, for a client to show
/// only the actions it may take. The server still checks every request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Permissions {
    /// Highest level on the whole instance (`admin` for instance admins).
    pub instance: Option<GrantLevel>,
    pub shelves: std::collections::BTreeMap<Uuid, GrantLevel>,
    pub sources: std::collections::BTreeMap<Uuid, GrantLevel>,
}

impl Permissions {
    /// `is_admin`: an instance administrator, who passes every check.
    pub fn of(subject: Subject, is_admin: bool, grants: &[Grant]) -> Self {
        let mut perms = Self {
            instance: is_admin.then_some(GrantLevel::Admin),
            ..Self::default()
        };
        let higher = |current: Option<GrantLevel>, level: GrantLevel| match current {
            Some(c) if c.implied().len() >= level.implied().len() => c,
            _ => level,
        };
        for grant in grants.iter().filter(|g| g.subject == subject) {
            match grant.object {
                Object::Instance => perms.instance = Some(higher(perms.instance, grant.level)),
                Object::Shelf(id) => {
                    let level = higher(perms.shelves.get(&id).copied(), grant.level);
                    perms.shelves.insert(id, level);
                }
                Object::Source(id) => {
                    let level = higher(perms.sources.get(&id).copied(), grant.level);
                    perms.sources.insert(id, level);
                }
            }
        }
        perms
    }
}

/// A stored permission grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub subject: Subject,
    pub object: Object,
    pub level: GrantLevel,
}

/// What the permission layer needs to know about a shelf.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShelfAccess {
    pub id: Uuid,
    pub visibility: Visibility,
}

impl ShelfAccess {
    /// A public shelf is readable by anonymous clients. This grant is derived
    /// from the visibility, never stored, so the two cannot disagree.
    pub fn implicit_grant(self) -> Option<Grant> {
        (self.visibility == Visibility::Public).then_some(Grant {
            subject: Subject::Anonymous,
            object: Object::Shelf(self.id),
            level: GrantLevel::Read,
        })
    }
}

/// The account behind a read token, as the permission layer needs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenCreator {
    pub token: Uuid,
    pub user: Uuid,
    pub admin: bool,
    pub disabled: bool,
}

/// `grants` with those of read tokens cut down to what their creator still
/// reads: a token given every shelf by a maintainer since demoted reads
/// only the shelves its creator reads now. Tokens of a disabled or deleted
/// account read nothing.
pub fn clamp_token_grants(grants: Vec<Grant>, creators: &[TokenCreator]) -> Vec<Grant> {
    let creators: std::collections::HashMap<Uuid, TokenCreator> =
        creators.iter().map(|c| (c.token, *c)).collect();
    let (tokens, mut out): (Vec<Grant>, Vec<Grant>) = grants
        .into_iter()
        .partition(|g| matches!(g.subject, Subject::Token(_)));
    let mut perms: std::collections::HashMap<Uuid, Permissions> = Default::default();
    for grant in tokens {
        let Subject::Token(token) = grant.subject else {
            continue;
        };
        let Some(creator) = creators.get(&token).filter(|c| !c.disabled) else {
            continue;
        };
        if creator.admin {
            out.push(grant);
            continue;
        }
        let creator_perms = perms
            .entry(creator.user)
            .or_insert_with(|| Permissions::of(Subject::User(creator.user), false, &out));
        let reads_all = creator_perms.instance.is_some();
        let read = |object| Grant {
            subject: grant.subject,
            object,
            level: GrantLevel::Read,
        };
        match grant.object {
            Object::Instance if !reads_all => out.extend(
                creator_perms
                    .shelves
                    .keys()
                    .map(|id| read(Object::Shelf(*id)))
                    .collect::<Vec<_>>(),
            ),
            Object::Shelf(id) if !reads_all && !creator_perms.shelves.contains_key(&id) => {}
            Object::Source(id) if !reads_all && !creator_perms.sources.contains_key(&id) => {}
            _ => out.push(grant),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_read_only_what_their_creator_still_reads() {
        let (keeper, admin, off) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let (shelf, other) = (Uuid::now_v7(), Uuid::now_v7());
        let (all, chosen, by_admin, orphan, disabled) = (
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
        );
        let g = |subject, object| Grant {
            subject,
            object,
            level: GrantLevel::Read,
        };
        let creator = |token, user, admin, disabled| TokenCreator {
            token,
            user,
            admin,
            disabled,
        };
        let grants = vec![
            // The demoted maintainer keeps maintain on one shelf only.
            Grant {
                subject: Subject::User(keeper),
                object: Object::Shelf(shelf),
                level: GrantLevel::Maintain,
            },
            g(Subject::Token(all), Object::Instance),
            g(Subject::Token(chosen), Object::Shelf(shelf)),
            g(Subject::Token(chosen), Object::Shelf(other)),
            g(Subject::Token(by_admin), Object::Instance),
            g(Subject::Token(orphan), Object::Instance),
            g(Subject::Token(disabled), Object::Instance),
        ];
        let out = clamp_token_grants(
            grants,
            &[
                creator(all, keeper, false, false),
                creator(chosen, keeper, false, false),
                creator(by_admin, admin, true, false),
                creator(disabled, off, true, true),
            ],
        );
        let of = |token| {
            out.iter()
                .filter(|g| g.subject == Subject::Token(token))
                .map(|g| g.object)
                .collect::<Vec<_>>()
        };
        assert_eq!(of(all), [Object::Shelf(shelf)], "every shelf down to one");
        assert_eq!(of(chosen), [Object::Shelf(shelf)]);
        assert_eq!(of(by_admin), [Object::Instance]);
        assert!(of(orphan).is_empty() && of(disabled).is_empty());
        assert!(out.iter().any(|g| g.subject == Subject::User(keeper)));
    }

    #[test]
    fn casbin_strings() {
        let id = Uuid::nil();
        assert_eq!(Subject::Anonymous.to_string(), "anonymous");
        assert_eq!(Subject::User(id).to_string(), format!("user:{id}"));
        assert_eq!(Object::Instance.to_string(), "instance");
        assert_eq!(Object::Shelf(id).to_string(), format!("shelf:{id}"));
    }

    #[test]
    fn parts_round_trip() {
        let id = Uuid::now_v7();
        for s in [Subject::User(id), Subject::Token(id), Subject::Anonymous] {
            assert_eq!(Subject::from_parts(s.kind(), s.id()), s);
        }
        for o in [Object::Instance, Object::Shelf(id), Object::Source(id)] {
            assert_eq!(Object::from_parts(o.kind(), o.id()), o);
        }
    }

    #[test]
    fn higher_levels_imply_lower_ones() {
        assert_eq!(GrantLevel::Read.implied(), [GrantLevel::Read]);
        assert!(GrantLevel::Admin.implied().contains(&GrantLevel::Maintain));
        assert!(!GrantLevel::Maintain.implied().contains(&GrantLevel::Admin));
    }

    #[test]
    fn only_public_shelves_grant_anonymous_read() {
        let id = Uuid::now_v7();
        let public = ShelfAccess {
            id,
            visibility: Visibility::Public,
        };
        let private = ShelfAccess {
            id,
            visibility: Visibility::Private,
        };
        assert_eq!(
            public.implicit_grant(),
            Some(Grant {
                subject: Subject::Anonymous,
                object: Object::Shelf(id),
                level: GrantLevel::Read
            })
        );
        assert_eq!(private.implicit_grant(), None);
    }

    #[test]
    fn permissions_keep_the_highest_level_per_object() {
        let user = Subject::User(Uuid::now_v7());
        let shelf = Uuid::now_v7();
        let grant = |object, level| Grant {
            subject: user,
            object,
            level,
        };
        let grants = [
            grant(Object::Instance, GrantLevel::Read),
            grant(Object::Instance, GrantLevel::Maintain),
            grant(Object::Shelf(shelf), GrantLevel::Admin),
            grant(Object::Shelf(shelf), GrantLevel::Read),
            Grant {
                subject: Subject::Anonymous,
                object: Object::Instance,
                level: GrantLevel::Admin,
            },
        ];
        let perms = Permissions::of(user, false, &grants);
        assert_eq!(perms.instance, Some(GrantLevel::Maintain));
        assert_eq!(perms.shelves[&shelf], GrantLevel::Admin);
        assert!(perms.sources.is_empty());
        assert_eq!(
            Permissions::of(user, true, &[]).instance,
            Some(GrantLevel::Admin)
        );
    }
}
