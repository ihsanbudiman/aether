use super::{Admin, Error, Payload, Result, audit, credentials as creds, name, now};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{PgConnection, Postgres, Transaction};

const COOKIE: &str = "aether_admin";
const ANON_TTL: i64 = 60 * 60;
const SESSION_TTL: i64 = 7 * 24 * 60 * 60;

type Tx = Transaction<'static, Postgres>;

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

async fn mint(db: &mut PgConnection, authenticated: bool) -> Result<String> {
    let token = creds::token()?;
    let at = now();
    let ttl = if authenticated { SESSION_TTL } else { ANON_TTL };
    sqlx::query("DELETE FROM admin_sessions WHERE expires_at <= $1")
        .bind(at)
        .execute(&mut *db)
        .await?;
    sqlx::query(
        "INSERT INTO admin_sessions (verifier, authenticated, expires_at, verified_until)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(creds::sha256(&token))
    .bind(authenticated)
    .bind(at + ttl)
    .bind(if authenticated { at + ttl } else { 0 })
    .execute(db)
    .await?;
    Ok(token)
}

async fn rotate(
    mut tx: Tx,
    headers: &HeaderMap,
    secure: bool,
    authenticated: bool,
    body: Value,
) -> Result<Response> {
    sqlx::query("DELETE FROM admin_sessions WHERE verifier = $1")
        .bind(verifier(headers)?)
        .execute(&mut *tx)
        .await?;
    let token = mint(&mut tx, authenticated).await?;
    let age = if authenticated { SESSION_TTL } else { ANON_TTL };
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

pub(super) async fn session(State(admin): State<Admin>, headers: HeaderMap) -> Result<Response> {
    let mut tx = admin.pool.begin().await?;
    let account: Option<String> =
        sqlx::query_scalar("SELECT username FROM admin_account WHERE singleton")
            .fetch_optional(&mut *tx)
            .await?;
    let current = if let Some(token) = cookie(&headers) {
        sqlx::query_scalar::<_, bool>(
            "SELECT authenticated FROM admin_sessions WHERE verifier = $1 AND expires_at > $2",
        )
        .bind(creds::sha256(token))
        .bind(now())
        .fetch_optional(&mut *tx)
        .await?
        .map(|auth| (token.to_owned(), auth))
    } else {
        None
    };
    let is_new = current.is_none();
    let (token, authenticated) = if let Some(existing) = current {
        // An authenticated session cannot survive if the admin table is somehow empty.
        (existing.0, existing.1 && account.is_some())
    } else {
        limit(&mut tx, "session", 120).await?;
        (mint(&mut tx, false).await?, false)
    };
    tx.commit().await?;
    let body = json!({
        "setup_required": account.is_none(),
        "authenticated": authenticated,
        "username": if authenticated { account.as_deref().unwrap_or("") } else { "" },
        "server_name": admin.server_name(),
        "csrf": creds::csrf(&token),
    });
    Ok(if is_new {
        cookie_response(body, &token, ANON_TTL, admin.secure(&headers))
    } else {
        Json(body).into_response()
    })
}

pub(super) async fn require_admin(db: &mut PgConnection, headers: &HeaderMap) -> Result<String> {
    sqlx::query_scalar::<_, String>(
        "SELECT a.username
         FROM admin_sessions s CROSS JOIN admin_account a
         WHERE a.singleton AND s.verifier = $1 AND s.authenticated AND s.expires_at > $2",
    )
    .bind(verifier(headers)?)
    .bind(now())
    .fetch_optional(db)
    .await?
    .ok_or(Error::SESSION)
}

pub(super) async fn authorize_change(admin: &Admin, headers: &HeaderMap) -> Result<(Tx, String)> {
    let mut tx = admin.pool.begin().await?;
    let actor = require_admin(&mut tx, headers).await?;
    Ok((tx, actor))
}

async fn anonymous_attempt(admin: &Admin, headers: &HeaderMap, scope: &str) -> Result<Tx> {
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
    limit(&mut tx, scope, 10).await?;
    Ok(tx)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Setup {
    username: String,
    password: String,
    server_name: Option<String>,
}

pub(super) async fn setup(
    State(admin): State<Admin>,
    headers: HeaderMap,
    body: Payload<Setup>,
) -> Result<Response> {
    let Json(Setup {
        username,
        password,
        server_name,
    }) = body?;
    let username = name(&username)?;
    check_password(&password)?;
    let custom_name = match server_name.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(name(raw)?.to_owned()),
        _ => None,
    };
    let mut tx = anonymous_attempt(&admin, &headers, "setup").await?;
    let hash = creds::hash_password(password).await?;
    let created = sqlx::query(
        "INSERT INTO admin_account (username, password_hash, totp_secret, recovery_hashes)
         VALUES ($1, $2, NULL, '{}') ON CONFLICT (singleton) DO NOTHING",
    )
    .bind(username)
    .bind(hash)
    .execute(&mut *tx)
    .await?;
    if created.rows_affected() != 1 {
        audit(&mut tx, "anonymous", "setup", "admin", "denied").await?;
        tx.commit().await?;
        return Err(Error::new(
            StatusCode::FORBIDDEN,
            "An admin account already exists. Sign in instead.",
        ));
    }
    if let Some(ref server_name) = custom_name {
        sqlx::query("UPDATE server_identity SET name = $1 WHERE singleton")
            .bind(server_name)
            .execute(&mut *tx)
            .await?;
    }
    audit(&mut tx, username, "setup", "admin", "ok").await?;
    let secure = admin.secure(&headers);
    let response = rotate(tx, &headers, secure, true, json!({})).await?;
    if let Some(server_name) = custom_name {
        admin.set_server_name(server_name);
    }
    Ok(response)
}

#[derive(sqlx::FromRow)]
struct Account {
    username: String,
    password_hash: String,
    totp_secret: Option<Vec<u8>>,
    last_step: i64,
    recovery_hashes: Vec<Vec<u8>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Login {
    username: String,
    password: String,
    otp: Option<String>,
}

pub(super) async fn login(
    State(admin): State<Admin>,
    headers: HeaderMap,
    body: Payload<Login>,
) -> Result<Response> {
    let Json(Login {
        username,
        password,
        otp,
    }) = body?;
    let mut tx = anonymous_attempt(&admin, &headers, "login").await?;
    let Some(account) = sqlx::query_as::<_, Account>(
        "SELECT username, password_hash, totp_secret, last_step, recovery_hashes
         FROM admin_account WHERE singleton FOR UPDATE NOWAIT",
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        audit(&mut tx, "anonymous", "login", "admin", "denied").await?;
        tx.commit().await?;
        return Err(Error::new(
            StatusCode::UNAUTHORIZED,
            "Invalid username or password.",
        ));
    };
    if !creds::verify_password(password, account.password_hash.clone()).await?
        || username.trim() != account.username
    {
        audit(&mut tx, "anonymous", "login", "admin", "denied").await?;
        tx.commit().await?;
        return Err(Error::new(
            StatusCode::UNAUTHORIZED,
            "Invalid username or password.",
        ));
    }
    let mut result = json!({});
    if let Some(seed) = &account.totp_secret {
        let code = otp.as_deref().map(str::trim).unwrap_or("");
        if code.is_empty() {
            tx.commit().await?;
            return Err(Error::mfa_required());
        }
        if let Some(step) = creds::unused_step(seed, account.last_step, now(), code) {
            sqlx::query("UPDATE admin_account SET last_step = $1 WHERE singleton")
                .bind(step)
                .execute(&mut *tx)
                .await?;
        } else if let Some(remaining) = creds::consume_recovery(&account.recovery_hashes, code) {
            let count = remaining.len();
            sqlx::query("UPDATE admin_account SET recovery_hashes = $1 WHERE singleton")
                .bind(remaining)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM admin_sessions WHERE authenticated")
                .execute(&mut *tx)
                .await?;
            audit(&mut tx, &account.username, "recovery", "admin", "ok").await?;
            result = json!({ "recovery_remaining": count });
        } else {
            audit(&mut tx, "anonymous", "login", "admin", "denied").await?;
            tx.commit().await?;
            return Err(Error::new(
                StatusCode::UNAUTHORIZED,
                "Invalid authenticator or recovery code.",
            ));
        }
    }
    audit(&mut tx, &account.username, "login", "admin", "ok").await?;
    let secure = admin.secure(&headers);
    rotate(tx, &headers, secure, true, result).await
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
    let actor: Option<String> = sqlx::query_scalar(
        "DELETE FROM admin_sessions WHERE verifier = $1 AND authenticated AND expires_at > $2
         RETURNING (SELECT username FROM admin_account WHERE singleton)",
    )
    .bind(verifier(&headers)?)
    .bind(now())
    .fetch_optional(&mut *tx)
    .await?;
    audit(
        &mut tx,
        &actor.ok_or(Error::SESSION)?,
        "logout",
        "admin",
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
        new_password,
    }) = body?;
    let next_username = match username.as_deref() {
        Some(raw) => Some(name(raw)?.to_owned()),
        None => None,
    };
    if let Some(ref password) = new_password {
        check_password(password)?;
    }
    if next_username.is_none() && new_password.is_none() {
        return Err(Error::new(
            StatusCode::BAD_REQUEST,
            "Provide a new username or password to update.",
        ));
    }
    let (mut tx, _) = authorize_change(&admin, &headers).await?;
    limit(&mut tx, "step_up", 10).await?;
    let (existing_username, password_hash): (String, String) = sqlx::query_as(
        "SELECT username, password_hash FROM admin_account WHERE singleton FOR UPDATE NOWAIT",
    )
    .fetch_one(&mut *tx)
    .await?;
    if !creds::verify_password(current_password, password_hash).await? {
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
    let final_username = next_username.unwrap_or(existing_username);
    if let Some(password) = new_password {
        let next_hash = creds::hash_password(password).await?;
        sqlx::query("UPDATE admin_account SET username = $1, password_hash = $2 WHERE singleton")
            .bind(&final_username)
            .bind(next_hash)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM admin_sessions WHERE authenticated AND verifier <> $1")
            .bind(verifier(&headers)?)
            .execute(&mut *tx)
            .await?;
    } else {
        sqlx::query("UPDATE admin_account SET username = $1 WHERE singleton")
            .bind(&final_username)
            .execute(&mut *tx)
            .await?;
    }
    audit(&mut tx, &final_username, "account.update", "admin", "ok").await?;
    let secure = admin.secure(&headers);
    rotate(
        tx,
        &headers,
        secure,
        true,
        json!({ "username": final_username }),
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
    let (mut tx, actor) = authorize_change(&admin, &headers).await?;
    limit(&mut tx, "step_up", 10).await?;
    let (password_hash, enabled): (String, bool) = sqlx::query_as(
        "SELECT password_hash, totp_secret IS NOT NULL FROM admin_account WHERE singleton FOR UPDATE NOWAIT",
    )
    .fetch_one(&mut *tx)
    .await?;
    if !creds::verify_password(current_password, password_hash).await? {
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
    sqlx::query("DELETE FROM admin_sessions WHERE authenticated AND verifier <> $1")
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
    let (mut tx, actor) = authorize_change(&admin, &headers).await?;
    limit(&mut tx, "step_up", 10).await?;
    let password_hash: String = sqlx::query_scalar(
        "SELECT password_hash FROM admin_account WHERE singleton FOR UPDATE NOWAIT",
    )
    .fetch_one(&mut *tx)
    .await?;
    if !creds::verify_password(current_password, password_hash).await? {
        audit(&mut tx, &actor, "account.2fa.disable", "admin", "denied").await?;
        tx.commit().await?;
        return Err(Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Current password is incorrect.",
        ));
    }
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
