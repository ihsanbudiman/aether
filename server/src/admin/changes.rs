use super::{Admin, Error, Payload, Result, audit, credentials, name, sessions};
use crate::credentials as shared_creds;
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use serde::Deserialize;
use serde_json::{Value, json};
use shared::Role;
use sqlx::{Acquire, PgConnection};
use std::collections::BTreeSet;
use uuid::Uuid;

pub(super) async fn state(State(admin): State<Admin>, headers: HeaderMap) -> Result<Json<Value>> {
    sessions::cookie(&headers).ok_or(Error::SESSION)?;
    let mut db = admin.pool.acquire().await?;
    let username = sessions::require_admin(&mut db, &headers).await?.username;
    let (email, display_name): (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT m.email, m.name FROM admin_account a
         LEFT JOIN members m ON m.id = a.member_id WHERE a.singleton",
    )
    .fetch_optional(&mut *db)
    .await?
    .unwrap_or((None, None));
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
               (SELECT id, name, archived, owner_id, default_role FROM workspaces ORDER BY name, id) w), '[]'),
           'members', COALESCE((SELECT json_agg(m) FROM
               (SELECT id, name, email, disabled, must_change_password, is_server_admin FROM members ORDER BY name, id) m), '[]'),
           'memberships', COALESCE((SELECT json_agg(a) FROM
               (SELECT member_id, workspace_id, role FROM memberships ORDER BY member_id, workspace_id) a), '[]'),
           'keys', COALESCE((SELECT json_agg(k) FROM
               (SELECT id, member_id, kind, label, created_at, expires_at, revoked, last_used_at FROM api_keys ORDER BY expires_at DESC NULLS FIRST, id) k), '[]'),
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
                "email": email.unwrap_or_default(),
                "display_name": display_name.unwrap_or_default(),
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

fn role_text(role: Role) -> &'static str {
    match role {
        Role::Viewer => "viewer",
        Role::Editor => "editor",
    }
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
    default_role: Option<Role>,
}

impl Change for Workspace {
    const ACTION: &'static str = "workspace";

    async fn apply(self, db: &mut PgConnection, actor: &str) -> Result<Value> {
        let name = name(&self.name)?;
        if let Some(id) = self.id {
            let (old_name, old_archived, old_default_role): (String, bool, String) =
                sqlx::query_as(
                    "SELECT name, archived, default_role FROM workspaces WHERE id = $1 FOR UPDATE",
                )
                .bind(&id)
                .fetch_optional(&mut *db)
                .await?
                .ok_or(Error::NOT_FOUND)?;
            let archived = self.archived.unwrap_or(old_archived);
            let default_role = match self.default_role {
                Some(role) => role_text(role).to_owned(),
                None => old_default_role.clone(),
            };
            sqlx::query(
                "UPDATE workspaces SET name = $2, archived = $3, default_role = $4 WHERE id = $1",
            )
            .bind(&id)
            .bind(name)
            .bind(archived)
            .bind(&default_role)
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
            if default_role != old_default_role {
                audit(db, actor, "workspace.default_role", &id, "ok").await?;
            }
            Ok(json!({ "id": id }))
        } else {
            let id = Uuid::new_v4().to_string();
            let owner_id: Option<String> =
                sqlx::query_scalar("SELECT member_id FROM admin_account WHERE singleton")
                    .fetch_optional(&mut *db)
                    .await?
                    .flatten();
            let default_role = self.default_role.unwrap_or(Role::Viewer);
            sqlx::query(
                "INSERT INTO workspaces (id, name, archived, owner_id, default_role)
                 VALUES ($1, $2, $3, $4, $5)",
            )
            .bind(&id)
            .bind(name)
            .bind(self.archived.unwrap_or(false))
            .bind(owner_id)
            .bind(role_text(default_role))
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
    name: Option<String>,
    email: Option<String>,
    password: Option<String>,
    must_change_password: Option<bool>,
    disabled: Option<bool>,
}

pub(super) async fn save_member(
    State(admin): State<Admin>,
    headers: HeaderMap,
    body: Payload<Member>,
) -> Result<Json<Value>> {
    let Json(Member {
        id,
        name: display_name,
        email,
        password,
        must_change_password,
        disabled,
    }) = body?;
    let creating = id.is_none();
    let email = match email.as_deref() {
        Some(raw) => Some(
            shared_creds::normalize_email(raw)
                .ok_or_else(|| Error::new(StatusCode::BAD_REQUEST, "Use a valid email address."))?,
        ),
        None => None,
    };
    if creating && email.is_none() {
        return Err(Error::new(StatusCode::BAD_REQUEST, "Email is required."));
    }
    let display_name = match display_name.as_deref() {
        Some(raw) => Some(name(raw)?.to_owned()),
        None => None,
    };
    if let Some(ref password) = password
        && !shared_creds::valid_password(password)
    {
        return Err(Error::new(
            StatusCode::BAD_REQUEST,
            "Password must be between 8 and 256 characters.",
        ));
    }
    sessions::check_admin(&admin, &headers).await?;
    let password_hash = match password {
        Some(password) => Some(credentials::hash_password(password).await?),
        None => None,
    };
    let (mut tx, actor) = sessions::authorize_change(&admin, &headers).await?;
    let mut savepoint = tx.begin().await?;
    let result = apply_member(
        MemberUpdate {
            id,
            display_name,
            email,
            password_hash,
            must_change_password,
            disabled,
        },
        &mut savepoint,
        &actor,
    )
    .await;
    if result.is_ok() {
        savepoint.commit().await?;
    } else {
        savepoint.rollback().await?;
        audit(&mut tx, &actor, "member", "admin", "failed").await?;
    }
    tx.commit().await?;
    result.map(Json)
}

struct MemberUpdate {
    id: Option<String>,
    display_name: Option<String>,
    email: Option<String>,
    password_hash: Option<String>,
    must_change_password: Option<bool>,
    disabled: Option<bool>,
}

fn reject_server_admin_credential_change(
    is_server_admin: bool,
    password_changed: bool,
    email_changed: bool,
) -> Result<()> {
    if is_server_admin && (password_changed || email_changed) {
        return Err(Error::new(
            StatusCode::CONFLICT,
            "Change the server administrator's email or password in Configuration → admin account.",
        ));
    }
    Ok(())
}

async fn apply_member(update: MemberUpdate, db: &mut PgConnection, actor: &str) -> Result<Value> {
    let MemberUpdate {
        id,
        display_name,
        email,
        password_hash,
        must_change_password,
        disabled,
    } = update;
    if let Some(id) = id {
        let (old_name, old_email, old_disabled, is_server_admin, old_must_change): (
            String,
            Option<String>,
            bool,
            bool,
            bool,
        ) = sqlx::query_as(
            "SELECT name, email, disabled, is_server_admin, must_change_password
             FROM members WHERE id = $1 FOR UPDATE",
        )
        .bind(&id)
        .fetch_optional(&mut *db)
        .await?
        .ok_or(Error::NOT_FOUND)?;
        let next_name = display_name.unwrap_or(old_name.clone());
        let next_email = email.or(old_email.clone());
        reject_server_admin_credential_change(
            is_server_admin,
            password_hash.is_some(),
            next_email != old_email,
        )?;
        let next_disabled = disabled.unwrap_or(old_disabled);
        if next_disabled && is_server_admin {
            return Err(Error::new(
                StatusCode::CONFLICT,
                "The server administrator cannot be disabled.",
            ));
        }
        let next_must_change = if password_hash.is_some() {
            must_change_password.unwrap_or(true)
        } else {
            must_change_password.unwrap_or(old_must_change)
        };
        if let Some(email) = &next_email {
            let duplicate: Option<String> = sqlx::query_scalar(
                "SELECT id FROM members WHERE lower(email) = lower($1) AND id <> $2",
            )
            .bind(email)
            .bind(&id)
            .fetch_optional(&mut *db)
            .await?;
            if duplicate.is_some() {
                return Err(Error::new(
                    StatusCode::CONFLICT,
                    "A member with this email already exists.",
                ));
            }
        }
        sqlx::query(
            "UPDATE members
             SET name = $2, email = $3, disabled = $4, must_change_password = $5,
                 password_hash = COALESCE($6, password_hash)
             WHERE id = $1",
        )
        .bind(&id)
        .bind(&next_name)
        .bind(&next_email)
        .bind(next_disabled)
        .bind(next_must_change)
        .bind(&password_hash)
        .execute(&mut *db)
        .await?;
        if old_name != next_name {
            audit(db, actor, "member.rename", &id, "ok").await?;
        }
        if old_email != next_email {
            audit(db, actor, "member.email", &id, "ok").await?;
        }
        if next_disabled != old_disabled {
            let action = if next_disabled {
                "member.disable"
            } else {
                "member.enable"
            };
            audit(db, actor, action, &id, "ok").await?;
        }
        if password_hash.is_some() {
            audit(db, actor, "member.reset_password", &id, "ok").await?;
            sqlx::query("DELETE FROM admin_sessions WHERE authenticated AND member_id = $1")
                .bind(&id)
                .execute(&mut *db)
                .await?;
            let revoked = sqlx::query_scalar::<_, String>(
                "UPDATE api_keys SET revoked = true
                 WHERE member_id = $1 AND kind = 'session' AND NOT revoked RETURNING id",
            )
            .bind(&id)
            .fetch_all(&mut *db)
            .await?;
            for key_id in revoked {
                audit(db, actor, "key.revoke", &format!("{id} {key_id}"), "ok").await?;
            }
        }
        if next_disabled {
            sqlx::query("DELETE FROM admin_sessions WHERE authenticated AND member_id = $1")
                .bind(&id)
                .execute(&mut *db)
                .await?;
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
        let email =
            email.ok_or_else(|| Error::new(StatusCode::BAD_REQUEST, "Email is required."))?;
        let next_name =
            display_name.unwrap_or_else(|| shared_creds::default_name_from_email(&email));
        let duplicate: Option<String> =
            sqlx::query_scalar("SELECT id FROM members WHERE lower(email) = lower($1)")
                .bind(&email)
                .fetch_optional(&mut *db)
                .await?;
        if duplicate.is_some() {
            return Err(Error::new(
                StatusCode::CONFLICT,
                "A member with this email already exists.",
            ));
        }
        let id = Uuid::new_v4().to_string();
        let next_disabled = disabled.unwrap_or(false);
        let next_must_change = if password_hash.is_some() {
            must_change_password.unwrap_or(true)
        } else {
            must_change_password.unwrap_or(false)
        };
        sqlx::query(
            "INSERT INTO members
                (id, name, email, password_hash, disabled, must_change_password, is_server_admin)
             VALUES ($1, $2, $3, $4, $5, $6, false)",
        )
        .bind(&id)
        .bind(&next_name)
        .bind(&email)
        .bind(&password_hash)
        .bind(next_disabled)
        .bind(next_must_change)
        .execute(&mut *db)
        .await?;
        audit(db, actor, "member.create", &id, "ok").await?;
        Ok(json!({ "id": id }))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BulkUser {
    email: String,
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BulkMembers {
    users: Vec<BulkUser>,
    initial_password: String,
    must_change_password: Option<bool>,
}

pub(super) async fn bulk_members(
    State(admin): State<Admin>,
    headers: HeaderMap,
    body: Payload<BulkMembers>,
) -> Result<Json<Value>> {
    let Json(req) = body?;
    if req.users.is_empty() || req.users.len() > 50 {
        return Err(Error::new(
            StatusCode::BAD_REQUEST,
            "Provide between 1 and 50 users.",
        ));
    }
    if !shared_creds::valid_password(&req.initial_password) {
        return Err(Error::new(
            StatusCode::BAD_REQUEST,
            "Password must be between 8 and 256 characters.",
        ));
    }
    let mut seen = BTreeSet::new();
    let mut prepared = Vec::with_capacity(req.users.len());
    for user in req.users {
        let email = shared_creds::normalize_email(&user.email)
            .ok_or_else(|| Error::new(StatusCode::BAD_REQUEST, "Use a valid email address."))?;
        if !seen.insert(email.clone()) {
            return Err(Error::new(
                StatusCode::BAD_REQUEST,
                "Duplicate email in request.",
            ));
        }
        let name = match user.name.as_deref() {
            Some(raw) => shared_creds::normalize_name(raw).ok_or_else(|| {
                Error::new(
                    StatusCode::BAD_REQUEST,
                    "Use a name with 1 to 128 characters.",
                )
            })?,
            None => shared_creds::default_name_from_email(&email),
        };
        prepared.push((email, name));
    }
    let must_change = req.must_change_password.unwrap_or(true);
    sessions::check_admin(&admin, &headers).await?;
    let mut hashes = Vec::with_capacity(prepared.len());
    for _ in &prepared {
        hashes.push(credentials::hash_password(req.initial_password.clone()).await?);
    }
    let (mut tx, actor) = sessions::authorize_change(&admin, &headers).await?;
    let emails: Vec<String> = prepared.iter().map(|(email, _)| email.clone()).collect();
    let existing: Vec<String> =
        sqlx::query_scalar("SELECT lower(email) FROM members WHERE lower(email) = ANY($1)")
            .bind(&emails)
            .fetch_all(&mut *tx)
            .await?;
    let existing: BTreeSet<String> = existing.into_iter().collect();
    let mut created = Vec::new();
    let mut skipped = Vec::new();
    for ((email, name), hash) in prepared.into_iter().zip(hashes) {
        if existing.contains(&email) {
            skipped.push(email);
            continue;
        }
        let id = Uuid::new_v4().to_string();
        let inserted: Option<String> = sqlx::query_scalar(
            "INSERT INTO members
                (id, name, email, password_hash, disabled, must_change_password, is_server_admin)
             VALUES ($1, $2, $3, $4, false, $5, false)
             ON CONFLICT DO NOTHING
             RETURNING id",
        )
        .bind(&id)
        .bind(&name)
        .bind(&email)
        .bind(&hash)
        .bind(must_change)
        .fetch_optional(&mut *tx)
        .await?;
        match inserted {
            Some(_) => {
                audit(&mut tx, &actor, "member.create", &id, "ok").await?;
                created.push(json!({ "id": id, "email": email, "name": name }));
            }
            None => skipped.push(email),
        }
    }
    audit(
        &mut tx,
        &actor,
        "member.bulk_create",
        &format!("created={} skipped={}", created.len(), skipped.len()),
        "ok",
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ "created": created, "skipped": skipped })))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum AdminRole {
    Default,
    Viewer,
    Editor,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AccessEntry {
    member_id: String,
    workspace_id: String,
    // Require an explicit null to remove access. A missing role is malformed.
    #[serde(deserialize_with = "Option::deserialize")]
    role: Option<AdminRole>,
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

async fn reject_protected_target(
    db: &mut PgConnection,
    member_id: &str,
    workspace_id: &str,
) -> Result<()> {
    let protected: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM members WHERE id = $1 AND is_server_admin)
             OR EXISTS(SELECT 1 FROM workspaces WHERE id = $2 AND owner_id = $1)",
    )
    .bind(member_id)
    .bind(workspace_id)
    .fetch_one(&mut *db)
    .await?;
    if protected {
        return Err(Error::new(
            StatusCode::CONFLICT,
            "The collection owner and server administrator always have access.",
        ));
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
    match entry.role {
        Some(AdminRole::Default) => {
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
            reject_protected_target(db, &entry.member_id, &entry.workspace_id).await?;
            let existing: Option<Option<String>> = sqlx::query_scalar(
                "SELECT role FROM memberships WHERE member_id = $1 AND workspace_id = $2 FOR UPDATE",
            )
            .bind(&entry.member_id)
            .bind(&entry.workspace_id)
            .fetch_optional(&mut *db)
            .await?;
            if matches!(existing, Some(None)) {
                return Ok(());
            }
            sqlx::query(
                "INSERT INTO memberships (member_id, workspace_id, role) VALUES ($1, $2, NULL)
                 ON CONFLICT (member_id, workspace_id) DO UPDATE SET role = NULL",
            )
            .bind(&entry.member_id)
            .bind(&entry.workspace_id)
            .execute(&mut *db)
            .await?;
            audit(db, actor, "access.default", &target, "ok").await?;
        }
        Some(role @ (AdminRole::Viewer | AdminRole::Editor)) => {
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
            reject_protected_target(db, &entry.member_id, &entry.workspace_id).await?;
            let (role_str, action) = match role {
                AdminRole::Viewer => ("viewer", "access.viewer"),
                AdminRole::Editor => ("editor", "access.editor"),
                AdminRole::Default => unreachable!(),
            };
            let existing: Option<Option<String>> = sqlx::query_scalar(
                "SELECT role FROM memberships WHERE member_id = $1 AND workspace_id = $2 FOR UPDATE",
            )
            .bind(&entry.member_id)
            .bind(&entry.workspace_id)
            .fetch_optional(&mut *db)
            .await?;
            if matches!(existing, Some(Some(ref current)) if current == role_str) {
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
        }
        None => {
            reject_protected_target(db, &entry.member_id, &entry.workspace_id).await?;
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
             WHERE member_id = $1 AND kind = 'api_key' AND NOT revoked
               AND (expires_at IS NULL OR expires_at > $2) FOR UPDATE",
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
            "INSERT INTO api_keys (id, member_id, verifier, expires_at, created_at)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(&id)
        .bind(self.member_id)
        .bind(credentials::sha256(&key))
        .bind(expires)
        .bind(at)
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
    fn server_admin_credentials_cannot_be_changed_from_members() {
        assert!(reject_server_admin_credential_change(false, true, true).is_ok());
        assert!(reject_server_admin_credential_change(true, false, false).is_ok());
        assert!(reject_server_admin_credential_change(true, true, false).is_err());
        assert!(reject_server_admin_credential_change(true, false, true).is_err());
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
        input["role"] = json!("default");
        assert!(matches!(
            parse(&input).unwrap(),
            Access::Single(AccessEntry {
                role: Some(AdminRole::Default),
                ..
            })
        ));
        input["role"] = json!("viewer");
        assert!(matches!(
            parse(&input).unwrap(),
            Access::Single(AccessEntry {
                role: Some(AdminRole::Viewer),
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
