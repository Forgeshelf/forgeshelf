//! Rules from a provider's groups to a role or grants, and their effect at
//! each sign-in: grants with the provider as origin.

use chrono::Utc;
use sea_orm::ActiveValue::Set;
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, QueryOrder};
use shelf_core::access::{Grant, Object, Subject};
use shelf_core::group_rule::{GroupRule, ProviderAccess, RuleGives, RuleRemoval};
use shelf_core::model::{Role, SubjectKind};
use shelf_core::repository::{PersistenceError, Result};
use shelf_core::user::User;
use uuid::Uuid;

use crate::SeaOrmRepository;
use crate::db::{map_db_err, parse_enum};
use crate::entity::{grant, group_rule, user};
use crate::repository::{locked_active_admins, user_from_row};

fn from_row(row: group_rule::Model) -> Result<GroupRule> {
    let gives = match (
        row.role.as_deref(),
        row.object_kind,
        row.object_id,
        row.level,
    ) {
        (Some("admin"), _, _, _) => RuleGives::Admin,
        (None, Some(kind), Some(id), Some(level)) => RuleGives::Grant(
            Object::from_parts(parse_enum(&kind)?, id),
            parse_enum(&level)?,
        ),
        _ => {
            return Err(PersistenceError::Mapping(format!(
                "group rule {} gives nothing",
                row.id
            )));
        }
    };
    Ok(GroupRule {
        id: row.id,
        provider: row.provider,
        group: row.group_name,
        gives,
        created_at: row.created_at,
    })
}

impl SeaOrmRepository {
    pub async fn list_group_rules(&self) -> Result<Vec<GroupRule>> {
        group_rule::Entity::find()
            .order_by_asc(group_rule::Column::Provider)
            .order_by_asc(group_rule::Column::GroupName)
            .order_by_asc(group_rule::Column::CreatedAt)
            .all(self.connection())
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(from_row)
            .collect()
    }

    pub async fn create_group_rule(
        &self,
        provider: &str,
        group: &str,
        gives: RuleGives,
    ) -> Result<GroupRule> {
        let (role, object_kind, object_id, level) = match gives {
            RuleGives::Admin => (Some("admin".to_owned()), None, None, None),
            RuleGives::Grant(object, level) => (
                None,
                Some(object.kind().as_str().to_owned()),
                Some(object.id()),
                Some(level.as_str().to_owned()),
            ),
        };
        let row = group_rule::ActiveModel {
            id: Set(Uuid::now_v7()),
            provider: Set(provider.to_owned()),
            group_name: Set(group.to_owned()),
            role: Set(role),
            object_kind: Set(object_kind),
            object_id: Set(object_id),
            level: Set(level),
            created_at: Set(Utc::now()),
        }
        .insert(self.connection())
        .await
        .map_err(map_db_err)?;
        from_row(row)
    }

    /// Deletes the rule and takes back what it may have given to the
    /// accounts of its provider, whether another rule gives it too or not:
    /// their next sign-in (or LDAP check) gives back what their other rules
    /// do. A grant rule: their grants from the provider on its object at
    /// its level (a higher one came from another rule). An admin rule: the
    /// role, unless pinned by hand; if no other active administrator would
    /// be left, the oldest of them keeps it. `None` when there was no such
    /// rule. Reload the permissions afterwards.
    pub async fn delete_group_rule(&self, id: Uuid) -> Result<Option<RuleRemoval>> {
        let txn = self.begin_write().await?;
        let admins = locked_active_admins(&txn).await?;
        let Some(row) = group_rule::Entity::find_by_id(id)
            .one(&txn)
            .await
            .map_err(map_db_err)?
        else {
            return Ok(None);
        };
        let rule = from_row(row)?;
        group_rule::Entity::delete_by_id(id)
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        let mut removal = RuleRemoval::default();
        match rule.gives {
            RuleGives::Grant(object, level) => {
                removal.grants = grant::Entity::delete_many()
                    .filter(grant::Column::SubjectKind.eq(SubjectKind::User.as_str()))
                    .filter(grant::Column::Origin.eq(rule.provider.as_str()))
                    .filter(grant::Column::ObjectKind.eq(object.kind().as_str()))
                    .filter(grant::Column::ObjectId.eq(object.id()))
                    .filter(grant::Column::Level.eq(level.as_str()))
                    .exec(&txn)
                    .await
                    .map_err(map_db_err)?
                    .rows_affected;
            }
            RuleGives::Admin => {
                let mut granted = user::Entity::find()
                    .filter(user::Column::Provider.eq(rule.provider.as_str()))
                    .filter(user::Column::Role.eq(Role::Admin.as_str()))
                    .filter(user::Column::RolePinned.eq(false))
                    .order_by_asc(user::Column::CreatedAt)
                    .all(&txn)
                    .await
                    .map_err(map_db_err)?;
                if admins.iter().all(|a| granted.iter().any(|u| u.id == *a))
                    && let Some(at) = granted.iter().position(|u| admins.contains(&u.id))
                {
                    removal.kept = Some(granted.remove(at).username);
                }
                let now = Utc::now();
                for row in granted {
                    removal.demoted.push(row.username.clone());
                    let mut active: user::ActiveModel = row.into();
                    active.role = Set(Role::User.as_str().to_owned());
                    active.updated_at = Set(now);
                    active.update(&txn).await.map_err(map_db_err)?;
                }
            }
        }
        txn.commit().await.map_err(map_db_err)?;
        Ok(Some(removal))
    }

    /// At a sign-in through `provider`: the role from its rules (unless
    /// pinned by hand, or the last active administrator would lose it),
    /// and its grants replaced by those of the rules.
    /// Grants given by hand stay. Reload the permissions afterwards.
    pub async fn apply_provider_access(
        &self,
        user_id: Uuid,
        provider: &str,
        access: &ProviderAccess,
    ) -> Result<User> {
        let txn = self.begin_write().await?;
        let admins = locked_active_admins(&txn).await?;
        let row = user::Entity::find_by_id(user_id)
            .one(&txn)
            .await
            .map_err(map_db_err)?
            .ok_or(PersistenceError::NotFound)?;
        let last_admin = admins == [user_id];
        let row = if row.role_pinned || row.role == access.role.as_str() || last_admin {
            row
        } else {
            let mut active: user::ActiveModel = row.into();
            active.role = Set(access.role.as_str().to_owned());
            active.updated_at = Set(Utc::now());
            active.update(&txn).await.map_err(map_db_err)?
        };
        let subject = SubjectKind::User.as_str();
        grant::Entity::delete_many()
            .filter(grant::Column::SubjectKind.eq(subject))
            .filter(grant::Column::SubjectId.eq(user_id))
            .filter(grant::Column::Origin.eq(provider))
            .exec(&txn)
            .await
            .map_err(map_db_err)?;
        let now = Utc::now();
        for (object, level) in &access.grants {
            grant::ActiveModel {
                id: Set(Uuid::now_v7()),
                subject_kind: Set(subject.to_owned()),
                subject_id: Set(user_id),
                object_kind: Set(object.kind().as_str().to_owned()),
                object_id: Set(object.id()),
                level: Set(level.as_str().to_owned()),
                created_by: Set(None),
                origin: Set(provider.to_owned()),
                created_at: Set(now),
            }
            .insert(&txn)
            .await
            .map_err(map_db_err)?;
        }
        txn.commit().await.map_err(map_db_err)?;
        user_from_row(row)
    }

    /// Every grant, with its origin (`local` or a provider).
    pub async fn list_grants_with_origin(&self) -> Result<Vec<(Grant, String)>> {
        grant::Entity::find()
            .all(self.connection())
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(|row| {
                Ok((
                    Grant {
                        subject: Subject::from_parts(
                            parse_enum(&row.subject_kind)?,
                            row.subject_id,
                        ),
                        object: Object::from_parts(parse_enum(&row.object_kind)?, row.object_id),
                        level: parse_enum(&row.level)?,
                    },
                    row.origin,
                ))
            })
            .collect()
    }
}
