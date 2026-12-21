//! Shared workspace/access/key domain logic used by both the desktop `/v1` API
//! and the browser member console. Authorization is defined once here.
use axum::http::StatusCode;
use shared::{
    AccountKey, Assignment, CreateKeyRequest, CreateWorkspaceRequest, CreatedKey,
    InviteMemberRequest, Role, UpdateMemberRoleRequest, UpdateWorkspaceRequest, WorkspaceAccess,
    WorkspaceMember,
};
use sqlx::PgConnection;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{
    auth::{self, Actor},
    credentials,
};

#[derive(Debug)]
pub(crate) enum DomainError {
    BadInput(&'static str),
    PasswordChangeRequired,
    WorkspaceForbidden,
    WorkspaceNotFound,
    InviteUserNotFound,
    MemberNotFound,
    ProtectedMember,
    AlreadyInvited,
    KeyLimitReached,
    KeyNotFound,
    Internal,
    Database(sqlx::Error),
}

impl From<sqlx::Error> for DomainError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

impl DomainError {
    pub(crate) fn into_api(self) -> crate::api::Error {
        type ApiError = crate::api::Error;
        match self {
            Self::BadInput(_) => ApiError::new(StatusCode::BAD_REQUEST),
            Self::PasswordChangeRequired | Self::WorkspaceForbidden => {
                ApiError::new(StatusCode::FORBIDDEN)
            }
            Self::WorkspaceNotFound
            | Self::InviteUserNotFound
            | Self::MemberNotFound
            | Self::KeyNotFound => ApiError::new(StatusCode::NOT_FOUND),
            Self::ProtectedMember | Self::AlreadyInvited | Self::KeyLimitReached => {
                ApiError::new(StatusCode::CONFLICT)
            }
            Self::Internal | Self::Database(_) => ApiError::INTERNAL,
        }
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock before epoch")
        .as_secs() as i64
}

async fn audit(
    db: &mut PgConnection,
    actor: &str,
    action: &str,
    target: &str,
    result: &str,
) -> Result<(), DomainError> {
    sqlx::query(
        "INSERT INTO activity (at, actor, action, target, result) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(now())
    .bind(actor)
    .bind(action)
    .bind(target)
    .bind(result)
    .execute(db)
    .await?;
    Ok(())
}

fn access_error(error: crate::api::Error) -> DomainError {
    match error.status {
        StatusCode::FORBIDDEN => DomainError::WorkspaceForbidden,
        StatusCode::NOT_FOUND => DomainError::WorkspaceNotFound,
        StatusCode::BAD_REQUEST => DomainError::BadInput("Invalid request."),
        _ => DomainError::Internal,
    }
}

fn require_password_current(actor: Actor<'_>) -> Result<(), DomainError> {
    if actor.must_change_password {
        Err(DomainError::PasswordChangeRequired)
    } else {
        Ok(())
    }
}

fn role_text(role: Role) -> &'static str {
    match role {
        Role::Viewer => "viewer",
        Role::Editor => "editor",
    }
}

fn role_from_option(role: Option<Role>, default_role: Role) -> Role {
    role.unwrap_or(default_role)
}

pub(crate) async fn list_member_workspaces(
    db: &mut PgConnection,
    actor: Actor<'_>,
) -> Result<Vec<Assignment>, DomainError> {
    let rows = sqlx::query_as::<
        _,
        (
            String,
            String,
            Option<String>,
            String,
            i64,
            Option<String>,
            bool,
        ),
    >(
        "SELECT w.id, w.name, w.owner_id, w.default_role, w.revision, a.role,
                (a.member_id IS NOT NULL) AS invited
         FROM workspaces w
         LEFT JOIN memberships a ON a.workspace_id = w.id AND a.member_id = $1
         WHERE NOT w.archived AND ($2 OR w.owner_id = $1 OR a.member_id IS NOT NULL)
         ORDER BY w.name, w.id",
    )
    .bind(actor.member_id)
    .bind(actor.is_server_admin)
    .fetch_all(&mut *db)
    .await?;
    let mut workspaces = Vec::with_capacity(rows.len());
    for (id, name, owner_id, default_role, revision, role_override, invited) in rows {
        let is_admin = actor.is_server_admin || owner_id.as_deref() == Some(actor.member_id);
        let role = auth::resolve_workspace_access(
            actor.is_server_admin,
            actor.member_id,
            owner_id.as_deref(),
            &default_role,
            invited,
            role_override.as_deref(),
            false,
        )
        .map_err(access_error)?;
        workspaces.push(Assignment {
            id,
            name,
            role,
            revision: revision as u64,
            default_role: auth::role(&default_role).map_err(access_error)?,
            is_admin,
            owner_id,
        });
    }
    Ok(workspaces)
}

pub(crate) async fn create_member_workspace(
    db: &mut PgConnection,
    actor: Actor<'_>,
    req: CreateWorkspaceRequest,
) -> Result<Assignment, DomainError> {
    require_password_current(actor)?;
    let name = credentials::normalize_name(&req.name).ok_or(DomainError::BadInput(
        "Use a workspace name with 1 to 128 characters.",
    ))?;
    let id = uuid::Uuid::new_v4().to_string();
    let role_text = role_text(req.default_role);
    sqlx::query(
        "INSERT INTO workspaces (id, name, archived, owner_id, default_role)
         VALUES ($1, $2, false, $3, $4)",
    )
    .bind(&id)
    .bind(&name)
    .bind(actor.member_id)
    .bind(role_text)
    .execute(&mut *db)
    .await?;
    audit(db, actor.member_id, "workspace.create", &id, "ok").await?;
    Ok(Assignment {
        id,
        name,
        role: Role::Editor,
        revision: 0,
        default_role: req.default_role,
        is_admin: true,
        owner_id: Some(actor.member_id.to_owned()),
    })
}

pub(crate) async fn update_member_workspace(
    db: &mut PgConnection,
    actor: Actor<'_>,
    workspace_id: &str,
    req: UpdateWorkspaceRequest,
) -> Result<Assignment, DomainError> {
    let admin = auth::require_workspace_admin(&mut *db, actor, workspace_id)
        .await
        .map_err(access_error)?;
    if req.name.is_none() && req.default_role.is_none() {
        return Err(DomainError::BadInput(
            "Provide a new name or default access.",
        ));
    }
    let new_name = match req.name.as_deref() {
        Some(raw) => Some(
            credentials::normalize_name(raw).ok_or(DomainError::BadInput(
                "Use a workspace name with 1 to 128 characters.",
            ))?,
        ),
        None => None,
    };
    let mut name = admin.name;
    let mut default_role = auth::role(&admin.default_role).map_err(access_error)?;
    if let Some(next) = new_name
        && next != name
    {
        sqlx::query("UPDATE workspaces SET name = $2 WHERE id = $1")
            .bind(workspace_id)
            .bind(&next)
            .execute(&mut *db)
            .await?;
        audit(db, actor.member_id, "workspace.rename", workspace_id, "ok").await?;
        name = next;
    }
    if let Some(next) = req.default_role
        && next != default_role
    {
        sqlx::query("UPDATE workspaces SET default_role = $2 WHERE id = $1")
            .bind(workspace_id)
            .bind(role_text(next))
            .execute(&mut *db)
            .await?;
        audit(
            db,
            actor.member_id,
            "workspace.default_role",
            workspace_id,
            "ok",
        )
        .await?;
        default_role = next;
    }
    Ok(Assignment {
        id: workspace_id.to_owned(),
        name,
        role: Role::Editor,
        revision: admin.revision as u64,
        default_role,
        is_admin: true,
        owner_id: admin.owner_id,
    })
}

pub(crate) async fn list_workspace_access(
    db: &mut PgConnection,
    actor: Actor<'_>,
    workspace_id: &str,
) -> Result<WorkspaceAccess, DomainError> {
    let admin = auth::require_workspace_admin(&mut *db, actor, workspace_id)
        .await
        .map_err(access_error)?;
    let default_role = auth::role(&admin.default_role).map_err(access_error)?;
    let rows = sqlx::query_as::<_, (String, String, Option<String>, bool, bool, Option<String>)>(
        "SELECT m.id, m.name, m.email, m.is_server_admin,
                (m.id = w.owner_id) AS is_owner, a.role
         FROM members m
         JOIN workspaces w ON w.id = $1
         LEFT JOIN memberships a ON a.member_id = m.id AND a.workspace_id = w.id
         WHERE (m.is_server_admin AND NOT m.disabled)
            OR m.id = w.owner_id
            OR (a.member_id IS NOT NULL AND NOT m.disabled)
         ORDER BY m.name, m.id",
    )
    .bind(workspace_id)
    .fetch_all(&mut *db)
    .await?;
    let mut members = Vec::with_capacity(rows.len());
    for (member_id, name, email, is_server_admin, is_owner, role_override) in rows {
        let override_role = match role_override.as_deref() {
            Some(text) => Some(auth::role(text).map_err(access_error)?),
            None => None,
        };
        let locked = is_owner || is_server_admin;
        let effective_role = if locked {
            Role::Editor
        } else {
            role_from_option(override_role, default_role)
        };
        members.push(WorkspaceMember {
            member_id,
            name,
            email: email.unwrap_or_default(),
            is_owner,
            is_server_admin,
            role_override: if locked { None } else { override_role },
            effective_role,
        });
    }
    Ok(WorkspaceAccess {
        workspace_id: workspace_id.to_owned(),
        default_role,
        owner_id: admin.owner_id,
        members,
    })
}

pub(crate) async fn invite_workspace_member(
    db: &mut PgConnection,
    actor: Actor<'_>,
    workspace_id: &str,
    req: InviteMemberRequest,
) -> Result<WorkspaceMember, DomainError> {
    let admin = auth::require_workspace_admin(&mut *db, actor, workspace_id)
        .await
        .map_err(access_error)?;
    let email = credentials::normalize_email(&req.email)
        .ok_or(DomainError::BadInput("Use a valid email address."))?;
    let target = sqlx::query_as::<_, (String, String, Option<String>, bool, bool)>(
        "SELECT id, name, email, is_server_admin, disabled
         FROM members WHERE lower(email) = lower($1) LIMIT 1",
    )
    .bind(&email)
    .fetch_optional(&mut *db)
    .await?;
    let Some((member_id, name, member_email, is_server_admin, disabled)) = target else {
        return Err(DomainError::InviteUserNotFound);
    };
    if disabled {
        return Err(DomainError::InviteUserNotFound);
    }
    if is_server_admin || admin.owner_id.as_deref() == Some(member_id.as_str()) {
        return Err(DomainError::ProtectedMember);
    }
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM memberships WHERE member_id = $1 AND workspace_id = $2)",
    )
    .bind(&member_id)
    .bind(workspace_id)
    .fetch_one(&mut *db)
    .await?;
    if exists {
        return Err(DomainError::AlreadyInvited);
    }
    let role = req.role;
    let role_str = role.map(role_text);
    sqlx::query("INSERT INTO memberships (member_id, workspace_id, role) VALUES ($1, $2, $3)")
        .bind(&member_id)
        .bind(workspace_id)
        .bind(role_str)
        .execute(&mut *db)
        .await?;
    let result = match role {
        None => "default",
        Some(Role::Viewer) => "viewer",
        Some(Role::Editor) => "editor",
    };
    audit(
        db,
        actor.member_id,
        "access.invite",
        &format!("{member_id} {workspace_id}"),
        result,
    )
    .await?;
    let default_role = auth::role(&admin.default_role).map_err(access_error)?;
    Ok(WorkspaceMember {
        member_id,
        name,
        email: member_email.unwrap_or_default(),
        is_owner: false,
        is_server_admin: false,
        role_override: role,
        effective_role: role_from_option(role, default_role),
    })
}

async fn target_member(
    db: &mut PgConnection,
    member_id: &str,
    owner_id: Option<&str>,
) -> Result<(String, String), DomainError> {
    if !crate::api::valid_id(member_id) {
        return Err(DomainError::MemberNotFound);
    }
    if owner_id == Some(member_id) {
        return Err(DomainError::ProtectedMember);
    }
    let row = sqlx::query_as::<_, (String, Option<String>, bool)>(
        "SELECT name, email, is_server_admin FROM members WHERE id = $1",
    )
    .bind(member_id)
    .fetch_optional(&mut *db)
    .await?;
    let Some((name, email, is_server_admin)) = row else {
        return Err(DomainError::MemberNotFound);
    };
    if is_server_admin {
        return Err(DomainError::ProtectedMember);
    }
    Ok((name, email.unwrap_or_default()))
}

pub(crate) async fn update_workspace_member_role(
    db: &mut PgConnection,
    actor: Actor<'_>,
    workspace_id: &str,
    member_id: &str,
    req: UpdateMemberRoleRequest,
) -> Result<WorkspaceMember, DomainError> {
    let admin = auth::require_workspace_admin(&mut *db, actor, workspace_id)
        .await
        .map_err(access_error)?;
    let (name, email) = target_member(&mut *db, member_id, admin.owner_id.as_deref()).await?;
    let role = req.role;
    let role_str = role.map(role_text);
    let updated =
        sqlx::query("UPDATE memberships SET role = $1 WHERE member_id = $2 AND workspace_id = $3")
            .bind(role_str)
            .bind(member_id)
            .bind(workspace_id)
            .execute(&mut *db)
            .await?;
    if updated.rows_affected() == 0 {
        return Err(DomainError::MemberNotFound);
    }
    let (action, result) = match role {
        None => ("access.default", "ok"),
        Some(Role::Viewer) => ("access.viewer", "ok"),
        Some(Role::Editor) => ("access.editor", "ok"),
    };
    audit(
        db,
        actor.member_id,
        action,
        &format!("{member_id} {workspace_id}"),
        result,
    )
    .await?;
    let default_role = auth::role(&admin.default_role).map_err(access_error)?;
    Ok(WorkspaceMember {
        member_id: member_id.to_owned(),
        name,
        email,
        is_owner: false,
        is_server_admin: false,
        role_override: role,
        effective_role: role_from_option(role, default_role),
    })
}

pub(crate) async fn remove_workspace_member(
    db: &mut PgConnection,
    actor: Actor<'_>,
    workspace_id: &str,
    member_id: &str,
) -> Result<(), DomainError> {
    let admin = auth::require_workspace_admin(&mut *db, actor, workspace_id)
        .await
        .map_err(access_error)?;
    let _ = target_member(&mut *db, member_id, admin.owner_id.as_deref()).await?;
    let deleted = sqlx::query("DELETE FROM memberships WHERE member_id = $1 AND workspace_id = $2")
        .bind(member_id)
        .bind(workspace_id)
        .execute(&mut *db)
        .await?;
    if deleted.rows_affected() == 0 {
        return Err(DomainError::MemberNotFound);
    }
    audit(
        db,
        actor.member_id,
        "access.remove",
        &format!("{member_id} {workspace_id}"),
        "ok",
    )
    .await?;
    Ok(())
}

pub(crate) async fn list_member_keys(
    db: &mut PgConnection,
    actor: Actor<'_>,
    current_key_id: Option<&str>,
) -> Result<Vec<AccountKey>, DomainError> {
    require_password_current(actor)?;
    let at = now();
    let rows = sqlx::query_as::<
        _,
        (
            String,
            Option<String>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            bool,
            String,
        ),
    >(
        "SELECT id, label, created_at, expires_at, last_used_at, revoked, kind
         FROM api_keys
         WHERE member_id = $1
           AND NOT (
             kind = 'session'
             AND (revoked OR (expires_at IS NOT NULL AND expires_at <= $2))
           )
         ORDER BY created_at DESC NULLS LAST, id DESC",
    )
    .bind(actor.member_id)
    .bind(at)
    .fetch_all(&mut *db)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, label, created_at, expires_at, last_used_at, revoked, kind)| AccountKey {
                current: current_key_id == Some(id.as_str()),
                id,
                label,
                created_at,
                expires_at,
                last_used_at,
                revoked,
                kind,
            },
        )
        .collect())
}

pub(crate) async fn create_member_key(
    db: &mut PgConnection,
    actor: Actor<'_>,
    req: CreateKeyRequest,
) -> Result<CreatedKey, DomainError> {
    require_password_current(actor)?;
    let label = match req.label {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else if trimmed.chars().count() > 128 || trimmed.chars().any(char::is_control) {
                return Err(DomainError::BadInput(
                    "Use a label with 1 to 128 characters.",
                ));
            } else {
                Some(trimmed.to_owned())
            }
        }
        None => None,
    };
    if let Some(days) = req.days
        && !(1..=365).contains(&days)
    {
        return Err(DomainError::BadInput(
            "Choose a key lifetime of 1 to 365 days, or leave empty for no expiry.",
        ));
    }
    // Serialize key creation per member; idempotent when the caller already locked the row.
    sqlx::query("SELECT id FROM members WHERE id = $1 FOR UPDATE")
        .bind(actor.member_id)
        .execute(&mut *db)
        .await?;
    let now =
        sqlx::query_scalar::<_, i64>("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint")
            .fetch_one(&mut *db)
            .await?;
    let expires_at = req.days.map(|days| now + days * 86400);
    let active: Vec<(String, Option<i64>)> = sqlx::query_as(
        "SELECT id, expires_at FROM api_keys
         WHERE member_id = $1 AND kind = 'api_key' AND NOT revoked
           AND (expires_at IS NULL OR expires_at > $2) FOR UPDATE",
    )
    .bind(actor.member_id)
    .bind(now)
    .fetch_all(&mut *db)
    .await?;
    if active.len() >= 2 {
        return Err(DomainError::KeyLimitReached);
    }
    let id = uuid::Uuid::new_v4().to_string();
    let token = format!(
        "{id}.{}",
        credentials::token().map_err(|_| DomainError::Internal)?
    );
    let mut target = format!("{} {id}", actor.member_id);
    if let Some((old_id, old_expires)) = active.first() {
        let grace = now + 15 * 60;
        let deadline = old_expires.map_or(grace, |expires| expires.min(grace));
        sqlx::query("UPDATE api_keys SET expires_at = $2 WHERE id = $1")
            .bind(old_id)
            .bind(deadline)
            .execute(&mut *db)
            .await?;
        target = format!("{target} replaces {old_id}");
    }
    sqlx::query(
        "INSERT INTO api_keys
            (id, member_id, verifier, expires_at, kind, label, created_at)
         VALUES ($1, $2, $3, $4, 'api_key', $5, $6)",
    )
    .bind(&id)
    .bind(actor.member_id)
    .bind(credentials::sha256(&token))
    .bind(expires_at)
    .bind(&label)
    .bind(now)
    .execute(&mut *db)
    .await?;
    audit(db, actor.member_id, "account.key_create", &target, "ok").await?;
    Ok(CreatedKey {
        key: token,
        id,
        label,
        expires_at,
        created_at: Some(now),
    })
}

pub(crate) async fn revoke_member_key(
    db: &mut PgConnection,
    actor: Actor<'_>,
    key_id: &str,
) -> Result<(), DomainError> {
    require_password_current(actor)?;
    if !crate::api::valid_id(key_id) {
        return Err(DomainError::KeyNotFound);
    }
    let revoked = sqlx::query(
        "UPDATE api_keys SET revoked = true WHERE id = $1 AND member_id = $2 RETURNING id",
    )
    .bind(key_id)
    .bind(actor.member_id)
    .fetch_optional(&mut *db)
    .await?;
    if revoked.is_none() {
        return Err(DomainError::KeyNotFound);
    }
    audit(
        db,
        actor.member_id,
        "account.key_revoke",
        &format!("{} {key_id}", actor.member_id),
        "ok",
    )
    .await?;
    Ok(())
}
