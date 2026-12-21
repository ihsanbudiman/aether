use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    extract::{ConnectInfo, FromRequestParts},
    http::{HeaderMap, StatusCode, header::AUTHORIZATION, request::Parts},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::digest;
use shared::Role;
use sqlx::{PgPool, Postgres, Transaction};

use crate::{
    api::{Error, Result},
    limits::{
        AccountBackstop, Counter, LoginFailures, SlidingReservation, TrustedProxies,
        normalize_client_ip,
    },
};

#[cfg(test)]
mod tests;

const WINDOW: Duration = Duration::from_secs(60);
const MAX_FAILURES: u32 = 32;
const MAX_LOGIN_FAILURES: u32 = 10;

#[derive(Clone)]
pub struct Auth {
    pool: PgPool,
    info: Arc<std::sync::RwLock<shared::Info>>,
    attempts: Arc<Mutex<Counter<IpAddr>>>,
    login_attempts: Arc<Mutex<Counter<IpAddr>>>,
    login_failures: Arc<Mutex<LoginFailures>>,
    trusted: TrustedProxies,
}

impl Auth {
    pub fn new(
        pool: PgPool,
        info: Arc<std::sync::RwLock<shared::Info>>,
        trusted: TrustedProxies,
        backstop: AccountBackstop,
    ) -> Self {
        Self {
            pool,
            info,
            attempts: Arc::new(Mutex::new(Counter::new(WINDOW, MAX_FAILURES))),
            login_attempts: Arc::new(Mutex::new(Counter::new(WINDOW, MAX_LOGIN_FAILURES))),
            login_failures: Arc::new(Mutex::new(LoginFailures::with_backstop(backstop))),
            trusted,
        }
    }

    pub(crate) fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub(crate) fn setup_required(&self) -> bool {
        self.info
            .read()
            .expect("server info lock poisoned")
            .setup_required
    }

    pub(crate) fn setup_complete(&self, server_name: Option<&str>) {
        let mut info = self.info.write().expect("server info lock poisoned");
        info.setup_required = false;
        if let Some(name) = server_name {
            info.name = name.to_owned();
        }
    }
}

fn peer_address(parts: &Parts, trusted: &TrustedProxies) -> IpAddr {
    // Never trust Forwarded or X-Forwarded-For from an unknown proxy.
    let peer = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|addr| addr.0.ip())
        .unwrap_or(Ipv4Addr::UNSPECIFIED.into());
    trusted.client_ip(peer, &parts.headers)
}

/// Per-peer budget for credential endpoints (login, setup, password change).
pub struct PeerLimit {
    auth: Auth,
    peer: IpAddr,
    window: Instant,
}

impl FromRequestParts<Auth> for PeerLimit {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, auth: &Auth) -> Result<Self> {
        let peer = normalize_client_ip(peer_address(parts, &auth.trusted));
        let window = auth
            .login_attempts
            .lock()
            .map_err(|_| Error::INTERNAL)?
            .reserve(peer, Instant::now())
            .map_err(|_| Error::new(StatusCode::TOO_MANY_REQUESTS))?;
        Ok(Self {
            auth: auth.clone(),
            peer,
            window,
        })
    }
}

impl PeerLimit {
    pub fn refund(&self) {
        if let Ok(mut attempts) = self.auth.login_attempts.lock() {
            attempts.refund(&self.peer, self.window);
        }
    }

    pub fn identifier(&self, identifier: &str, member_id: Option<&str>) -> Result<LoginLimit> {
        let key = identifier.trim().to_ascii_lowercase();
        let now = Instant::now();
        let reservation = self
            .auth
            .login_failures
            .lock()
            .map_err(|_| Error::INTERNAL)?
            .reserve(&key, self.peer, member_id, now)
            .map_err(|_| Error::INTERNAL)?;
        let Some(reservation) = reservation else {
            return Err(Error::new(StatusCode::TOO_MANY_REQUESTS));
        };
        Ok(LoginLimit {
            auth: self.auth.clone(),
            key,
            peer: self.peer,
            member_id: member_id.map(str::to_owned),
            backstop: reservation.backstop,
        })
    }
}

pub struct LoginLimit {
    auth: Auth,
    key: String,
    peer: IpAddr,
    member_id: Option<String>,
    backstop: Option<SlidingReservation>,
}

impl LoginLimit {
    pub fn failed(&self) -> Result<()> {
        self.auth
            .login_failures
            .lock()
            .map_err(|_| Error::INTERNAL)?
            .record_failure(&self.key, self.peer, Instant::now());
        Ok(())
    }

    pub fn succeeded(&self) -> Result<()> {
        self.auth
            .login_failures
            .lock()
            .map_err(|_| Error::INTERNAL)?
            .record_success(
                &self.key,
                self.peer,
                self.member_id.as_deref(),
                self.backstop,
                Instant::now(),
            )
            .map_err(|_| Error::INTERNAL)
    }

    pub fn release(&self) -> Result<()> {
        self.auth
            .login_failures
            .lock()
            .map_err(|_| Error::INTERNAL)?
            .release_backstop(self.member_id.as_deref(), self.backstop, Instant::now())
            .map_err(|_| Error::INTERNAL)
    }
}

pub struct Key {
    auth: Auth,
    peer: IpAddr,
    window: Instant,
    id: String,
    verifier: digest::Digest,
}

fn bearer(headers: &HeaderMap) -> Option<(&str, digest::Digest)> {
    let mut values = headers.get_all(AUTHORIZATION).iter();
    let (scheme, token) = values.next()?.to_str().ok()?.split_once(' ')?;
    let (id, secret) = token.split_once('.')?;
    if values.next().is_some()
        || !scheme.eq_ignore_ascii_case("bearer")
        || !crate::api::valid_id(id)
        || secret.len() != 43
        || URL_SAFE_NO_PAD.decode(secret).ok()?.len() != 32
    {
        return None;
    }
    Some((id, digest::digest(&digest::SHA256, token.as_bytes())))
}

impl FromRequestParts<Auth> for Key {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, auth: &Auth) -> Result<Self> {
        let peer = normalize_client_ip(peer_address(parts, &auth.trusted));
        let window = auth
            .attempts
            .lock()
            .map_err(|_| Error::INTERNAL)?
            .reserve(peer, Instant::now())
            .map_err(|_| Error::new(StatusCode::TOO_MANY_REQUESTS))?;
        let (id, verifier) = bearer(&parts.headers).ok_or(Error::new(StatusCode::UNAUTHORIZED))?;
        Ok(Self {
            auth: auth.clone(),
            peer,
            window,
            id: id.into(),
            verifier,
        })
    }
}

pub struct Session {
    pub tx: Transaction<'static, Postgres>,
    pub key_id: String,
    pub member: String,
    pub name: String,
    pub email: Option<String>,
    pub is_server_admin: bool,
    pub must_change_password: bool,
}

#[derive(sqlx::FromRow)]
struct Account {
    key_id: String,
    member: String,
    name: String,
    email: Option<String>,
    is_server_admin: bool,
    must_change_password: bool,
    disabled: bool,
    revoked: bool,
    expires_at: Option<i64>,
    now: i64,
}

impl Account {
    fn active(&self) -> bool {
        !self.disabled && !self.revoked && self.expires_at.is_none_or(|exp| exp > self.now)
    }
}

impl Key {
    // Start the transaction only after Axum has buffered the bounded request body.
    pub async fn authenticate(&self) -> Result<Session> {
        self.authenticate_inner(true, false).await
    }

    /// Re-check the same bearer key for a later compare-and-set without refunding the peer budget twice.
    pub async fn reauthenticate(&self) -> Result<Session> {
        self.authenticate_inner(false, false).await
    }

    /// Authenticate once while locking the member row for update (used by key creation caps).
    pub async fn authenticate_locked(&self) -> Result<Session> {
        self.authenticate_inner_with(true, true, None).await
    }

    /// Re-check, take an advisory lock first, then lock the member row for update.
    pub async fn reauthenticate_locked_for(&self, scope: &str) -> Result<Session> {
        self.authenticate_inner_with(false, true, Some(scope)).await
    }

    async fn authenticate_inner(&self, refund: bool, lock_member: bool) -> Result<Session> {
        self.authenticate_inner_with(refund, lock_member, None)
            .await
    }

    async fn authenticate_inner_with(
        &self,
        refund: bool,
        lock_member: bool,
        advisory_scope: Option<&str>,
    ) -> Result<Session> {
        let mut tx = self.auth.pool.begin().await?;
        if let Some(scope) = advisory_scope {
            crate::credentials::advisory_lock(&mut tx, scope).await?;
        }
        let locks = if lock_member {
            "FOR UPDATE OF m FOR UPDATE OF k"
        } else {
            "FOR SHARE OF m FOR UPDATE OF k"
        };
        let query = format!(
            "SELECT k.id AS key_id, m.id AS member, m.name, m.email, m.is_server_admin,
                    m.must_change_password, m.disabled, k.revoked, k.expires_at,
                    floor(extract(epoch FROM clock_timestamp()))::bigint AS now
             FROM members m JOIN api_keys k ON m.id = k.member_id
             WHERE k.id = $1 AND k.verifier = $2 {locks}"
        );
        let account = sqlx::query_as::<_, Account>(&query)
            .bind(&self.id)
            .bind(self.verifier.as_ref())
            .fetch_optional(&mut *tx)
            .await?
            .filter(Account::active)
            .ok_or(Error::new(StatusCode::UNAUTHORIZED))?;
        if refund {
            self.auth
                .attempts
                .lock()
                .map_err(|_| Error::INTERNAL)?
                .refund(&self.peer, self.window);
        }
        sqlx::query("UPDATE api_keys SET last_used_at = $1 WHERE verifier = $2 AND last_used_at IS DISTINCT FROM $1")
            .bind(account.now).bind(self.verifier.as_ref()).execute(&mut *tx).await?;
        Ok(Session {
            tx,
            key_id: account.key_id,
            member: account.member,
            name: account.name,
            email: account.email,
            is_server_admin: account.is_server_admin,
            must_change_password: account.must_change_password,
        })
    }
}

pub fn role(text: &str) -> Result<Role> {
    match text {
        "viewer" => Ok(Role::Viewer),
        "editor" => Ok(Role::Editor),
        _ => Err(Error::INTERNAL),
    }
}

fn require_password_current(must_change_password: bool) -> Result<()> {
    if must_change_password {
        Err(Error::new(StatusCode::FORBIDDEN))
    } else {
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Actor<'a> {
    pub member_id: &'a str,
    pub is_server_admin: bool,
    pub must_change_password: bool,
}

pub(crate) fn resolve_workspace_access(
    is_server_admin: bool,
    member_id: &str,
    owner_id: Option<&str>,
    default_role: &str,
    invited: bool,
    role_override: Option<&str>,
    write: bool,
) -> Result<Role> {
    if is_server_admin || owner_id == Some(member_id) {
        return Ok(Role::Editor);
    }
    if !invited {
        return Err(Error::new(StatusCode::NOT_FOUND));
    }
    let resolved = match role_override {
        Some(text) => role(text)?,
        None => role(default_role)?,
    };
    if write && resolved != Role::Editor {
        return Err(Error::new(StatusCode::FORBIDDEN));
    }
    Ok(resolved)
}

pub struct WorkspaceAdminRow {
    pub revision: i64,
    pub name: String,
    pub owner_id: Option<String>,
    pub default_role: String,
}

pub(crate) async fn require_workspace_admin(
    db: &mut sqlx::PgConnection,
    actor: Actor<'_>,
    id: &str,
) -> Result<WorkspaceAdminRow> {
    if !crate::api::valid_id(id) {
        return Err(Error::new(StatusCode::NOT_FOUND));
    }
    require_password_current(actor.must_change_password)?;
    let row = sqlx::query_as::<_, (i64, String, Option<String>, String, bool)>(
        "SELECT w.revision, w.name, w.owner_id, w.default_role,
                (a.member_id IS NOT NULL) AS invited
         FROM workspaces w
         LEFT JOIN memberships a ON a.workspace_id = w.id AND a.member_id = $2
         WHERE w.id = $1 AND NOT w.archived FOR UPDATE OF w",
    )
    .bind(id)
    .bind(actor.member_id)
    .fetch_optional(&mut *db)
    .await?
    .ok_or(Error::new(StatusCode::NOT_FOUND))?;
    let (revision, name, owner_id, default_role, invited) = row;
    if !(actor.is_server_admin || owner_id.as_deref() == Some(actor.member_id)) {
        return Err(if invited {
            Error::new(StatusCode::FORBIDDEN)
        } else {
            Error::new(StatusCode::NOT_FOUND)
        });
    }
    Ok(WorkspaceAdminRow {
        revision,
        name,
        owner_id,
        default_role,
    })
}

impl Session {
    pub async fn workspace(&mut self, id: &str, write: bool) -> Result<i64> {
        // Readers see a consistent revision and item set. Writers also exclude other
        // mutations while checking operation IDs, parents and folder contents.
        if !crate::api::valid_id(id) {
            return Err(Error::new(StatusCode::NOT_FOUND));
        }
        require_password_current(self.must_change_password)?;
        let locks = if write {
            "FOR UPDATE OF w"
        } else {
            "FOR SHARE OF w"
        };
        let row =
            sqlx::query_as::<_, (i64, Option<String>, String, Option<String>, bool)>(&format!(
                "SELECT w.revision, w.owner_id, w.default_role, a.role,
                        (a.member_id IS NOT NULL) AS invited
                 FROM workspaces w
                 LEFT JOIN memberships a ON a.workspace_id = w.id AND a.member_id = $2
                 WHERE w.id = $1 AND NOT w.archived {locks}"
            ))
            .bind(id)
            .bind(&self.member)
            .fetch_optional(&mut *self.tx)
            .await?
            .ok_or(Error::new(StatusCode::NOT_FOUND))?;
        let (revision, owner_id, default_role, role_override, invited) = row;
        resolve_workspace_access(
            self.is_server_admin,
            &self.member,
            owner_id.as_deref(),
            &default_role,
            invited,
            role_override.as_deref(),
            write,
        )?;
        Ok(revision)
    }
}

/// Mint a non-expiring desktop session key, keeping at most 20 active sessions per member.
/// Returns `(key_id, bearer_token)`.
pub async fn mint_session_token(
    db: &mut sqlx::PgConnection,
    member_id: &str,
) -> Result<(String, String)> {
    sqlx::query(
        "UPDATE api_keys SET revoked = true
         WHERE member_id = $1 AND kind = 'session' AND NOT revoked
           AND id NOT IN (
             SELECT id FROM api_keys
             WHERE member_id = $1 AND kind = 'session' AND NOT revoked
             ORDER BY last_used_at DESC NULLS LAST, id DESC LIMIT 19
           )",
    )
    .bind(member_id)
    .execute(&mut *db)
    .await?;
    let id = uuid::Uuid::new_v4().to_string();
    let token = crate::credentials::token().map_err(|_| Error::INTERNAL)?;
    let bearer = format!("{id}.{token}");
    let now =
        sqlx::query_scalar::<_, i64>("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint")
            .fetch_one(&mut *db)
            .await?;
    sqlx::query(
        "INSERT INTO api_keys (id, member_id, verifier, expires_at, kind, last_used_at, created_at)
         VALUES ($1, $2, $3, NULL, 'session', $4, $4)",
    )
    .bind(&id)
    .bind(member_id)
    .bind(crate::credentials::sha256(&bearer))
    .bind(now)
    .execute(&mut *db)
    .await?;
    Ok((id, bearer))
}
