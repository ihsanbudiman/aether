//! Member console endpoints. Every workspace/access/key action delegates to the
//! same domain code paths used by the desktop `/v1` API.
use super::{Admin, Error, Payload, Result, sessions};
use crate::{
    credentials,
    domain::{self, DomainError},
};
use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use shared::{
    CreateKeyRequest, CreateWorkspaceRequest, InviteMemberRequest, UpdateMemberRoleRequest,
    UpdateWorkspaceRequest,
};

fn map_error(error: DomainError) -> Error {
    match error {
        DomainError::BadInput(message) => Error::new(StatusCode::BAD_REQUEST, message),
        DomainError::PasswordChangeRequired => Error::PASSWORD_CHANGE_REQUIRED,
        DomainError::WorkspaceForbidden => Error::new(
            StatusCode::FORBIDDEN,
            "Only the collection admin can manage this workspace.",
        ),
        DomainError::WorkspaceNotFound => Error::new(StatusCode::NOT_FOUND, "Workspace not found."),
        DomainError::InviteUserNotFound => Error::new(
            StatusCode::NOT_FOUND,
            "No user with that email. Ask your server admin to add them.",
        ),
        DomainError::MemberNotFound => Error::new(StatusCode::NOT_FOUND, "Member not found."),
        DomainError::ProtectedMember => Error::new(
            StatusCode::CONFLICT,
            "The collection owner and server administrator always have access.",
        ),
        DomainError::AlreadyInvited => Error::new(
            StatusCode::CONFLICT,
            "This user already has access to this workspace.",
        ),
        DomainError::KeyLimitReached => Error::new(
            StatusCode::CONFLICT,
            "You already have two active API keys. Revoke one first.",
        ),
        DomainError::KeyNotFound => Error::new(StatusCode::NOT_FOUND, "API key not found."),
        DomainError::Database(error) => Error::from(error),
        DomainError::Internal => Error::INTERNAL,
    }
}

pub(super) async fn state(State(admin): State<Admin>, headers: HeaderMap) -> Result<Json<Value>> {
    let mut tx = admin.pool.begin().await?;
    let session = sessions::require_active_session(&mut tx, &headers).await?;
    let actor = session.domain_actor();
    let workspaces = domain::list_member_workspaces(&mut tx, actor)
        .await
        .map_err(map_error)?;
    let keys = domain::list_member_keys(&mut tx, actor, None)
        .await
        .map_err(map_error)?;
    tx.commit().await?;
    let info = admin.info_snapshot();
    Ok(Json(json!({
        "server": {
            "name": info.name,
            "public_url": admin.effective_url(&headers),
            "api_version": info.versions.first().copied().unwrap_or(1),
        },
        "member": {
            "id": session.member_id,
            "name": session.name,
            "email": session.email.unwrap_or_default(),
            "is_server_admin": session.is_server_admin,
            "must_change_password": session.must_change_password,
        },
        "workspaces": workspaces,
        "keys": keys,
    })))
}

pub(super) async fn create_workspace(
    State(admin): State<Admin>,
    headers: HeaderMap,
    body: Payload<CreateWorkspaceRequest>,
) -> Result<Response> {
    let Json(req) = body?;
    if credentials::normalize_name(&req.name).is_none() {
        return Err(Error::new(
            StatusCode::BAD_REQUEST,
            "Use a workspace name with 1 to 128 characters.",
        ));
    }
    let mut tx = admin.pool.begin().await?;
    let session = sessions::require_active_session(&mut tx, &headers).await?;
    let actor = session.domain_actor();
    let assignment = domain::create_member_workspace(&mut tx, actor, req)
        .await
        .map_err(map_error)?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(assignment)).into_response())
}

pub(super) async fn update_workspace(
    State(admin): State<Admin>,
    headers: HeaderMap,
    Path(workspace): Path<String>,
    body: Payload<UpdateWorkspaceRequest>,
) -> Result<Json<shared::Assignment>> {
    let Json(req) = body?;
    let mut tx = admin.pool.begin().await?;
    let session = sessions::require_active_session(&mut tx, &headers).await?;
    let actor = session.domain_actor();
    let assignment = domain::update_member_workspace(&mut tx, actor, &workspace, req)
        .await
        .map_err(map_error)?;
    tx.commit().await?;
    Ok(Json(assignment))
}

pub(super) async fn list_access(
    State(admin): State<Admin>,
    headers: HeaderMap,
    Path(workspace): Path<String>,
) -> Result<Json<shared::WorkspaceAccess>> {
    let mut tx = admin.pool.begin().await?;
    let session = sessions::require_active_session(&mut tx, &headers).await?;
    let actor = session.domain_actor();
    let access = domain::list_workspace_access(&mut tx, actor, &workspace)
        .await
        .map_err(map_error)?;
    tx.commit().await?;
    Ok(Json(access))
}

pub(super) async fn invite_member(
    State(admin): State<Admin>,
    headers: HeaderMap,
    Path(workspace): Path<String>,
    body: Payload<InviteMemberRequest>,
) -> Result<Json<shared::WorkspaceMember>> {
    let Json(req) = body?;
    let mut tx = admin.pool.begin().await?;
    let session = sessions::require_active_session(&mut tx, &headers).await?;
    let actor = session.domain_actor();
    let member = domain::invite_workspace_member(&mut tx, actor, &workspace, req)
        .await
        .map_err(map_error)?;
    tx.commit().await?;
    Ok(Json(member))
}

pub(super) async fn update_member_role(
    State(admin): State<Admin>,
    headers: HeaderMap,
    Path((workspace, member_id)): Path<(String, String)>,
    body: Payload<UpdateMemberRoleRequest>,
) -> Result<Json<shared::WorkspaceMember>> {
    let Json(req) = body?;
    let mut tx = admin.pool.begin().await?;
    let session = sessions::require_active_session(&mut tx, &headers).await?;
    let actor = session.domain_actor();
    let member = domain::update_workspace_member_role(&mut tx, actor, &workspace, &member_id, req)
        .await
        .map_err(map_error)?;
    tx.commit().await?;
    Ok(Json(member))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Empty {}

pub(super) async fn remove_member(
    State(admin): State<Admin>,
    headers: HeaderMap,
    Path((workspace, member_id)): Path<(String, String)>,
    body: Payload<Empty>,
) -> Result<Json<Value>> {
    let Json(Empty {}) = body?;
    let mut tx = admin.pool.begin().await?;
    let session = sessions::require_active_session(&mut tx, &headers).await?;
    let actor = session.domain_actor();
    domain::remove_workspace_member(&mut tx, actor, &workspace, &member_id)
        .await
        .map_err(map_error)?;
    tx.commit().await?;
    Ok(Json(json!({})))
}

pub(super) async fn create_key(
    State(admin): State<Admin>,
    headers: HeaderMap,
    body: Payload<CreateKeyRequest>,
) -> Result<Response> {
    let Json(req) = body?;
    if let Some(raw) = &req.label {
        let trimmed = raw.trim();
        if !trimmed.is_empty()
            && (trimmed.chars().count() > 128 || trimmed.chars().any(char::is_control))
        {
            return Err(Error::new(
                StatusCode::BAD_REQUEST,
                "Use a label with 1 to 128 characters.",
            ));
        }
    }
    if let Some(days) = req.days
        && !(1..=365).contains(&days)
    {
        return Err(Error::new(
            StatusCode::BAD_REQUEST,
            "Choose a key lifetime of 1 to 365 days, or leave empty for no expiry.",
        ));
    }
    let mut tx = admin.pool.begin().await?;
    let session = sessions::require_active_session(&mut tx, &headers).await?;
    let actor = session.domain_actor();
    let created = domain::create_member_key(&mut tx, actor, req)
        .await
        .map_err(map_error)?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(created)).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RevokeKey {
    id: String,
}

pub(super) async fn revoke_key(
    State(admin): State<Admin>,
    headers: HeaderMap,
    body: Payload<RevokeKey>,
) -> Result<Json<Value>> {
    let Json(RevokeKey { id }) = body?;
    let mut tx = admin.pool.begin().await?;
    let session = sessions::require_active_session(&mut tx, &headers).await?;
    let actor = session.domain_actor();
    domain::revoke_member_key(&mut tx, actor, &id)
        .await
        .map_err(map_error)?;
    tx.commit().await?;
    Ok(Json(json!({})))
}
