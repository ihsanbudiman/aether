use super::{Admin, Error, Payload, Result, audit, credentials, name, sessions};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use serde::Deserialize;
use serde_json::{Value, json};
use shared::Role;
use sqlx::{Acquire, PgConnection};
use uuid::Uuid;

pub(super) async fn state(State(admin): State<Admin>, headers: HeaderMap) -> Result<Json<Value>> {
    sessions::cookie(&headers).ok_or(Error::SESSION)?;
    let mut db = admin.pool.acquire().await?;
    let username = sessions::require_admin(&mut db, &headers).await?;
    let (two_factor_enabled, recovery_remaining): (bool, i32) = sqlx::query_as(
        "SELECT totp_secret IS NOT NULL, cardinality(recovery_hashes)
         FROM admin_account WHERE singleton",
    )
    .fetch_one(&mut *db)
    .await?;
    // One snapshot, with an explicit projection so key verifiers never enter JSON.
    let mut view = sqlx::query_scalar::<_, Value>(
        "SELECT json_build_object(
           'workspaces', COALESCE((SELECT json_agg(w) FROM
               (SELECT id, name, archived FROM workspaces ORDER BY name, id) w), '[]'),
           'members', COALESCE((SELECT json_agg(m) FROM
               (SELECT id, name, disabled FROM members ORDER BY name, id) m), '[]'),
           'memberships', COALESCE((SELECT json_agg(a) FROM
               (SELECT member_id, workspace_id, role FROM memberships ORDER BY member_id, workspace_id) a), '[]'),
           'keys', COALESCE((SELECT json_agg(k) FROM
               (SELECT id, member_id, expires_at, revoked, last_used_at FROM api_keys ORDER BY expires_at DESC NULLS FIRST, id) k), '[]'),
           'activity', COALESCE((SELECT json_agg(e) FROM
               (SELECT at, actor, action, target, result FROM activity ORDER BY at DESC LIMIT 500) e), '[]')
        )",
    )
    .fetch_one(&mut *db)
    .await?;
    let info = admin.info_snapshot();
    if let Some(obj) = view.as_object_mut() {
        obj.insert(
            "server".into(),
            json!({
                "name": info.name,
                "instance_id": info.instance_id,
                "public_url": admin.effective_url(&headers),
                "api_version": info.versions.first().copied().unwrap_or(1),
                "two_factor_enabled": two_factor_enabled,
                "recovery_codes_remaining": recovery_remaining,
                "username": username,
            }),
        );
    }
    Ok(Json(view))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    server_name: String,
}

pub(super) async fn update_settings(
    State(admin): State<Admin>,
    headers: HeaderMap,
    body: Payload<Settings>,
) -> Result<Json<Value>> {
    let Json(Settings { server_name }) = body?;
    let server_name = name(&server_name)?.to_owned();
    let (mut tx, actor) = sessions::authorize_change(&admin, &headers).await?;
    sqlx::query("UPDATE server_identity SET name = $1 WHERE singleton")
        .bind(&server_name)
        .execute(&mut *tx)
        .await?;
    audit(&mut tx, &actor, "server.settings", "server", "ok").await?;
    tx.commit().await?;
    admin.set_server_name(server_name.clone());
    Ok(Json(json!({ "server_name": server_name })))
}

pub(super) trait Change {
    const ACTION: &'static str;
    async fn apply(self, db: &mut PgConnection, actor: &str) -> Result<Value>;
}

pub(super) async fn manage<T: Change>(
    State(admin): State<Admin>,
    headers: HeaderMap,
    body: Payload<T>,
) -> Result<Json<Value>> {
    let Json(change) = body?;
    let (mut tx, actor) = sessions::authorize_change(&admin, &headers).await?;
    let mut savepoint = tx.begin().await?;
    let result = change.apply(&mut savepoint, &actor).await;
    if result.is_ok() {
        savepoint.commit().await?;
    } else {
        savepoint.rollback().await?;
        audit(&mut tx, &actor, T::ACTION, "admin", "failed").await?;
    }
    tx.commit().await?;
    result.map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Workspace {
    id: Option<String>,
    name: String,
    archived: Option<bool>,
}

impl Change for Workspace {
    const ACTION: &'static str = "workspace";

    async fn apply(self, db: &mut PgConnection, actor: &str) -> Result<Value> {
        let name = name(&self.name)?;
        if let Some(id) = self.id {
            let (old_name, old_archived): (String, bool) =
                sqlx::query_as("SELECT name, archived FROM workspaces WHERE id = $1 FOR UPDATE")
                    .bind(&id)
                    .fetch_optional(&mut *db)
                    .await?
                    .ok_or(Error::NOT_FOUND)?;
            let archived = self.archived.unwrap_or(old_archived);
            sqlx::query("UPDATE workspaces SET name = $2, archived = $3 WHERE id = $1")
                .bind(&id)
                .bind(name)
                .bind(archived)
                .execute(&mut *db)
                .await?;
            if old_name != name {
                audit(db, actor, "workspace.rename", &id, "ok").await?;
            }
            if archived != old_archived {
                let action = if archived {
                    "workspace.archive"
                } else {
                    "workspace.restore"
                };
                audit(db, actor, action, &id, "ok").await?;
            }
            Ok(json!({ "id": id }))
        } else {
            let id = Uuid::new_v4().to_string();
            sqlx::query("INSERT INTO workspaces (id, name, archived) VALUES ($1, $2, $3)")
                .bind(&id)
                .bind(name)
                .bind(self.archived.unwrap_or(false))
                .execute(&mut *db)
                .await?;
            audit(db, actor, "workspace.create", &id, "ok").await?;
            Ok(json!({ "id": id }))
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Member {
    id: Option<String>,
    name: String,
    disabled: Option<bool>,
}

impl Change for Member {
    const ACTION: &'static str = "member";

    async fn apply(self, db: &mut PgConnection, actor: &str) -> Result<Value> {
        let name = name(&self.name)?;
        if let Some(id) = self.id {
            let (old_name, old_disabled): (String, bool) =
                sqlx::query_as("SELECT name, disabled FROM members WHERE id = $1 FOR UPDATE")
                    .bind(&id)
                    .fetch_optional(&mut *db)
                    .await?
                    .ok_or(Error::NOT_FOUND)?;
            let disabled = self.disabled.unwrap_or(old_disabled);
            sqlx::query("UPDATE members SET name = $2, disabled = $3 WHERE id = $1")
                .bind(&id)
                .bind(name)
                .bind(disabled)
                .execute(&mut *db)
                .await?;
            if old_name != name {
                audit(db, actor, "member.rename", &id, "ok").await?;
            }
            if disabled != old_disabled {
                let action = if disabled {
                    "member.disable"
                } else {
                    "member.enable"
                };
                audit(db, actor, action, &id, "ok").await?;
            }
            if disabled {
                let revoked = sqlx::query_scalar::<_, String>(
                    "UPDATE api_keys SET revoked = true WHERE member_id = $1 AND NOT revoked RETURNING id",
                )
                .bind(&id)
                .fetch_all(&mut *db)
                .await?;
                for key_id in revoked {
                    audit(db, actor, "key.revoke", &format!("{id} {key_id}"), "ok").await?;
                }
            }
            Ok(json!({ "id": id }))
        } else {
            let id = Uuid::new_v4().to_string();
            sqlx::query("INSERT INTO members (id, name, disabled) VALUES ($1, $2, $3)")
                .bind(&id)
                .bind(name)
                .bind(self.disabled.unwrap_or(false))
                .execute(&mut *db)
                .await?;
            audit(db, actor, "member.create", &id, "ok").await?;
            Ok(json!({ "id": id }))
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AccessEntry {
    member_id: String,
    workspace_id: String,
    // Require an explicit null to remove access. A missing role is malformed.
    #[serde(deserialize_with = "Option::deserialize")]
    role: Option<Role>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Access {
    Single(AccessEntry),
    Batch(AccessBatch),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AccessBatch {
    updates: Vec<AccessEntry>,
}

async fn active_member(db: &mut PgConnection, member_id: &str) -> Result<()> {
    let disabled: bool =
        sqlx::query_scalar("SELECT disabled FROM members WHERE id = $1 FOR UPDATE")
            .bind(member_id)
            .fetch_optional(db)
            .await?
            .ok_or(Error::NOT_FOUND)?;
    if disabled {
        return Err(Error::new(StatusCode::CONFLICT, "This member is disabled."));
    }
    Ok(())
}

async fn apply_access_entry(
    entry: AccessEntry,
    db: &mut PgConnection,
    actor: &str,
    allow_missing_remove: bool,
) -> Result<()> {
    let target = format!("{} {}", entry.member_id, entry.workspace_id);
    if let Some(role) = entry.role {
        active_member(db, &entry.member_id).await?;
        let archived: bool =
            sqlx::query_scalar("SELECT archived FROM workspaces WHERE id = $1 FOR SHARE")
                .bind(&entry.workspace_id)
                .fetch_optional(&mut *db)
                .await?
                .ok_or(Error::NOT_FOUND)?;
        if archived {
            return Err(Error::new(
                StatusCode::CONFLICT,
                "This workspace is archived.",
            ));
        }
        let (role_str, action) = match role {
            Role::Viewer => ("viewer", "access.viewer"),
            Role::Editor => ("editor", "access.editor"),
        };
        let existing: Option<String> = sqlx::query_scalar(
            "SELECT role FROM memberships WHERE member_id = $1 AND workspace_id = $2 FOR UPDATE",
        )
        .bind(&entry.member_id)
        .bind(&entry.workspace_id)
        .fetch_optional(&mut *db)
        .await?;
        if existing.as_deref() == Some(role_str) {
            return Ok(());
        }
        sqlx::query(
            "INSERT INTO memberships (member_id, workspace_id, role) VALUES ($1, $2, $3)
             ON CONFLICT (member_id, workspace_id) DO UPDATE SET role = EXCLUDED.role",
        )
        .bind(&entry.member_id)
        .bind(&entry.workspace_id)
        .bind(role_str)
        .execute(&mut *db)
        .await?;
        audit(db, actor, action, &target, "ok").await?;
    } else {
        let deleted =
            sqlx::query("DELETE FROM memberships WHERE member_id = $1 AND workspace_id = $2")
                .bind(&entry.member_id)
                .bind(&entry.workspace_id)
                .execute(&mut *db)
                .await?;
        if deleted.rows_affected() == 0 {
            if allow_missing_remove {
                return Ok(());
            }
            return Err(Error::NOT_FOUND);
        }
        audit(db, actor, "access.remove", &target, "ok").await?;
    }
    Ok(())
}

impl Change for Access {
    const ACTION: &'static str = "access";

    async fn apply(self, db: &mut PgConnection, actor: &str) -> Result<Value> {
        match self {
            Access::Single(entry) => {
                apply_access_entry(entry, db, actor, false).await?;
            }
            Access::Batch(batch) => {
                if batch.updates.is_empty() || batch.updates.len() > 200 {
                    return Err(Error::new(
                        StatusCode::BAD_REQUEST,
                        "Provide between 1 and 200 access updates.",
                    ));
                }
                for entry in batch.updates {
                    apply_access_entry(entry, db, actor, true).await?;
                }
            }
        }
        Ok(json!({}))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Issue {
    member_id: String,
    days: Option<i64>,
}

fn expiry(at: i64, days: Option<i64>) -> Result<Option<i64>> {
    let Some(days) = days else {
        return Ok(None);
    };
    if !(1..=365).contains(&days) {
        return Err(Error::new(
            StatusCode::BAD_REQUEST,
            "Choose a key lifetime of 1 to 365 days, or leave empty for no expiry.",
        ));
    }
    Ok(Some(at + days * 86400))
}

fn replacement(active: &[(String, Option<i64>)], at: i64) -> Result<Option<(&str, i64)>> {
    match active {
        [] => Ok(None),
        [(id, expires)] => {
            let grace = at + 15 * 60;
            let deadline = expires.map_or(grace, |exp| exp.min(grace));
            Ok(Some((id, deadline)))
        }
        _ => Err(Error::new(
            StatusCode::CONFLICT,
            "Revoke one of the two active keys first.",
        )),
    }
}

impl Change for Issue {
    const ACTION: &'static str = "key.issue";

    async fn apply(self, db: &mut PgConnection, actor: &str) -> Result<Value> {
        active_member(db, &self.member_id).await?;
        // Desktop authentication checks expiry against the database clock.
        let at = sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint")
            .fetch_one(&mut *db)
            .await?;
        let expires = expiry(at, self.days)?;
        let active: Vec<(String, Option<i64>)> = sqlx::query_as(
            "SELECT id, expires_at FROM api_keys
             WHERE member_id = $1 AND NOT revoked AND (expires_at IS NULL OR expires_at > $2) FOR UPDATE",
        )
        .bind(&self.member_id)
        .bind(at)
        .fetch_all(&mut *db)
        .await?;
        let id = Uuid::new_v4().to_string();
        let key = format!("{id}.{}", credentials::token()?);
        let mut target = format!("{} {id}", self.member_id);
        let action = if let Some((old_id, deadline)) = replacement(&active, at)? {
            sqlx::query("UPDATE api_keys SET expires_at = $2 WHERE id = $1")
                .bind(old_id)
                .bind(deadline)
                .execute(&mut *db)
                .await?;
            target = format!("{target} replaces {old_id}");
            "key.replace"
        } else {
            "key.issue"
        };
        sqlx::query(
            "INSERT INTO api_keys (id, member_id, verifier, expires_at) VALUES ($1, $2, $3, $4)",
        )
        .bind(&id)
        .bind(self.member_id)
        .bind(credentials::sha256(&key))
        .bind(expires)
        .execute(&mut *db)
        .await?;
        audit(db, actor, action, &target, "ok").await?;
        Ok(json!({ "key": key, "id": id, "expires_at": expires }))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Revoke {
    id: String,
}

impl Change for Revoke {
    const ACTION: &'static str = "key.revoke";

    async fn apply(self, db: &mut PgConnection, actor: &str) -> Result<Value> {
        let member: String = sqlx::query_scalar(
            "UPDATE api_keys SET revoked = true WHERE id = $1 RETURNING member_id",
        )
        .bind(&self.id)
        .fetch_optional(&mut *db)
        .await?
        .ok_or(Error::NOT_FOUND)?;
        audit(
            db,
            actor,
            Self::ACTION,
            &format!("{member} {}", self.id),
            "ok",
        )
        .await?;
        Ok(json!({}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_does_not_extend_an_old_key_or_allow_three() {
        assert_eq!(replacement(&[], 100).unwrap(), None);
        for (expires, expected) in [(Some(500), 500), (Some(86400), 1000), (None, 1000)] {
            let old = [("old".into(), expires)];
            assert_eq!(replacement(&old, 100).unwrap(), Some(("old", expected)));
        }
        assert!(replacement(&[("old".into(), Some(999)), ("new".into(), None)], 100).is_err());
        assert_eq!(expiry(100, None).unwrap(), None);
        assert_eq!(expiry(100, Some(1)).unwrap(), Some(86500));
        assert_eq!(expiry(0, Some(365)).unwrap(), Some(31536000));
        for days in [-1, 0, 366, i64::MAX] {
            assert!(expiry(0, Some(days)).is_err());
        }
    }

    #[test]
    fn access_supports_single_and_batch_updates_and_rejects_unknown_fields() {
        let mut input = json!({"member_id":"m", "workspace_id":"w"});
        let parse = |input: &Value| serde_json::from_value::<Access>(input.clone());
        assert!(parse(&input).is_err());
        input["role"] = json!(null);
        assert!(matches!(
            parse(&input).unwrap(),
            Access::Single(AccessEntry { role: None, .. })
        ));
        input["role"] = json!("admin");
        assert!(parse(&input).is_err());
        input["role"] = json!("viewer");
        assert!(matches!(
            parse(&input).unwrap(),
            Access::Single(AccessEntry {
                role: Some(Role::Viewer),
                ..
            })
        ));
        input["disabled"] = json!(false);
        assert!(parse(&input).is_err());

        let batch = json!({
            "updates": [
                {"member_id": "m", "workspace_id": "w1", "role": "editor"},
                {"member_id": "m", "workspace_id": "w2", "role": null}
            ]
        });
        assert!(matches!(
            parse(&batch).unwrap(),
            Access::Batch(AccessBatch { updates }) if updates.len() == 2
        ));
    }
}
