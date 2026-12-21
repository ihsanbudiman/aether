use axum::{
    Json, Router,
    extract::{
        DefaultBodyLimit, Path, Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, patch, post},
};
use serde::{Deserialize, Serialize};
use shared::{
    AccountKey, Action, Assignment, AuthSession, ChangePasswordRequest, CreateKeyRequest,
    CreateWorkspaceRequest, Info, InviteMemberRequest, LoginRequest, Memberships, Mutation,
    Revision, SetupRequest, SharedItem, Snapshot, UpdateMemberRoleRequest, UpdateWorkspaceRequest,
    VersionedItem, WorkspaceAccess, WorkspaceMember,
};
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use sqlx::{PgPool, types::Json as DbJson};

use crate::{
    auth::{self, Auth, Key, PeerLimit},
    changes, credentials,
    domain::{self, DomainError},
    limits::{AccountBackstop, TrustedProxies},
};

#[cfg(test)]
mod tests;

pub fn router(
    pool: PgPool,
    info: Arc<RwLock<Info>>,
    trusted: TrustedProxies,
    backstop: AccountBackstop,
) -> Router {
    let limited = DefaultBodyLimit::max(16 * 1024);
    let discovery = Arc::clone(&info);
    Router::new()
        .route(
            "/info",
            get(move || {
                let current = discovery.read().expect("server info lock poisoned").clone();
                async move { Json(current) }
            }),
        )
        .route("/auth/setup", post(auth_setup).layer(limited))
        .route("/auth/login", post(auth_login).layer(limited))
        .route("/auth/logout", post(auth_logout).layer(limited))
        .route("/account/password", post(change_password).layer(limited))
        .route(
            "/account/keys",
            get(list_account_keys)
                .post(create_account_key)
                .layer(limited),
        )
        .route(
            "/account/keys/{id}",
            delete(revoke_account_key).layer(limited),
        )
        .route(
            "/workspaces",
            get(memberships).post(create_workspace).layer(limited),
        )
        .route(
            "/workspaces/{workspace}",
            get(snapshot).patch(update_workspace).layer(limited),
        )
        .route(
            "/workspaces/{workspace}/members",
            get(list_access).post(invite_member).layer(limited),
        )
        .route(
            "/workspaces/{workspace}/members/{member_id}",
            patch(update_member_role)
                .delete(remove_member)
                .layer(limited),
        )
        .route(
            "/workspaces/{workspace}/items/{id}",
            get(item).put(save).patch(save).delete(save),
        )
        .route("/workspaces/{workspace}/revisions", get(revisions))
        .route(
            "/workspaces/{workspace}/revisions/{revision}",
            get(revision),
        )
        .with_state(Auth::new(pool, info, trusted, backstop))
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error {
    pub status: StatusCode,
    pub code: Option<&'static str>,
}

impl Error {
    pub const INTERNAL: Self = Self::new(StatusCode::INTERNAL_SERVER_ERROR);
    pub const BAD_INPUT: Self = Self::new(StatusCode::BAD_REQUEST);
    pub const CONFLICT: Self = Self::new(StatusCode::CONFLICT);
    pub const STALE: Self = Self::new(StatusCode::PRECONDITION_FAILED);

    pub const fn new(status: StatusCode) -> Self {
        Self { status, code: None }
    }

    pub const fn coded(status: StatusCode, code: &'static str) -> Self {
        Self {
            status,
            code: Some(code),
        }
    }
}

impl From<sqlx::Error> for Error {
    fn from(_: sqlx::Error) -> Self {
        Self::INTERNAL
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        // Neither SQL errors nor invalid JSON (possibly containing secrets) leave the service.
        if let Some(code) = self.code {
            let message = match code {
                "two_factor_required" => "Two-factor code required.",
                "invalid_two_factor" => "Invalid authenticator or recovery code.",
                _ => "The request needs another step.",
            };
            let mut response = (
                self.status,
                Json(serde_json::json!({ "code": code, "error": message })),
            )
                .into_response();
            if self.status == StatusCode::UNAUTHORIZED {
                response.headers_mut().insert(
                    header::WWW_AUTHENTICATE,
                    header::HeaderValue::from_static("Bearer"),
                );
            }
            return response;
        }
        match self.status {
            StatusCode::UNAUTHORIZED => {
                (self.status, [(header::WWW_AUTHENTICATE, "Bearer")]).into_response()
            }
            StatusCode::TOO_MANY_REQUESTS => {
                (self.status, [(header::RETRY_AFTER, "60")]).into_response()
            }
            _ => self.status.into_response(),
        }
    }
}

pub fn valid_id(id: &str) -> bool {
    uuid::Uuid::try_parse(id).is_ok_and(|uuid| !uuid.is_nil() && uuid.to_string() == id)
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock before epoch")
        .as_secs() as i64
}

async fn audit(
    db: &mut sqlx::PgConnection,
    actor: &str,
    action: &str,
    target: &str,
    result: &str,
) -> Result<()> {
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

async fn verify_admin_otp(
    db: &mut sqlx::PgConnection,
    member_id: &str,
    otp: Option<&str>,
) -> Result<()> {
    let row = sqlx::query_as::<_, (Option<Vec<u8>>, i64, Vec<Vec<u8>>)>(
        "SELECT totp_secret, last_step, recovery_hashes
         FROM admin_account WHERE member_id = $1 FOR UPDATE",
    )
    .bind(member_id)
    .fetch_optional(&mut *db)
    .await?;
    let Some((Some(seed), last_step, recovery_hashes)) = row else {
        return Ok(());
    };
    let code = otp.map(str::trim).unwrap_or("");
    if code.is_empty() {
        return Err(Error::coded(
            StatusCode::UNAUTHORIZED,
            "two_factor_required",
        ));
    }
    if let Some(step) = crate::admin::unused_step(&seed, last_step, now(), code) {
        sqlx::query("UPDATE admin_account SET last_step = $1 WHERE member_id = $2")
            .bind(step)
            .bind(member_id)
            .execute(&mut *db)
            .await?;
        return Ok(());
    }
    if let Some(remaining) = crate::admin::consume_recovery(&recovery_hashes, code) {
        sqlx::query("UPDATE admin_account SET recovery_hashes = $1 WHERE member_id = $2")
            .bind(remaining)
            .bind(member_id)
            .execute(&mut *db)
            .await?;
        sqlx::query("DELETE FROM admin_sessions WHERE authenticated AND member_id = $1")
            .bind(member_id)
            .execute(&mut *db)
            .await?;
        return Ok(());
    }
    Err(Error::coded(StatusCode::UNAUTHORIZED, "invalid_two_factor"))
}

async fn auth_setup(
    State(auth): State<Auth>,
    limit: PeerLimit,
    payload: std::result::Result<Json<SetupRequest>, JsonRejection>,
) -> Result<Response> {
    let Json(req) = payload.map_err(|rejection| Error::new(rejection.status()))?;
    let email = credentials::normalize_email(&req.email).ok_or(Error::BAD_INPUT)?;
    let name = match req.name.as_deref() {
        Some(raw) => credentials::normalize_name(raw).ok_or(Error::BAD_INPUT)?,
        None => credentials::default_name_from_email(&email),
    };
    let server_name = match req.server_name.as_deref().map(str::trim) {
        Some(raw) if !raw.is_empty() => {
            Some(credentials::normalize_name(raw).ok_or(Error::BAD_INPUT)?)
        }
        _ => None,
    };
    if !credentials::valid_password(&req.password) {
        return Err(Error::BAD_INPUT);
    }
    let identifier_limit = limit.identifier(&email, None)?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM admin_account WHERE singleton)")
            .fetch_one(auth.pool())
            .await?;
    if exists || !auth.setup_required() {
        identifier_limit.failed()?;
        let mut tx = auth.pool().begin().await?;
        audit(&mut tx, "anonymous", "auth.setup", "server", "denied").await?;
        tx.commit().await?;
        return Err(Error::new(StatusCode::FORBIDDEN));
    }
    let hash = credentials::hash_password(req.password)
        .await
        .map_err(|_| Error::INTERNAL)?;
    let mut tx = auth.pool().begin().await?;
    let created = credentials::create_initial_admin(
        &mut tx,
        &email,
        Some(&email),
        &name,
        &hash,
        server_name.as_deref(),
    )
    .await?;
    let Some(member_id) = created else {
        identifier_limit.failed()?;
        audit(&mut tx, "anonymous", "auth.setup", "server", "denied").await?;
        tx.commit().await?;
        return Err(Error::new(StatusCode::FORBIDDEN));
    };
    let (_key_id, token) = auth::mint_session_token(&mut tx, &member_id).await?;
    audit(&mut tx, &member_id, "auth.setup", "server", "ok").await?;
    tx.commit().await?;
    auth.setup_complete(server_name.as_deref());
    identifier_limit.succeeded()?;
    limit.refund();
    Ok((
        StatusCode::CREATED,
        Json(AuthSession {
            token,
            expires_at: None,
            member_id,
            member_name: name,
            member_email: email,
            is_server_admin: true,
            must_change_password: false,
        }),
    )
        .into_response())
}

#[derive(sqlx::FromRow)]
struct LoginAccount {
    id: String,
    name: String,
    email: Option<String>,
    password_hash: Option<String>,
    is_server_admin: bool,
    must_change_password: bool,
    disabled: bool,
}

async fn auth_login(
    State(auth): State<Auth>,
    limit: PeerLimit,
    payload: std::result::Result<Json<LoginRequest>, JsonRejection>,
) -> Result<Json<AuthSession>> {
    let Json(req) = payload.map_err(|rejection| Error::new(rejection.status()))?;
    let identifier = req.email.trim();
    if identifier.is_empty() {
        return Err(Error::new(StatusCode::UNAUTHORIZED));
    }
    let account = sqlx::query_as::<_, LoginAccount>(
        "SELECT m.id, m.name, m.email, m.password_hash, m.is_server_admin,
                m.must_change_password, m.disabled
         FROM members m
         LEFT JOIN admin_account a ON a.member_id = m.id
         WHERE lower(m.email) = lower($1)
            OR (m.is_server_admin AND m.email IS NULL
                AND (lower(a.username) = lower($1) OR lower(m.name) = lower($1)))
         LIMIT 1",
    )
    .bind(identifier)
    .fetch_optional(auth.pool())
    .await?;
    let member_id = account.as_ref().map(|account| account.id.clone());
    let identifier_key = account
        .as_ref()
        .and_then(|account| account.email.clone())
        .unwrap_or_else(|| identifier.to_owned());
    let identifier_limit = limit.identifier(&identifier_key, member_id.as_deref())?;
    let verified = match account {
        Some(account) if !account.disabled && account.password_hash.is_some() => {
            let hash = account.password_hash.clone().expect("checked above");
            let ok = credentials::verify_password(req.password.clone(), hash)
                .await
                .map_err(|_| Error::INTERNAL)?;
            if ok { Some(account) } else { None }
        }
        _ => {
            credentials::dummy_verify_password(req.password.clone()).await;
            None
        }
    };
    let Some(account) = verified else {
        identifier_limit.failed()?;
        let mut tx = auth.pool().begin().await?;
        audit(&mut tx, "anonymous", "auth.login", "account", "denied").await?;
        tx.commit().await?;
        return Err(Error::new(StatusCode::UNAUTHORIZED));
    };
    let mut tx = auth.pool().begin().await?;
    if let Err(error) = verify_admin_otp(&mut tx, &account.id, req.otp.as_deref()).await {
        if error.code == Some("two_factor_required") {
            identifier_limit.release()?;
        } else {
            identifier_limit.failed()?;
        }
        audit(&mut tx, "anonymous", "auth.login", "account", "denied").await?;
        tx.commit().await?;
        return Err(error);
    }
    let (key_id, token) = auth::mint_session_token(&mut tx, &account.id).await?;
    sqlx::query("UPDATE api_keys SET last_used_at = $1 WHERE id = $2")
        .bind(now())
        .bind(&key_id)
        .execute(&mut *tx)
        .await?;
    audit(&mut tx, &account.id, "auth.login", "account", "ok").await?;
    tx.commit().await?;
    identifier_limit.succeeded()?;
    limit.refund();
    Ok(Json(AuthSession {
        token,
        expires_at: None,
        member_id: account.id,
        member_name: account.name,
        member_email: account.email.unwrap_or_default(),
        is_server_admin: account.is_server_admin,
        must_change_password: account.must_change_password,
    }))
}

async fn auth_logout(key: Key) -> Result<StatusCode> {
    let mut session = key.authenticate().await?;
    sqlx::query("UPDATE api_keys SET revoked = true WHERE id = $1 AND kind = 'session'")
        .bind(&session.key_id)
        .execute(&mut *session.tx)
        .await?;
    audit(
        &mut session.tx,
        &session.member,
        "auth.logout",
        "account",
        "ok",
    )
    .await?;
    session.tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn change_password(
    limit: PeerLimit,
    key: Key,
    payload: std::result::Result<Json<ChangePasswordRequest>, JsonRejection>,
) -> Result<StatusCode> {
    let mut session = key.authenticate().await?;
    let Json(req) = payload.map_err(|rejection| Error::new(rejection.status()))?;
    if !credentials::valid_password(&req.new_password) {
        return Err(Error::BAD_INPUT);
    }
    let old_hash: Option<String> =
        sqlx::query_scalar("SELECT password_hash FROM members WHERE id = $1")
            .bind(&session.member)
            .fetch_one(&mut *session.tx)
            .await?;
    let member = session.member.clone();
    let key_id = session.key_id.clone();
    let is_server_admin = session.is_server_admin;
    let attempt_limit = limit.identifier(&member, Some(&member))?;
    let admin_has_second_factor = if is_server_admin {
        let seed: Option<Option<Vec<u8>>> =
            sqlx::query_scalar("SELECT totp_secret FROM admin_account WHERE member_id = $1")
                .bind(&member)
                .fetch_optional(&mut *session.tx)
                .await?;
        seed.flatten().is_some()
    } else {
        false
    };
    session.tx.commit().await?;

    if admin_has_second_factor && req.otp.as_deref().map(str::trim).unwrap_or("").is_empty() {
        let mut audit_session = key.reauthenticate().await?;
        audit(
            &mut audit_session.tx,
            &audit_session.member,
            "account.password",
            "account",
            "denied",
        )
        .await?;
        audit_session.tx.commit().await?;
        attempt_limit.release()?;
        return Err(Error::coded(
            StatusCode::UNAUTHORIZED,
            "two_factor_required",
        ));
    }
    let Some(old_hash) = old_hash else {
        attempt_limit.release()?;
        return Err(Error::new(StatusCode::UNPROCESSABLE_ENTITY));
    };
    let valid = credentials::verify_password(req.current_password, old_hash.clone())
        .await
        .map_err(|_| Error::INTERNAL)?;
    if !valid {
        attempt_limit.failed()?;
        let mut audit_session = key.reauthenticate().await?;
        audit(
            &mut audit_session.tx,
            &audit_session.member,
            "account.password",
            "account",
            "denied",
        )
        .await?;
        audit_session.tx.commit().await?;
        return Err(Error::new(StatusCode::UNPROCESSABLE_ENTITY));
    }
    let new_hash = credentials::hash_password(req.new_password)
        .await
        .map_err(|_| Error::INTERNAL)?;

    let mut session = key.reauthenticate_locked_for(&member).await?;
    if session.is_server_admin
        && let Err(error) =
            verify_admin_otp(&mut session.tx, &session.member, req.otp.as_deref()).await
    {
        if error.code == Some("two_factor_required") {
            attempt_limit.release()?;
        } else {
            attempt_limit.failed()?;
        }
        audit(
            &mut session.tx,
            &session.member,
            "account.password",
            "account",
            "denied",
        )
        .await?;
        session.tx.commit().await?;
        return Err(error);
    }
    let updated = sqlx::query(
        "UPDATE members SET password_hash = $1, must_change_password = false
         WHERE id = $2 AND password_hash = $3",
    )
    .bind(&new_hash)
    .bind(&member)
    .bind(&old_hash)
    .execute(&mut *session.tx)
    .await?;
    if updated.rows_affected() != 1 {
        session.tx.rollback().await?;
        attempt_limit.release()?;
        return Err(Error::CONFLICT);
    }
    if is_server_admin {
        let updated_admin = sqlx::query(
            "UPDATE admin_account SET password_hash = $1
             WHERE member_id = $2 AND password_hash = $3",
        )
        .bind(&new_hash)
        .bind(&member)
        .bind(&old_hash)
        .execute(&mut *session.tx)
        .await?;
        if updated_admin.rows_affected() != 1 {
            session.tx.rollback().await?;
            attempt_limit.release()?;
            return Err(Error::CONFLICT);
        }
    }
    sqlx::query("DELETE FROM admin_sessions WHERE authenticated AND member_id = $1")
        .bind(&member)
        .execute(&mut *session.tx)
        .await?;
    sqlx::query(
        "UPDATE api_keys SET revoked = true
         WHERE member_id = $1 AND kind = 'session' AND id <> $2",
    )
    .bind(&member)
    .bind(&key_id)
    .execute(&mut *session.tx)
    .await?;
    audit(
        &mut session.tx,
        &member,
        "account.password",
        "account",
        "ok",
    )
    .await?;
    session.tx.commit().await?;
    attempt_limit.succeeded()?;
    limit.refund();
    Ok(StatusCode::NO_CONTENT)
}

async fn list_account_keys(key: Key) -> Result<Json<Vec<AccountKey>>> {
    let mut session = key.authenticate().await?;
    let current_id = session.key_id.clone();
    let member_id = session.member.clone();
    let actor = auth::Actor {
        member_id: &member_id,
        is_server_admin: session.is_server_admin,
        must_change_password: session.must_change_password,
    };
    let keys = domain::list_member_keys(&mut session.tx, actor, Some(&current_id))
        .await
        .map_err(DomainError::into_api)?;
    session.tx.commit().await?;
    Ok(Json(keys))
}

async fn create_account_key(
    key: Key,
    payload: std::result::Result<Json<CreateKeyRequest>, JsonRejection>,
) -> Result<Response> {
    let mut session = key.authenticate_locked().await?;
    if session.must_change_password {
        return Err(Error::new(StatusCode::FORBIDDEN));
    }
    let Json(req) = payload.map_err(|rejection| Error::new(rejection.status()))?;
    let member_id = session.member.clone();
    let actor = auth::Actor {
        member_id: &member_id,
        is_server_admin: session.is_server_admin,
        must_change_password: session.must_change_password,
    };
    let created = domain::create_member_key(&mut session.tx, actor, req)
        .await
        .map_err(DomainError::into_api)?;
    session.tx.commit().await?;
    Ok((StatusCode::CREATED, Json(created)).into_response())
}

async fn revoke_account_key(key: Key, Path(id): Path<String>) -> Result<StatusCode> {
    let mut session = key.authenticate().await?;
    if session.must_change_password {
        return Err(Error::new(StatusCode::FORBIDDEN));
    }
    let member_id = session.member.clone();
    let actor = auth::Actor {
        member_id: &member_id,
        is_server_admin: session.is_server_admin,
        must_change_password: session.must_change_password,
    };
    domain::revoke_member_key(&mut session.tx, actor, &id)
        .await
        .map_err(DomainError::into_api)?;
    session.tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn memberships(key: Key) -> Result<Json<Memberships>> {
    let mut session = key.authenticate().await?;
    let member_id = session.member.clone();
    let actor = auth::Actor {
        member_id: &member_id,
        is_server_admin: session.is_server_admin,
        must_change_password: session.must_change_password,
    };
    let workspaces = domain::list_member_workspaces(&mut session.tx, actor)
        .await
        .map_err(DomainError::into_api)?;
    session.tx.commit().await?;
    Ok(Json(Memberships {
        member_id: session.member,
        member_name: session.name,
        member_email: session.email.unwrap_or_default(),
        is_server_admin: session.is_server_admin,
        must_change_password: session.must_change_password,
        workspaces,
    }))
}

async fn create_workspace(
    key: Key,
    payload: std::result::Result<Json<CreateWorkspaceRequest>, JsonRejection>,
) -> Result<Response> {
    let mut session = key.authenticate().await?;
    if session.must_change_password {
        return Err(Error::new(StatusCode::FORBIDDEN));
    }
    let Json(req) = payload.map_err(|rejection| Error::new(rejection.status()))?;
    let member_id = session.member.clone();
    let actor = auth::Actor {
        member_id: &member_id,
        is_server_admin: session.is_server_admin,
        must_change_password: session.must_change_password,
    };
    let assignment = domain::create_member_workspace(&mut session.tx, actor, req)
        .await
        .map_err(DomainError::into_api)?;
    session.tx.commit().await?;
    Ok((StatusCode::CREATED, Json(assignment)).into_response())
}

async fn update_workspace(
    key: Key,
    Path(workspace): Path<String>,
    payload: std::result::Result<Json<UpdateWorkspaceRequest>, JsonRejection>,
) -> Result<Json<Assignment>> {
    let mut session = key.authenticate().await?;
    let Json(req) = payload.map_err(|rejection| Error::new(rejection.status()))?;
    let member_id = session.member.clone();
    let actor = auth::Actor {
        member_id: &member_id,
        is_server_admin: session.is_server_admin,
        must_change_password: session.must_change_password,
    };
    let assignment = domain::update_member_workspace(&mut session.tx, actor, &workspace, req)
        .await
        .map_err(DomainError::into_api)?;
    session.tx.commit().await?;
    Ok(Json(assignment))
}

async fn list_access(key: Key, Path(workspace): Path<String>) -> Result<Json<WorkspaceAccess>> {
    let mut session = key.authenticate().await?;
    let member_id = session.member.clone();
    let actor = auth::Actor {
        member_id: &member_id,
        is_server_admin: session.is_server_admin,
        must_change_password: session.must_change_password,
    };
    let access = domain::list_workspace_access(&mut session.tx, actor, &workspace)
        .await
        .map_err(DomainError::into_api)?;
    session.tx.commit().await?;
    Ok(Json(access))
}

async fn invite_member(
    key: Key,
    Path(workspace): Path<String>,
    payload: std::result::Result<Json<InviteMemberRequest>, JsonRejection>,
) -> Result<Json<WorkspaceMember>> {
    let mut session = key.authenticate().await?;
    let Json(req) = payload.map_err(|rejection| Error::new(rejection.status()))?;
    let member_id = session.member.clone();
    let actor = auth::Actor {
        member_id: &member_id,
        is_server_admin: session.is_server_admin,
        must_change_password: session.must_change_password,
    };
    let member = domain::invite_workspace_member(&mut session.tx, actor, &workspace, req)
        .await
        .map_err(DomainError::into_api)?;
    session.tx.commit().await?;
    Ok(Json(member))
}

async fn update_member_role(
    key: Key,
    Path((workspace, member_id)): Path<(String, String)>,
    payload: std::result::Result<Json<UpdateMemberRoleRequest>, JsonRejection>,
) -> Result<Json<WorkspaceMember>> {
    let mut session = key.authenticate().await?;
    let Json(req) = payload.map_err(|rejection| Error::new(rejection.status()))?;
    let actor_member_id = session.member.clone();
    let actor = auth::Actor {
        member_id: &actor_member_id,
        is_server_admin: session.is_server_admin,
        must_change_password: session.must_change_password,
    };
    let member =
        domain::update_workspace_member_role(&mut session.tx, actor, &workspace, &member_id, req)
            .await
            .map_err(DomainError::into_api)?;
    session.tx.commit().await?;
    Ok(Json(member))
}

async fn remove_member(
    key: Key,
    Path((workspace, member_id)): Path<(String, String)>,
) -> Result<StatusCode> {
    let mut session = key.authenticate().await?;
    let actor_member_id = session.member.clone();
    let actor = auth::Actor {
        member_id: &actor_member_id,
        is_server_admin: session.is_server_admin,
        must_change_password: session.must_change_password,
    };
    domain::remove_workspace_member(&mut session.tx, actor, &workspace, &member_id)
        .await
        .map_err(DomainError::into_api)?;
    session.tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// Match the exact saved version, including deletion markers, not the last workspace edit.
pub(super) const CURRENT_ITEMS: &str = "FROM items i JOIN revisions r
    ON r.workspace_id = i.workspace_id AND r.item_id = i.id AND r.version = i.version
    WHERE i.workspace_id = $1";
const ENTRY_COLUMNS: &str = "i.id, i.version, i.item, r.author, r.saved_at";

#[derive(sqlx::FromRow)]
struct Entry {
    id: String,
    version: i64,
    author: String,
    saved_at: i64,
    item: Option<DbJson<SharedItem>>,
}

impl From<Entry> for VersionedItem {
    fn from(row: Entry) -> Self {
        Self {
            id: row.id,
            version: row.version as u64,
            author: row.author,
            saved_at: row.saved_at,
            item: row.item.map(|json| json.0),
        }
    }
}

fn current(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|line| line.split(','))
        .map(str::trim)
        .any(|tag| tag == "*" || tag.strip_prefix("W/").unwrap_or(tag) == etag)
}

fn tagged(etag: String, value: impl Serialize) -> Response {
    ([(header::ETAG, etag)], Json(value)).into_response()
}

async fn snapshot(key: Key, Path(workspace): Path<String>, headers: HeaderMap) -> Result<Response> {
    let mut session = key.authenticate().await?;
    let revision = session.workspace(&workspace, false).await? as u64;
    let etag = format!("\"workspace-{revision}\"");
    if current(&headers, &etag) {
        session.tx.commit().await?;
        return Ok((StatusCode::NOT_MODIFIED, [(header::ETAG, etag)]).into_response());
    }
    let rows = sqlx::query_as::<_, Entry>(&format!(
        "SELECT {ENTRY_COLUMNS} {CURRENT_ITEMS} ORDER BY i.id"
    ))
    .bind(workspace)
    .fetch_all(&mut *session.tx)
    .await?;
    session.tx.commit().await?;
    let items = rows.into_iter().map(VersionedItem::from).collect();
    Ok(tagged(etag, Snapshot { revision, items }))
}

async fn item(
    key: Key,
    Path((workspace, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response> {
    let mut session = key.authenticate().await?;
    session.workspace(&workspace, false).await?;
    if !valid_id(&id) {
        return Err(Error::new(StatusCode::NOT_FOUND));
    }
    let row = sqlx::query_as::<_, Entry>(&format!(
        "SELECT {ENTRY_COLUMNS} {CURRENT_ITEMS} AND i.id = $2"
    ))
    .bind(workspace)
    .bind(id)
    .fetch_optional(&mut *session.tx)
    .await?
    .ok_or(Error::new(StatusCode::NOT_FOUND))?;
    session.tx.commit().await?;
    let etag = format!("\"{}\"", row.version);
    if current(&headers, &etag) {
        return Ok((StatusCode::NOT_MODIFIED, [(header::ETAG, etag)]).into_response());
    }
    Ok(tagged(etag, VersionedItem::from(row)))
}

async fn save(
    key: Key,
    Path((workspace, id)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
    payload: std::result::Result<Json<Mutation>, JsonRejection>,
) -> Result<Response> {
    let mut session = key.authenticate().await?;
    let revision = session.workspace(&workspace, true).await?;
    let Json(mutation) = payload.map_err(|rejection| Error::new(rejection.status()))?;
    let change = changes::Change::new(&method, &headers, id, mutation)?;
    let receipt = change.apply(&mut session, &workspace, revision).await?;
    session.tx.commit().await?;
    let receipt = receipt?;
    Ok(tagged(format!("\"{}\"", receipt.version), receipt))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    before: Option<u64>,
    limit: Option<u32>,
}

impl Page {
    fn bounds(self) -> Result<(Option<i64>, i64)> {
        let limit = self.limit.unwrap_or(20);
        if !(1..=100).contains(&limit) {
            return Err(Error::BAD_INPUT);
        }
        Ok((
            self.before.and_then(|id| i64::try_from(id).ok()),
            i64::from(limit),
        ))
    }
}

#[derive(sqlx::FromRow)]
struct History {
    revision: i64,
    action: DbJson<Action>,
    #[sqlx(flatten)]
    entry: Entry,
}

impl From<History> for Revision {
    fn from(row: History) -> Self {
        Self {
            revision: row.revision as u64,
            author: row.entry.author.clone(),
            saved_at: row.entry.saved_at,
            action: row.action.0,
            entry: row.entry.into(),
        }
    }
}

const HISTORY: &str = "SELECT revision, author, saved_at, to_jsonb(action) AS action,
         item_id AS id, version, item FROM revisions WHERE workspace_id = $1";

async fn revisions(
    key: Key,
    Path(workspace): Path<String>,
    page: std::result::Result<Query<Page>, QueryRejection>,
) -> Result<Json<Vec<Revision>>> {
    let mut session = key.authenticate().await?;
    session.workspace(&workspace, false).await?;
    let Query(page) = page.map_err(|_| Error::BAD_INPUT)?;
    let (before, limit) = page.bounds()?;
    let rows = sqlx::query_as::<_, History>(&format!(
        "{HISTORY} AND ($2::bigint IS NULL OR revision < $2) ORDER BY revision DESC LIMIT $3"
    ))
    .bind(workspace)
    .bind(before)
    .bind(limit)
    .fetch_all(&mut *session.tx)
    .await?;
    session.tx.commit().await?;
    Ok(Json(rows.into_iter().map(Revision::from).collect()))
}

async fn revision(
    key: Key,
    Path((workspace, id)): Path<(String, String)>,
) -> Result<Json<Revision>> {
    let mut session = key.authenticate().await?;
    session.workspace(&workspace, false).await?;
    let number: i64 = id.parse().map_err(|_| Error::new(StatusCode::NOT_FOUND))?;
    let row = sqlx::query_as::<_, History>(&format!("{HISTORY} AND revision = $2"))
        .bind(workspace)
        .bind(number)
        .fetch_optional(&mut *session.tx)
        .await?
        .ok_or(Error::new(StatusCode::NOT_FOUND))?;
    session.tx.commit().await?;
    Ok(Json(row.into()))
}
