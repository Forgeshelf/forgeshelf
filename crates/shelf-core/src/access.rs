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

#[cfg(test)]
mod tests {
    use super::*;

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
