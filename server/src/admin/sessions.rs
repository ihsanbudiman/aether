use super::{Admin, ClientIp, Error, Payload, Result, audit, credentials as creds, name, now};
use crate::limits::SlidingReservation;
use crate::{auth, credentials as shared_creds};
use axum::{
    Json,
    extract::{Extension, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{PgConnection, Postgres, Transaction};
use std::{net::IpAddr, time::Instant};

const COOKIE: &str = "aether_admin";
const ANON_TTL: i64 = 60 * 60;
const SESSION_TTL: i64 = 7 * 24 * 60 * 60;

type Tx = Transaction<'static, Postgres>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SessionKind {
    Admin,
    Member,
}

impl SessionKind {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Member => "member",
        }
    }

    fn from_db(text: &str) -> Option<Self> {
        match text {
            "admin" => Some(Self::Admin),
            "member" => Some(Self::Member),
            _ => None,
        }
    }
}

pub(super) struct WebSession {
    pub kind: SessionKind,
    pub member_id: String,
    pub name: String,
    pub email: Option<String>,
    /// `admin_account.username` for Admin sessions; `email` (fallback `name`) for Member sessions.
    pub username: String,
    pub is_server_admin: bool,
    pub must_change_password: bool,
}

impl WebSession {
    pub(super) fn actor(&self) -> &str {
        match self.kind {
            SessionKind::Admin => &self.username,
            SessionKind::Member => &self.member_id,
        }
    }

    pub(super) fn domain_actor(&self) -> auth::Actor<'_> {
        auth::Actor {
            member_id: &self.member_id,
            is_server_admin: self.is_server_admin,
            must_change_password: self.must_change_password,
        }
    }
}

pub(super) fn cookie(headers: &HeaderMap) -> Option<&str> {
    let mut found = None;
    for header in headers.get_all(header::COOKIE) {
        for pair in header.to_str().ok()?.split(';') {
            if let Some((key, value)) = pair.trim().split_once('=')
                && key == COOKIE
            {
                if found.is_some()
                    || value.len() != 43
                    || !value
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
                {
                    return None;
                }
                found = Some(value);
            }
        }
    }
    found
}

fn verifier(headers: &HeaderMap) -> Result<Vec<u8>> {
    Ok(creds::sha256(cookie(headers).ok_or(Error::SESSION)?))
}

fn cookie_response(body: Value, token: &str, age: i64, secure: bool) -> Response {
    let secure_attr = if secure { "; Secure" } else { "" };
    let cookie =
        format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict{secure_attr}; Max-Age={age}");
    ([(header::SET_COOKIE, cookie)], Json(body)).into_response()
}

fn next_window(start: i64, used: i32, limit: i32, at: i64) -> Result<(i64, i32)> {
    if at >= start + 60 {
        Ok((at, 1))
    } else if used < limit {
        Ok((start, used + 1))
    } else {
        Err(Error::LIMITED)
    }
}

async fn limit(db: &mut PgConnection, scope: &str, maximum: i32) -> Result<()> {
    let (start, attempts) = sqlx::query_as(
        "SELECT started_at, attempts FROM admin_limits WHERE scope = $1 FOR UPDATE NOWAIT",
    )
    .bind(scope)
    .fetch_one(&mut *db)
    .await?;
    let (start, attempts) = next_window(start, attempts, maximum, now())?;
    sqlx::query("UPDATE admin_limits SET started_at = $2, attempts = $3 WHERE scope = $1")
        .bind(scope)
        .bind(start)
        .bind(attempts)
        .execute(db)
        .await?;
    Ok(())
}

async fn mint(db: &mut PgConnection, identity: Option<(&str, SessionKind)>) -> Result<String> {
    let token = creds::token()?;
    let at = now();
    let authenticated = identity.is_some();
    let ttl = if authenticated { SESSION_TTL } else { ANON_TTL };
    sqlx::query("DELETE FROM admin_sessions WHERE expires_at <= $1")
        .bind(at)
        .execute(&mut *db)
        .await?;
    sqlx::query(
        "INSERT INTO admin_sessions
            (verifier, authenticated, expires_at, verified_until, member_id, kind)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(creds::sha256(&token))
    .bind(authenticated)
    .bind(at + ttl)
    .bind(if authenticated { at + ttl } else { 0 })
    .bind(identity.map(|(member_id, _)| member_id))
    .bind(identity.map(|(_, kind)| kind.as_str()))
    .execute(db)
    .await?;
    Ok(token)
}

async fn rotate(
    mut tx: Tx,
    headers: &HeaderMap,
    secure: bool,
    identity: Option<(&str, SessionKind)>,
    body: Value,
) -> Result<Response> {
    sqlx::query("DELETE FROM admin_sessions WHERE verifier = $1")
        .bind(verifier(headers)?)
        .execute(&mut *tx)
        .await?;
    let token = mint(&mut tx, identity).await?;
    let age = if identity.is_some() {
        SESSION_TTL
    } else {
        ANON_TTL
    };
    tx.commit().await?;
    Ok(cookie_response(body, &token, age, secure))
}

fn check_password(password: &str) -> Result<()> {
    if !(8..=256).contains(&password.len()) {
        return Err(Error::new(
            StatusCode::BAD_REQUEST,
            "Password must be between 8 and 256 characters.",
        ));
    }
    Ok(())
}

#[derive(sqlx::FromRow)]
struct SessionRow {
    authenticated: bool,
    kind: Option<String>,
    member_id: Option<String>,
    name: Option<String>,
    email: Option<String>,
    is_server_admin: Option<bool>,
    must_change_password: Option<bool>,
    disabled: Option<bool>,
    admin_username: Option<String>,
}

#[derive(sqlx::FromRow)]
struct AuthRow {
    kind: Option<String>,
    member_id: String,
    name: String,
    email: Option<String>,
    is_server_admin: bool,
    must_change_password: bool,
    disabled: bool,
    admin_username: Option<String>,
}

pub(super) async fn session(State(admin): State<Admin>, headers: HeaderMap) -> Result<Response> {
    let mut tx = admin.pool.begin().await?;
    let account: Option<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT a.username, a.member_id, m.email FROM admin_account a
         LEFT JOIN members m ON m.id = a.member_id WHERE a.singleton",
    )
    .fetch_optional(&mut *tx)
    .await?;
    let mut fresh_cookie = false;
    let mut authenticated = false;
    let mut kind: Option<SessionKind> = None;
    let mut member_id = String::new();
    let mut display_name = String::new();
    let mut username = String::new();
    let mut email = String::new();
    let mut is_server_admin = false;
    let mut must_change_password = false;

    let existing = if let Some(token) = cookie(&headers) {
        let row = sqlx::query_as::<_, SessionRow>(
            "SELECT s.authenticated, s.kind, s.member_id, m.name, m.email, m.is_server_admin,
                    m.must_change_password, m.disabled, a.username AS admin_username
             FROM admin_sessions s
             LEFT JOIN members m ON m.id = s.member_id
             LEFT JOIN admin_account a ON a.singleton AND a.member_id = m.id
             WHERE s.verifier = $1 AND s.expires_at > $2",
        )
        .bind(creds::sha256(token))
        .bind(now())
        .fetch_optional(&mut *tx)
        .await?;
        match row {
            None => {
                fresh_cookie = true;
                None
            }
            Some(row) if !row.authenticated => Some(token.to_owned()),
            Some(row) => {
                let parsed = row.kind.as_deref().and_then(SessionKind::from_db);
                let valid = account.is_some()
                    && row.member_id.is_some()
                    && !row.disabled.unwrap_or(true)
                    && match parsed {
                        Some(SessionKind::Admin) => {
                            row.is_server_admin == Some(true) && row.admin_username.is_some()
                        }
                        Some(SessionKind::Member) => row.is_server_admin == Some(false),
                        None => false,
                    };
                if !valid {
                    sqlx::query("DELETE FROM admin_sessions WHERE verifier = $1")
                        .bind(creds::sha256(token))
                        .execute(&mut *tx)
                        .await?;
                    fresh_cookie = true;
                    None
                } else {
                    authenticated = true;
                    let session_kind = parsed.expect("validated above");
                    kind = Some(session_kind);
                    member_id = row.member_id.unwrap_or_default();
                    display_name = row.name.unwrap_or_default();
                    email = row.email.unwrap_or_default();
                    is_server_admin = session_kind == SessionKind::Admin;
                    must_change_password = row.must_change_password.unwrap_or(false);
                    username = match session_kind {
                        SessionKind::Admin => row.admin_username.unwrap_or_default(),
                        SessionKind::Member => {
                            if email.is_empty() {
                                display_name.clone()
                            } else {
                                email.clone()
                            }
                        }
                    };
                    Some(token.to_owned())
                }
            }
        }
    } else {
        fresh_cookie = true;
        None
    };
    let token = if let Some(token) = existing {
        token
    } else {
        limit(&mut tx, "session", 120).await?;
        let token = mint(&mut tx, None).await?;
        fresh_cookie = true;
        token
    };
    tx.commit().await?;
    let body = json!({
        "setup_required": account.is_none(),
        "authenticated": authenticated,
        "kind": kind.map(SessionKind::as_str),
        "is_server_admin": authenticated && is_server_admin,
        "must_change_password": authenticated && must_change_password,
        "member_id": if authenticated { member_id } else { String::new() },
        "display_name": if authenticated { display_name } else { String::new() },
        "username": if authenticated { username } else { String::new() },
        "email": if authenticated { email } else { String::new() },
        "server_name": admin.server_name(),
        "csrf": creds::csrf(&token),
    });
    Ok(if fresh_cookie {
        cookie_response(body, &token, ANON_TTL, admin.secure(&headers))
    } else {
        Json(body).into_response()
    })
}

pub(super) async fn require_session(
    db: &mut PgConnection,
    headers: &HeaderMap,
) -> Result<WebSession> {
    let row = sqlx::query_as::<_, AuthRow>(
        "SELECT s.kind, m.id AS member_id, m.name, m.email, m.is_server_admin,
                m.must_change_password, m.disabled, a.username AS admin_username
         FROM admin_sessions s
         JOIN members m ON m.id = s.member_id
         LEFT JOIN admin_account a ON a.singleton AND a.member_id = m.id
         WHERE s.verifier = $1 AND s.authenticated AND s.expires_at > $2",
    )
    .bind(verifier(headers)?)
    .bind(now())
    .fetch_optional(db)
    .await?
    .ok_or(Error::SESSION)?;
    if row.disabled {
        return Err(Error::SESSION);
    }
    let kind = row
        .kind
        .as_deref()
        .and_then(SessionKind::from_db)
        .ok_or(Error::SESSION)?;
    match kind {
        SessionKind::Admin => {
            let username = row.admin_username.ok_or(Error::SESSION)?;
            if !row.is_server_admin {
                return Err(Error::SESSION);
            }
            Ok(WebSession {
                kind,
                member_id: row.member_id,
                name: row.name,
                email: row.email,
                username,
                is_server_admin: true,
                must_change_password: row.must_change_password,
            })
        }
        SessionKind::Member => {
            if row.is_server_admin {
                return Err(Error::SESSION);
            }
            let username = row.email.clone().unwrap_or_else(|| row.name.clone());
            Ok(WebSession {
                kind,
                member_id: row.member_id,
                name: row.name,
                email: row.email,
                username,
                is_server_admin: false,
                must_change_password: row.must_change_password,
            })
        }
    }
}

pub(super) async fn require_active_session(
    db: &mut PgConnection,
    headers: &HeaderMap,
) -> Result<WebSession> {
    let session = require_session(db, headers).await?;
    if session.must_change_password {
        return Err(Error::PASSWORD_CHANGE_REQUIRED);
    }
    Ok(session)
}

pub(super) async fn require_admin(
    db: &mut PgConnection,
    headers: &HeaderMap,
) -> Result<WebSession> {
    let session = require_session(db, headers).await?;
    if session.kind != SessionKind::Admin || !session.is_server_admin {
        return Err(Error::ADMIN_ONLY);
    }
    if session.must_change_password {
        return Err(Error::PASSWORD_CHANGE_REQUIRED);
    }
    Ok(session)
}

pub(super) async fn authorize_change(admin: &Admin, headers: &HeaderMap) -> Result<(Tx, String)> {
    let mut tx = admin.pool.begin().await?;
    let session = require_admin(&mut tx, headers).await?;
    Ok((tx, session.actor().to_owned()))
}

/// Verify the admin session in a short transaction before expensive work such as Argon2 hashing.
pub(super) async fn check_admin(admin: &Admin, headers: &HeaderMap) -> Result<()> {
    let mut tx = admin.pool.begin().await?;
    require_admin(&mut tx, headers).await?;
    tx.commit().await?;
    Ok(())
}

async fn anonymous_session(admin: &Admin, headers: &HeaderMap) -> Result<Tx> {
    let mut tx = admin.pool.begin().await?;
    let authenticated: Option<bool> = sqlx::query_scalar(
        "SELECT authenticated FROM admin_sessions
         WHERE verifier = $1 AND expires_at > $2 FOR UPDATE NOWAIT",
    )
    .bind(verifier(headers)?)
    .bind(now())
    .fetch_optional(&mut *tx)
    .await?;
    if authenticated != Some(false) {
        return Err(Error::SESSION);
    }
    Ok(tx)
}

fn record_login_failure(admin: &Admin, identifier: &str, ip: IpAddr) -> Result<()> {
    admin
        .limits
        .lock()
        .map_err(|_| Error::INTERNAL)?
        .login_failures
        .record_failure(identifier, ip, Instant::now());
    Ok(())
}

fn clear_login_failures(
    admin: &Admin,
    identifier: &str,
    ip: IpAddr,
    member_id: Option<&str>,
    reservation: Option<SlidingReservation>,
) -> Result<()> {
    admin
        .limits
        .lock()
        .map_err(|_| Error::INTERNAL)?
        .login_failures
        .record_success(identifier, ip, member_id, reservation, Instant::now())
        .map_err(|_| Error::INTERNAL)
}

fn release_login_backstop(
    admin: &Admin,
    member_id: Option<&str>,
    reservation: Option<SlidingReservation>,
) -> Result<()> {
    admin
        .limits
        .lock()
        .map_err(|_| Error::INTERNAL)?
        .login_failures
        .release_backstop(member_id, reservation, Instant::now())
        .map_err(|_| Error::INTERNAL)
}

fn refund_login_attempt(admin: &Admin, ip: IpAddr, window: Instant) -> Result<()> {
    admin
        .limits
        .lock()
        .map_err(|_| Error::INTERNAL)?
        .login_attempts
        .refund(&ip, window);
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Setup {
    email: Option<String>,
    username: Option<String>,
    name: Option<String>,
    password: String,
    server_name: Option<String>,
}

pub(super) async fn setup(
    State(admin): State<Admin>,
    Extension(client): Extension<ClientIp>,
    headers: HeaderMap,
    body: Payload<Setup>,
) -> Result<Response> {
    let Json(Setup {
        email,
        username,
        name: display_name,
        password,
        server_name,
    }) = body?;
    let (login_username, email_value, default_member_name) = if let Some(raw) = email {
        let email = shared_creds::normalize_email(&raw)
            .ok_or_else(|| Error::new(StatusCode::BAD_REQUEST, "Use a valid email address."))?;
        (
            email.clone(),
            Some(email.clone()),
            shared_creds::default_name_from_email(&email),
        )
    } else {
        let raw = username
            .ok_or_else(|| Error::new(StatusCode::BAD_REQUEST, "Enter an email address."))?;
        if let Some(email) = shared_creds::normalize_email(&raw) {
            (
                email.clone(),
                Some(email.clone()),
                shared_creds::default_name_from_email(&email),
            )
        } else {
            let legacy = shared_creds::normalize_name(&raw)
                .ok_or_else(|| Error::new(StatusCode::BAD_REQUEST, "Use a valid email address."))?;
            (legacy.clone(), None, legacy)
        }
    };
    let member_name = match display_name.as_deref() {
        Some(raw) => shared_creds::normalize_name(raw).ok_or_else(|| {
            Error::new(
                StatusCode::BAD_REQUEST,
                "Use a name with 1 to 128 characters.",
            )
        })?,
        None => default_member_name,
    };
    check_password(&password)?;
    let custom_name = match server_name.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(name(raw)?.to_owned()),
        _ => None,
    };
    let limit_tx = anonymous_session(&admin, &headers).await?;
    admin
        .limits
        .lock()
        .map_err(|_| Error::INTERNAL)?
        .setup_attempts
        .reserve(client.0, Instant::now())
        .map_err(|_| Error::LIMITED)?;
    limit_tx.commit().await?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM admin_account WHERE singleton)")
            .fetch_one(&admin.pool)
            .await?;
    if exists {
        let mut tx = admin.pool.begin().await?;
        audit(&mut tx, "anonymous", "setup", "admin", "denied").await?;
        tx.commit().await?;
        return Err(Error::new(
            StatusCode::FORBIDDEN,
            "An admin account already exists. Sign in instead.",
        ));
    }
    let hash = creds::hash_password(password).await?;
    let mut tx = admin.pool.begin().await?;
    let created = shared_creds::create_initial_admin(
        &mut tx,
        &login_username,
        email_value.as_deref(),
        &member_name,
        &hash,
        custom_name.as_deref(),
    )
    .await
    .map_err(Error::from)?;
    let Some(member_id) = created else {
        audit(&mut tx, "anonymous", "setup", "admin", "denied").await?;
        tx.commit().await?;
        return Err(Error::new(
            StatusCode::FORBIDDEN,
            "An admin account already exists. Sign in instead.",
        ));
    };
    audit(&mut tx, &login_username, "setup", "admin", "ok").await?;
    let secure = admin.secure(&headers);
    let response = rotate(
        tx,
        &headers,
        secure,
        Some((&member_id, SessionKind::Admin)),
        json!({}),
    )
    .await?;
    if let Some(server_name) = custom_name {
        admin.set_server_name(server_name);
    }
    admin.set_setup_complete();
    Ok(response)
}

#[derive(sqlx::FromRow)]
struct LoginCandidate {
    id: String,
    email: Option<String>,
    password_hash: Option<String>,
    is_server_admin: bool,
    disabled: bool,
    admin_password_hash: Option<String>,
}

#[derive(sqlx::FromRow)]
struct LoginMember {
    id: String,
    password_hash: Option<String>,
    is_server_admin: bool,
    disabled: bool,
}

#[derive(sqlx::FromRow)]
struct AdminLoginRow {
    username: String,
    password_hash: String,
    totp_secret: Option<Vec<u8>>,
    last_step: i64,
    recovery_hashes: Vec<Vec<u8>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Login {
    email: Option<String>,
    username: Option<String>,
    password: String,
    otp: Option<String>,
}

async fn denied_login(
    admin: &Admin,
    db: &mut PgConnection,
    failure_key: &str,
    ip: IpAddr,
) -> Result<()> {
    record_login_failure(admin, failure_key, ip)?;
    audit(db, "anonymous", "login", "account", "denied").await?;
    Ok(())
}

pub(super) async fn login(
    State(admin): State<Admin>,
    Extension(client): Extension<ClientIp>,
    headers: HeaderMap,
    body: Payload<Login>,
) -> Result<Response> {
    let Json(Login {
        email,
        username,
        password,
        otp,
    }) = body?;
    let identifier = email.or(username).unwrap_or_default();
    let identifier = identifier.trim().to_owned();
    let mut tx = anonymous_session(&admin, &headers).await?;
    let attempt_window = admin
        .limits
        .lock()
        .map_err(|_| Error::INTERNAL)?
        .login_attempts
        .reserve(client.0, Instant::now())
        .map_err(|_| Error::LIMITED)?;
    let candidate = sqlx::query_as::<_, LoginCandidate>(
        "SELECT m.id, m.email, m.password_hash, m.is_server_admin, m.disabled,
                a.password_hash AS admin_password_hash
         FROM members m
         LEFT JOIN admin_account a ON a.singleton AND a.member_id = m.id
         WHERE lower(m.email) = lower($1)
            OR (m.is_server_admin
                AND (lower(a.username) = lower($1)
                     OR (m.email IS NULL AND lower(m.name) = lower($1))))
         ORDER BY (lower(m.email) = lower($1)) DESC, m.is_server_admin DESC
         LIMIT 1",
    )
    .bind(&identifier)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    let failure_key = candidate
        .as_ref()
        .and_then(|candidate| candidate.email.as_deref())
        .unwrap_or(&identifier)
        .trim()
        .to_ascii_lowercase();
    let backstop_member = candidate.as_ref().map(|candidate| candidate.id.clone());
    let Some(reservation) = admin
        .limits
        .lock()
        .map_err(|_| Error::INTERNAL)?
        .login_failures
        .reserve(
            &failure_key,
            client.0,
            backstop_member.as_deref(),
            Instant::now(),
        )
        .map_err(|_| Error::INTERNAL)?
    else {
        return Err(Error::LIMITED);
    };
    let backstop_reservation = reservation.backstop;
    let effective_hash = candidate.as_ref().and_then(|candidate| {
        if candidate.disabled {
            return None;
        }
        if candidate.is_server_admin {
            candidate
                .admin_password_hash
                .clone()
                .or_else(|| candidate.password_hash.clone())
        } else {
            candidate.password_hash.clone()
        }
    });
    let password_ok = match effective_hash.clone() {
        Some(hash) => creds::verify_password(password, hash).await?,
        None => {
            shared_creds::dummy_verify_password(password).await;
            false
        }
    };
    if !password_ok {
        let mut audit_tx = admin.pool.begin().await?;
        denied_login(&admin, &mut audit_tx, &failure_key, client.0).await?;
        audit_tx.commit().await?;
        return Err(Error::new(
            StatusCode::UNAUTHORIZED,
            "Invalid email or password.",
        ));
    }
    let candidate = candidate.expect("verified password implies candidate");
    let verified_hash = effective_hash.expect("verified password implies hash");
    let mut tx = admin.pool.begin().await?;
    let current = sqlx::query_as::<_, LoginMember>(
        "SELECT id, password_hash, is_server_admin, disabled
         FROM members WHERE id = $1 FOR UPDATE NOWAIT",
    )
    .bind(&candidate.id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(current) = current else {
        denied_login(&admin, &mut tx, &failure_key, client.0).await?;
        tx.commit().await?;
        return Err(Error::new(
            StatusCode::UNAUTHORIZED,
            "Invalid email or password.",
        ));
    };
    if current.disabled
        || current.password_hash.as_deref() != Some(verified_hash.as_str())
        || current.is_server_admin != candidate.is_server_admin
    {
        denied_login(&admin, &mut tx, &failure_key, client.0).await?;
        tx.commit().await?;
        return Err(Error::new(
            StatusCode::UNAUTHORIZED,
            "Invalid email or password.",
        ));
    }
    let mut result = json!({});
    let (kind, actor) = if current.is_server_admin {
        let admin_row = sqlx::query_as::<_, AdminLoginRow>(
            "SELECT username, password_hash, totp_secret, last_step, recovery_hashes
             FROM admin_account WHERE singleton AND member_id = $1 FOR UPDATE NOWAIT",
        )
        .bind(&current.id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(admin_row) = admin_row else {
            denied_login(&admin, &mut tx, &failure_key, client.0).await?;
            tx.commit().await?;
            return Err(Error::new(
                StatusCode::UNAUTHORIZED,
                "Invalid email or password.",
            ));
        };
        if admin_row.password_hash != verified_hash {
            denied_login(&admin, &mut tx, &failure_key, client.0).await?;
            tx.commit().await?;
            return Err(Error::new(
                StatusCode::UNAUTHORIZED,
                "Invalid email or password.",
            ));
        }
        if let Some(seed) = &admin_row.totp_secret {
            let code = otp.as_deref().map(str::trim).unwrap_or("");
            if code.is_empty() {
                tx.commit().await?;
                release_login_backstop(&admin, backstop_member.as_deref(), backstop_reservation)?;
                refund_login_attempt(&admin, client.0, attempt_window)?;
                return Err(Error::mfa_required());
            }
            if let Some(step) = creds::unused_step(seed, admin_row.last_step, now(), code) {
                sqlx::query("UPDATE admin_account SET last_step = $1 WHERE singleton")
                    .bind(step)
                    .execute(&mut *tx)
                    .await?;
            } else if let Some(remaining) =
                creds::consume_recovery(&admin_row.recovery_hashes, code)
            {
                let count = remaining.len();
                sqlx::query("UPDATE admin_account SET recovery_hashes = $1 WHERE singleton")
                    .bind(remaining)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query("DELETE FROM admin_sessions WHERE authenticated AND member_id = $1")
                    .bind(&current.id)
                    .execute(&mut *tx)
                    .await?;
                audit(&mut tx, &admin_row.username, "recovery", "admin", "ok").await?;
                result = json!({ "recovery_remaining": count });
            } else {
                denied_login(&admin, &mut tx, &failure_key, client.0).await?;
                tx.commit().await?;
                return Err(Error::new(
                    StatusCode::UNAUTHORIZED,
                    "Invalid authenticator or recovery code.",
                ));
            }
        }
        (SessionKind::Admin, admin_row.username)
    } else {
        (SessionKind::Member, current.id.clone())
    };
    clear_login_failures(
        &admin,
        &failure_key,
        client.0,
        backstop_member.as_deref(),
        backstop_reservation,
    )?;
    // Like /v1, a successful sign-in gives its per-IP attempt back, so colleagues
    // sharing an office IP are limited only by failed attempts.
    refund_login_attempt(&admin, client.0, attempt_window)?;
    audit(
        &mut tx,
        &actor,
        "login",
        if kind == SessionKind::Admin {
            "admin"
        } else {
            "member"
        },
        "ok",
    )
    .await?;
    let secure = admin.secure(&headers);
    rotate(tx, &headers, secure, Some((&current.id, kind)), result).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Logout {}

pub(super) async fn logout(
    State(admin): State<Admin>,
    headers: HeaderMap,
    body: Payload<Logout>,
) -> Result<Response> {
    let _ = body?;
    let mut tx = admin.pool.begin().await?;
    let row = sqlx::query_as::<_, (Option<String>, Option<String>)>(
        "SELECT s.kind, s.member_id FROM admin_sessions s
         WHERE s.verifier = $1 AND s.authenticated AND s.expires_at > $2 FOR UPDATE",
    )
    .bind(verifier(&headers)?)
    .bind(now())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Error::SESSION)?;
    let kind = row
        .0
        .as_deref()
        .and_then(SessionKind::from_db)
        .ok_or(Error::SESSION)?;
    let member_id = row.1.ok_or(Error::SESSION)?;
    let actor = match kind {
        SessionKind::Admin => sqlx::query_scalar::<_, String>(
            "SELECT username FROM admin_account WHERE singleton AND member_id = $1",
        )
        .bind(&member_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(Error::SESSION)?,
        SessionKind::Member => member_id,
    };
    sqlx::query("DELETE FROM admin_sessions WHERE verifier = $1")
        .bind(verifier(&headers)?)
        .execute(&mut *tx)
        .await?;
    audit(
        &mut tx,
        &actor,
        "logout",
        if kind == SessionKind::Admin {
            "admin"
        } else {
            "account"
        },
        "ok",
    )
    .await?;
    tx.commit().await?;
    Ok(cookie_response(json!({}), "", 0, admin.secure(&headers)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct UpdateAccount {
    current_password: String,
    username: Option<String>,
    email: Option<String>,
    name: Option<String>,
    new_password: Option<String>,
}

pub(super) async fn update_account(
    State(admin): State<Admin>,
    headers: HeaderMap,
    body: Payload<UpdateAccount>,
) -> Result<Response> {
    let Json(UpdateAccount {
        current_password,
        username,
        email,
        name,
        new_password,
    }) = body?;
    let next_username = match username.as_deref() {
        Some(raw) => Some(shared_creds::normalize_name(raw).ok_or_else(|| {
            Error::new(
                StatusCode::BAD_REQUEST,
                "Use a username with 1 to 128 characters.",
            )
        })?),
        None => None,
    };
    let email_update = match email.as_deref() {
        Some(raw) if raw.trim().is_empty() => Some(None),
        Some(raw) => Some(Some(shared_creds::normalize_email(raw).ok_or_else(
            || Error::new(StatusCode::BAD_REQUEST, "Use a valid email address."),
        )?)),
        None => None,
    };
    let next_name = match name.as_deref() {
        Some(raw) => Some(shared_creds::normalize_name(raw).ok_or_else(|| {
            Error::new(
                StatusCode::BAD_REQUEST,
                "Use a name with 1 to 128 characters.",
            )
        })?),
        None => None,
    };
    if let Some(ref password) = new_password {
        check_password(password)?;
    }
    if next_username.is_none()
        && email_update.is_none()
        && next_name.is_none()
        && new_password.is_none()
    {
        return Err(Error::new(
            StatusCode::BAD_REQUEST,
            "Provide a new username or password to update.",
        ));
    }
    let (mut check_tx, _) = authorize_change(&admin, &headers).await?;
    limit(&mut check_tx, "step_up", 10).await?;
    let (existing_username, password_hash, member_id, old_email, old_member_name): (
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = sqlx::query_as(
        "SELECT a.username, a.password_hash, a.member_id, m.email, m.name
         FROM admin_account a LEFT JOIN members m ON m.id = a.member_id
         WHERE a.singleton",
    )
    .fetch_one(&mut *check_tx)
    .await?;
    check_tx.commit().await?;
    if !creds::verify_password(current_password, password_hash.clone()).await? {
        let mut tx = admin.pool.begin().await?;
        audit(
            &mut tx,
            &existing_username,
            "account.update",
            "admin",
            "denied",
        )
        .await?;
        tx.commit().await?;
        return Err(Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Current password is incorrect.",
        ));
    }
    let next_hash = match new_password {
        Some(password) => Some(creds::hash_password(password).await?),
        None => None,
    };
    let final_email = match email_update {
        Some(email) => email,
        None => old_email.clone(),
    };
    let final_name = next_name
        .or(old_member_name)
        .unwrap_or_else(|| existing_username.clone());
    let final_username = match next_username {
        Some(username) => username,
        None => {
            if let Some(new_email) = &final_email
                && old_email.as_deref() != Some(new_email.as_str())
                && existing_username.eq_ignore_ascii_case(old_email.as_deref().unwrap_or(""))
            {
                new_email.clone()
            } else {
                existing_username.clone()
            }
        }
    };
    let (mut tx, _) = authorize_change(&admin, &headers).await?;
    let advisory_scope = member_id
        .clone()
        .unwrap_or_else(|| "admin_account".to_owned());
    crate::credentials::advisory_lock(&mut tx, &advisory_scope).await?;
    let (current_hash, current_member_id): (String, Option<String>) = sqlx::query_as(
        "SELECT password_hash, member_id FROM admin_account WHERE singleton FOR UPDATE NOWAIT",
    )
    .fetch_one(&mut *tx)
    .await?;
    if current_hash != password_hash {
        audit(
            &mut tx,
            &existing_username,
            "account.update",
            "admin",
            "denied",
        )
        .await?;
        tx.commit().await?;
        return Err(Error::new(
            StatusCode::CONFLICT,
            "The record was modified. Refresh and try again.",
        ));
    }
    let member_id = match member_id.or(current_member_id) {
        Some(id) => id,
        None => {
            let id = uuid::Uuid::new_v4().to_string();
            sqlx::query(
                "INSERT INTO members (id, name, email, password_hash, disabled, must_change_password, is_server_admin)
                 VALUES ($1, $2, $3, $4, false, false, true)",
            )
            .bind(&id)
            .bind(&final_name)
            .bind(&final_email)
            .bind(&password_hash)
            .execute(&mut *tx)
            .await?;
            sqlx::query("UPDATE admin_account SET member_id = $1 WHERE singleton")
                .bind(&id)
                .execute(&mut *tx)
                .await?;
            id
        }
    };
    if let Some(next_hash) = next_hash {
        sqlx::query("UPDATE admin_account SET username = $1, password_hash = $2 WHERE singleton")
            .bind(&final_username)
            .bind(&next_hash)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE members
             SET name = $2, email = $3, password_hash = $4, must_change_password = false
             WHERE id = $1",
        )
        .bind(&member_id)
        .bind(&final_name)
        .bind(&final_email)
        .bind(&next_hash)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "DELETE FROM admin_sessions
             WHERE authenticated AND member_id = $1 AND verifier <> $2",
        )
        .bind(&member_id)
        .bind(verifier(&headers)?)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE api_keys SET revoked = true
             WHERE member_id = $1 AND kind = 'session' AND NOT revoked",
        )
        .bind(&member_id)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query("UPDATE admin_account SET username = $1 WHERE singleton")
            .bind(&final_username)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE members
             SET name = $2, email = $3, must_change_password = false
             WHERE id = $1",
        )
        .bind(&member_id)
        .bind(&final_name)
        .bind(&final_email)
        .execute(&mut *tx)
        .await?;
    }
    audit(&mut tx, &final_username, "account.update", "admin", "ok").await?;
    let secure = admin.secure(&headers);
    rotate(
        tx,
        &headers,
        secure,
        Some((&member_id, SessionKind::Admin)),
        json!({
            "username": final_username,
            "email": final_email.unwrap_or_default(),
        }),
    )
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PasswordCheck {
    current_password: String,
}

pub(super) async fn start_two_factor(
    State(admin): State<Admin>,
    headers: HeaderMap,
    body: Payload<PasswordCheck>,
) -> Result<Json<Value>> {
    let Json(PasswordCheck { current_password }) = body?;
    let (mut check_tx, actor) = authorize_change(&admin, &headers).await?;
    limit(&mut check_tx, "step_up", 10).await?;
    let (password_hash, enabled): (String, bool) = sqlx::query_as(
        "SELECT password_hash, totp_secret IS NOT NULL FROM admin_account WHERE singleton",
    )
    .fetch_one(&mut *check_tx)
    .await?;
    check_tx.commit().await?;
    if !creds::verify_password(current_password, password_hash).await? {
        let mut tx = admin.pool.begin().await?;
        audit(&mut tx, &actor, "account.2fa.start", "admin", "denied").await?;
        tx.commit().await?;
        return Err(Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Current password is incorrect.",
        ));
    }
    if enabled {
        return Err(Error::new(
            StatusCode::CONFLICT,
            "Two-factor authentication is already enabled.",
        ));
    }
    let (mut tx, _) = authorize_change(&admin, &headers).await?;
    let secret = creds::random::<20>()?;
    sqlx::query("UPDATE admin_sessions SET pending_totp = $1 WHERE verifier = $2")
        .bind(secret.as_slice())
        .bind(verifier(&headers)?)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(json!({ "totp_secret": creds::base32(&secret) })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EnableTwoFactor {
    otp: String,
}

pub(super) async fn enable_two_factor(
    State(admin): State<Admin>,
    headers: HeaderMap,
    body: Payload<EnableTwoFactor>,
) -> Result<Json<Value>> {
    let Json(EnableTwoFactor { otp }) = body?;
    let (mut tx, actor) = authorize_change(&admin, &headers).await?;
    limit(&mut tx, "step_up", 10).await?;
    let pending: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT pending_totp FROM admin_sessions WHERE verifier = $1 FOR UPDATE NOWAIT",
    )
    .bind(verifier(&headers)?)
    .fetch_one(&mut *tx)
    .await?;
    let Some(secret) = pending else {
        return Err(Error::new(
            StatusCode::BAD_REQUEST,
            "Start two-factor setup first.",
        ));
    };
    let Some(step) = creds::unused_step(&secret, -1, now(), &otp) else {
        audit(&mut tx, &actor, "account.2fa.enable", "admin", "denied").await?;
        tx.commit().await?;
        return Err(Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Check the 6-digit code in your authenticator app and try again.",
        ));
    };
    let recovery = creds::RecoverySet::generate()?;
    sqlx::query(
        "UPDATE admin_account
         SET totp_secret = $1, recovery_hashes = $2, last_step = $3
         WHERE singleton",
    )
    .bind(&secret)
    .bind(&recovery.hashes)
    .bind(step)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE admin_sessions SET pending_totp = NULL WHERE verifier = $1")
        .bind(verifier(&headers)?)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "DELETE FROM admin_sessions
         WHERE authenticated AND member_id = (SELECT member_id FROM admin_account WHERE singleton)
           AND verifier <> $1",
    )
    .bind(verifier(&headers)?)
    .execute(&mut *tx)
    .await?;
    audit(&mut tx, &actor, "account.2fa.enable", "admin", "ok").await?;
    tx.commit().await?;
    Ok(Json(json!({ "recovery_codes": recovery.codes })))
}

pub(super) async fn disable_two_factor(
    State(admin): State<Admin>,
    headers: HeaderMap,
    body: Payload<PasswordCheck>,
) -> Result<Json<Value>> {
    let Json(PasswordCheck { current_password }) = body?;
    let (mut check_tx, actor) = authorize_change(&admin, &headers).await?;
    limit(&mut check_tx, "step_up", 10).await?;
    let password_hash: String =
        sqlx::query_scalar("SELECT password_hash FROM admin_account WHERE singleton")
            .fetch_one(&mut *check_tx)
            .await?;
    check_tx.commit().await?;
    if !creds::verify_password(current_password, password_hash).await? {
        let mut tx = admin.pool.begin().await?;
        audit(&mut tx, &actor, "account.2fa.disable", "admin", "denied").await?;
        tx.commit().await?;
        return Err(Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Current password is incorrect.",
        ));
    }
    let (mut tx, _) = authorize_change(&admin, &headers).await?;
    sqlx::query(
        "UPDATE admin_account
         SET totp_secret = NULL, last_step = -1, recovery_hashes = '{}'
         WHERE singleton",
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE admin_sessions SET pending_totp = NULL WHERE verifier = $1")
        .bind(verifier(&headers)?)
        .execute(&mut *tx)
        .await?;
    audit(&mut tx, &actor, "account.2fa.disable", "admin", "ok").await?;
    tx.commit().await?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ChangeOwnPassword {
    current_password: String,
    new_password: String,
    otp: Option<String>,
}

pub(super) async fn change_own_password(
    State(admin): State<Admin>,
    Extension(client): Extension<ClientIp>,
    headers: HeaderMap,
    body: Payload<ChangeOwnPassword>,
) -> Result<Response> {
    let Json(ChangeOwnPassword {
        current_password,
        new_password,
        otp,
    }) = body?;
    if !shared_creds::valid_password(&new_password) {
        return Err(Error::new(
            StatusCode::BAD_REQUEST,
            "Password must be between 8 and 256 characters.",
        ));
    }
    let attempt_window = admin
        .limits
        .lock()
        .map_err(|_| Error::INTERNAL)?
        .password_attempts
        .reserve(client.0, Instant::now())
        .map_err(|_| Error::LIMITED)?;
    let mut tx = admin.pool.begin().await?;
    let session = require_session(&mut tx, &headers).await?;
    let member_id = session.member_id.clone();
    let is_server_admin = session.is_server_admin;
    let kind = session.kind;
    let old_hash: Option<String> =
        sqlx::query_scalar("SELECT password_hash FROM members WHERE id = $1")
            .bind(&member_id)
            .fetch_one(&mut *tx)
            .await?;
    let admin_has_second_factor = if is_server_admin {
        let seed: Option<Option<Vec<u8>>> =
            sqlx::query_scalar("SELECT totp_secret FROM admin_account WHERE member_id = $1")
                .bind(&member_id)
                .fetch_optional(&mut *tx)
                .await?;
        seed.flatten().is_some()
    } else {
        false
    };
    tx.commit().await?;

    let Some(reservation) = admin
        .limits
        .lock()
        .map_err(|_| Error::INTERNAL)?
        .login_failures
        .reserve(&member_id, client.0, Some(&member_id), Instant::now())
        .map_err(|_| Error::INTERNAL)?
    else {
        return Err(Error::LIMITED);
    };
    let backstop_reservation = reservation.backstop;

    if admin_has_second_factor && otp.as_deref().map(str::trim).unwrap_or("").is_empty() {
        let mut audit_tx = admin.pool.begin().await?;
        audit(
            &mut audit_tx,
            &member_id,
            "account.password",
            "account",
            "denied",
        )
        .await?;
        audit_tx.commit().await?;
        release_login_backstop(&admin, Some(&member_id), backstop_reservation)?;
        return Err(Error::mfa_required());
    }
    let Some(old_hash) = old_hash else {
        release_login_backstop(&admin, Some(&member_id), backstop_reservation)?;
        return Err(Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Current password is incorrect.",
        ));
    };
    let valid = creds::verify_password(current_password, old_hash.clone()).await?;
    if !valid {
        record_login_failure(&admin, &member_id, client.0)?;
        let mut audit_tx = admin.pool.begin().await?;
        audit(
            &mut audit_tx,
            &member_id,
            "account.password",
            "account",
            "denied",
        )
        .await?;
        audit_tx.commit().await?;
        return Err(Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Current password is incorrect.",
        ));
    }
    let new_hash = creds::hash_password(new_password).await?;

    let mut tx = admin.pool.begin().await?;
    let session = require_session(&mut tx, &headers).await?;
    if session.member_id != member_id || session.kind != kind {
        tx.rollback().await?;
        release_login_backstop(&admin, Some(&member_id), backstop_reservation)?;
        return Err(Error::SESSION);
    }
    crate::credentials::advisory_lock(&mut tx, &member_id).await?;
    let current_hash: Option<String> =
        sqlx::query_scalar("SELECT password_hash FROM members WHERE id = $1 FOR UPDATE NOWAIT")
            .bind(&member_id)
            .fetch_one(&mut *tx)
            .await?;
    if current_hash.as_deref() != Some(old_hash.as_str()) {
        tx.rollback().await?;
        release_login_backstop(&admin, Some(&member_id), backstop_reservation)?;
        return Err(Error::new(
            StatusCode::CONFLICT,
            "The record was modified. Refresh and try again.",
        ));
    }
    if is_server_admin {
        let admin_row = sqlx::query_as::<_, (String, Option<Vec<u8>>, i64, Vec<Vec<u8>>)>(
            "SELECT password_hash, totp_secret, last_step, recovery_hashes
             FROM admin_account WHERE member_id = $1 FOR UPDATE NOWAIT",
        )
        .bind(&member_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((admin_hash, seed, last_step, recovery_hashes)) = admin_row else {
            tx.rollback().await?;
            release_login_backstop(&admin, Some(&member_id), backstop_reservation)?;
            return Err(Error::SESSION);
        };
        if admin_hash != old_hash {
            tx.rollback().await?;
            release_login_backstop(&admin, Some(&member_id), backstop_reservation)?;
            return Err(Error::new(
                StatusCode::CONFLICT,
                "The record was modified. Refresh and try again.",
            ));
        }
        if let Some(seed) = seed {
            let code = otp.as_deref().map(str::trim).unwrap_or("");
            if let Some(step) = creds::unused_step(&seed, last_step, now(), code) {
                sqlx::query("UPDATE admin_account SET last_step = $1 WHERE member_id = $2")
                    .bind(step)
                    .bind(&member_id)
                    .execute(&mut *tx)
                    .await?;
            } else if let Some(remaining) = creds::consume_recovery(&recovery_hashes, code) {
                sqlx::query("UPDATE admin_account SET recovery_hashes = $1 WHERE member_id = $2")
                    .bind(remaining)
                    .bind(&member_id)
                    .execute(&mut *tx)
                    .await?;
            } else {
                tx.rollback().await?;
                record_login_failure(&admin, &member_id, client.0)?;
                let mut audit_tx = admin.pool.begin().await?;
                audit(
                    &mut audit_tx,
                    &member_id,
                    "account.password",
                    "account",
                    "denied",
                )
                .await?;
                audit_tx.commit().await?;
                return Err(Error::new(
                    StatusCode::UNAUTHORIZED,
                    "Invalid authenticator or recovery code.",
                ));
            }
        }
    }
    let updated = sqlx::query(
        "UPDATE members SET password_hash = $1, must_change_password = false
         WHERE id = $2 AND password_hash = $3",
    )
    .bind(&new_hash)
    .bind(&member_id)
    .bind(&old_hash)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() != 1 {
        tx.rollback().await?;
        release_login_backstop(&admin, Some(&member_id), backstop_reservation)?;
        return Err(Error::new(
            StatusCode::CONFLICT,
            "The record was modified. Refresh and try again.",
        ));
    }
    if is_server_admin {
        let updated_admin = sqlx::query(
            "UPDATE admin_account SET password_hash = $1
             WHERE member_id = $2 AND password_hash = $3",
        )
        .bind(&new_hash)
        .bind(&member_id)
        .bind(&old_hash)
        .execute(&mut *tx)
        .await?;
        if updated_admin.rows_affected() != 1 {
            tx.rollback().await?;
            release_login_backstop(&admin, Some(&member_id), backstop_reservation)?;
            return Err(Error::new(
                StatusCode::CONFLICT,
                "The record was modified. Refresh and try again.",
            ));
        }
    }
    sqlx::query(
        "DELETE FROM admin_sessions
         WHERE authenticated AND member_id = $1 AND verifier <> $2",
    )
    .bind(&member_id)
    .bind(verifier(&headers)?)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE api_keys SET revoked = true
         WHERE member_id = $1 AND kind = 'session' AND NOT revoked",
    )
    .bind(&member_id)
    .execute(&mut *tx)
    .await?;
    audit(&mut tx, &member_id, "account.password", "account", "ok").await?;
    clear_login_failures(
        &admin,
        &member_id,
        client.0,
        Some(&member_id),
        backstop_reservation,
    )?;
    if let Ok(mut limits) = admin.limits.lock() {
        limits.password_attempts.refund(&client.0, attempt_window);
    }
    let secure = admin.secure(&headers);
    rotate(
        tx,
        &headers,
        secure,
        Some((&member_id, kind)),
        json!({ "must_change_password": false }),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budgets_stop_attempts_even_when_the_clock_moves_backwards() {
        assert_eq!(next_window(100, 9, 10, 159), Ok((100, 10)));
        assert_eq!(next_window(100, 10, 10, 159), Err(Error::LIMITED));
        assert_eq!(next_window(100, 10, 10, 99), Err(Error::LIMITED));
        assert_eq!(next_window(100, 10, 10, 160), Ok((160, 1)));
    }

    #[test]
    fn unknown_identifiers_never_touch_the_member_backstop() {
        let start = Instant::now();
        let mut failures = crate::limits::LoginFailures::new();
        for i in 0..120u32 {
            let ip = IpAddr::from(std::net::Ipv4Addr::from(0xC6336400u32 + i));
            assert!(
                failures
                    .reserve("junk-name", ip, None, start)
                    .unwrap()
                    .is_some()
            );
            failures.record_failure("junk-name", ip, start);
        }
        assert!(
            failures
                .reserve(
                    "admin@example.com",
                    IpAddr::from(std::net::Ipv4Addr::from(0xC6336400u32 + 500)),
                    Some("admin-member"),
                    start
                )
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn cookies_set_secure_flag_for_https_and_omit_for_local_http() {
        let token = creds::token().unwrap();
        let https = cookie_response(json!({}), &token, SESSION_TTL, true);
        assert_eq!(
            https.headers()[header::SET_COOKIE].to_str().unwrap(),
            format!(
                "aether_admin={token}; Path=/; HttpOnly; SameSite=Strict; Secure; Max-Age=604800"
            )
        );
        let http = cookie_response(json!({}), &token, SESSION_TTL, false);
        assert_eq!(
            http.headers()[header::SET_COOKIE].to_str().unwrap(),
            format!("aether_admin={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age=604800")
        );
        let clear = cookie_response(json!({}), "", 0, true);
        assert!(
            clear.headers()[header::SET_COOKIE]
                .to_str()
                .unwrap()
                .ends_with("Max-Age=0")
        );
    }
}
