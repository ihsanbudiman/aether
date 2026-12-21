//! Browser-only management API. A desktop bearer key never authenticates here.
mod changes;
mod credentials;
mod member;
pub(crate) use credentials::{consume_recovery, unused_step};
mod sessions;

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex, RwLock},
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::{ConnectInfo, DefaultBodyLimit, Request, State, rejection::JsonRejection},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use shared::Info;
use sqlx::{PgConnection, PgPool};

use crate::limits::{AccountBackstop, Counter, LoginFailures, TrustedProxies, normalize_client_ip};

#[derive(Clone, Copy)]
pub(super) struct ClientIp(pub(super) IpAddr);

pub(super) struct AdminLimits {
    pub(super) setup_attempts: Counter<IpAddr>,
    pub(super) login_attempts: Counter<IpAddr>,
    pub(super) password_attempts: Counter<IpAddr>,
    pub(super) login_failures: LoginFailures,
}

#[derive(Clone)]
struct Admin {
    pool: PgPool,
    origin: Option<String>,
    info: Arc<RwLock<Info>>,
    trusted: TrustedProxies,
    limits: Arc<Mutex<AdminLimits>>,
}

impl Admin {
    fn secure(&self, headers: &HeaderMap) -> bool {
        if let Some(origin) = &self.origin {
            return origin.starts_with("https://");
        }
        one_header(headers, "origin").is_some_and(|origin| origin.starts_with("https://"))
            || one_header(headers, "x-forwarded-proto")
                .is_some_and(|proto| proto.eq_ignore_ascii_case("https"))
    }

    fn effective_url(&self, headers: &HeaderMap) -> String {
        if let Some(origin) = &self.origin {
            return origin.clone();
        }
        if let Some(host) = one_header(headers, "host")
            && valid_host_header(host)
        {
            let scheme = if self.secure(headers) {
                "https"
            } else {
                "http"
            };
            return format!("{scheme}://{host}");
        }
        String::new()
    }

    fn server_name(&self) -> String {
        self.info
            .read()
            .expect("server info lock poisoned")
            .name
            .clone()
    }

    fn set_server_name(&self, name: String) {
        self.info.write().expect("server info lock poisoned").name = name;
    }

    fn set_setup_complete(&self) {
        self.info
            .write()
            .expect("server info lock poisoned")
            .setup_required = false;
    }

    fn info_snapshot(&self) -> Info {
        self.info.read().expect("server info lock poisoned").clone()
    }
}

pub fn router(
    pool: PgPool,
    public_origin: Option<String>,
    info: Arc<RwLock<Info>>,
    trusted: TrustedProxies,
    backstop: AccountBackstop,
) -> Router {
    let admin = Admin {
        pool,
        origin: public_origin,
        info,
        trusted,
        limits: Arc::new(Mutex::new(AdminLimits {
            setup_attempts: Counter::new(crate::limits::LOGIN_FAILURE_WINDOW, 10),
            login_attempts: Counter::new(crate::limits::LOGIN_FAILURE_WINDOW, 10),
            password_attempts: Counter::new(crate::limits::LOGIN_FAILURE_WINDOW, 10),
            login_failures: LoginFailures::with_backstop(backstop),
        })),
    };
    Router::new()
        .route("/session", get(sessions::session))
        .route("/setup", post(sessions::setup))
        .route("/login", post(sessions::login))
        .route("/logout", post(sessions::logout))
        .route("/account", post(sessions::update_account))
        .route("/account/2fa/start", post(sessions::start_two_factor))
        .route("/account/2fa/enable", post(sessions::enable_two_factor))
        .route("/account/2fa/disable", post(sessions::disable_two_factor))
        .route("/state", get(changes::state))
        .route("/settings", post(changes::update_settings))
        .route("/workspaces", post(changes::manage::<changes::Workspace>))
        .route("/members", post(changes::save_member))
        .route("/members/bulk", post(changes::bulk_members))
        .route("/access", post(changes::manage::<changes::Access>))
        .route("/keys", post(changes::manage::<changes::Issue>))
        .route("/revoke", post(changes::manage::<changes::Revoke>))
        .route("/me/state", get(member::state))
        .route("/me/password", post(sessions::change_own_password))
        .route("/me/workspaces", post(member::create_workspace))
        .route("/me/workspaces/{workspace}", post(member::update_workspace))
        .route(
            "/me/workspaces/{workspace}/members",
            get(member::list_access).post(member::invite_member),
        )
        .route(
            "/me/workspaces/{workspace}/members/{member_id}/role",
            post(member::update_member_role),
        )
        .route(
            "/me/workspaces/{workspace}/members/{member_id}/remove",
            post(member::remove_member),
        )
        .route("/me/keys", post(member::create_key))
        .route("/me/keys/revoke", post(member::revoke_key))
        .fallback(async || Error::NOT_FOUND)
        .method_not_allowed_fallback(async || {
            Error::new(StatusCode::METHOD_NOT_ALLOWED, "Invalid method.")
        })
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn_with_state(admin.clone(), protect))
        .with_state(admin)
}

type Payload<T> = std::result::Result<Json<T>, JsonRejection>;
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, PartialEq, Eq)]
struct Error {
    status: StatusCode,
    message: &'static str,
    mfa_required: bool,
}

impl Error {
    const SESSION: Self = Self::new(
        StatusCode::UNAUTHORIZED,
        "Your session has expired. Please sign in again.",
    );
    const ADMIN_ONLY: Self = Self::new(StatusCode::FORBIDDEN, "Administrator access required.");
    const PASSWORD_CHANGE_REQUIRED: Self = Self::new(
        StatusCode::FORBIDDEN,
        "Change your password before continuing.",
    );
    const DENIED: Self = Self::new(StatusCode::FORBIDDEN, "Invalid origin or CSRF token.");
    const NOT_FOUND: Self = Self::new(StatusCode::NOT_FOUND, "Not found.");
    const LIMITED: Self = Self::new(
        StatusCode::TOO_MANY_REQUESTS,
        "Too many attempts. Please wait a minute and try again.",
    );
    const INTERNAL: Self = Self::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Cannot complete this request.",
    );

    const fn new(status: StatusCode, message: &'static str) -> Self {
        Self {
            status,
            message,
            mfa_required: false,
        }
    }

    const fn mfa_required() -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            message: "Enter your 6-digit authenticator code or a recovery code.",
            mfa_required: true,
        }
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let body: Value = if self.mfa_required {
            json!({ "error": self.message, "mfa_required": true })
        } else {
            json!({ "error": self.message })
        };
        let mut response = (self.status, Json(body)).into_response();
        if self.status == StatusCode::TOO_MANY_REQUESTS {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
        }
        response
    }
}

impl From<sqlx::Error> for Error {
    fn from(error: sqlx::Error) -> Self {
        match error.as_database_error().and_then(|e| e.code()).as_deref() {
            Some("55P03") => Self::LIMITED,
            Some("23503" | "23505") => Self::new(
                StatusCode::CONFLICT,
                "The record was modified. Refresh and try again.",
            ),
            _ => Self::INTERNAL,
        }
    }
}

impl From<JsonRejection> for Error {
    fn from(error: JsonRejection) -> Self {
        Self::new(error.status(), "Invalid JSON request.")
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock before epoch")
        .as_secs() as i64
}

fn name(input: &str) -> Result<&str> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 128 || input.chars().any(char::is_control) {
        return Err(Error::new(
            StatusCode::BAD_REQUEST,
            "Use a name with 1 to 128 characters.",
        ));
    }
    Ok(trimmed)
}

fn one_header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

fn valid_host_header(host: &str) -> bool {
    !host.is_empty()
        && !host.contains(['/', '\\', '@', '?', '#'])
        && !host.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn origin_matches_host(origin: &str, host: &str) -> bool {
    if !valid_host_header(host) {
        return false;
    }
    let Ok(parsed) = url::Url::parse(origin) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.origin().ascii_serialization() != origin
    {
        return false;
    }
    let Ok(host_url) = url::Url::parse(&format!("{}://{host}", parsed.scheme())) else {
        return false;
    };
    host_url.origin().ascii_serialization() == origin
}

fn check_request(
    headers: &HeaderMap,
    method: &Method,
    configured_origin: Option<&str>,
) -> Result<()> {
    if headers.contains_key(header::AUTHORIZATION) {
        return Err(Error::SESSION);
    }
    if !matches!(*method, Method::GET | Method::HEAD) {
        let cookie = sessions::cookie(headers).ok_or(Error::DENIED)?;
        let token = one_header(headers, "x-csrf-token").ok_or(Error::DENIED)?;
        if !credentials::valid_csrf(cookie, token) {
            return Err(Error::DENIED);
        }
        let origin = one_header(headers, "origin").ok_or(Error::DENIED)?;
        let origin_ok = match configured_origin {
            Some(expected) => origin == expected,
            None => {
                one_header(headers, "host").is_some_and(|host| origin_matches_host(origin, host))
            }
        };
        if !origin_ok {
            return Err(Error::DENIED);
        }
    }
    Ok(())
}

async fn protect(State(admin): State<Admin>, mut request: Request, next: Next) -> Response {
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|addr| addr.0.ip())
        .unwrap_or(Ipv4Addr::UNSPECIFIED.into());
    let client = normalize_client_ip(admin.trusted.client_ip(peer, request.headers()));
    request.extensions_mut().insert(ClientIp(client));
    let mut response =
        match check_request(request.headers(), request.method(), admin.origin.as_deref()) {
            Ok(()) => next.run(request).await,
            Err(error) => error.into_response(),
        };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn audit(
    db: &mut PgConnection,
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

#[cfg(test)]
mod member_console_tests;
#[cfg(test)]
mod tests;
