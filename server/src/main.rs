//! Aether's same-origin admin site and desktop workspace API.
#![forbid(unsafe_code)]

mod admin;
mod api;
mod auth;
mod changes;
mod credentials;
mod domain;
mod limits;
#[cfg(test)]
mod tests;

use std::{
    env,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};

use axum::{
    Router,
    body::Body,
    extract::Request,
    http::{HeaderValue, Method, StatusCode, Uri, header},
    middleware::{self, Next},
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
use shared::{API_VERSION, Info};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tokio::fs;

use limits::{AccountBackstop, TrustedProxies};

#[tokio::main]
async fn main() -> Result<(), &'static str> {
    let public_origin = configured_origin()?;
    let trusted_proxies = env::var("AETHER_TRUSTED_PROXIES")
        .ok()
        .map(|raw| TrustedProxies::parse(&raw))
        .transpose()
        .map_err(|_| "Invalid AETHER_TRUSTED_PROXIES.")?
        .unwrap_or_default();
    let listen: SocketAddr = env::var("AETHER_LISTEN")
        .unwrap_or_else(|_| "127.0.0.1:8080".into())
        .parse()
        .map_err(|_| "Invalid AETHER_LISTEN socket address.")?;
    let admin_dir = env::var_os("AETHER_ADMIN_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("admin/dist"));
    let database_url = env::var("DATABASE_URL").map_err(|_| "Set DATABASE_URL.")?;
    let pool = PgPoolOptions::new()
        .connect(&database_url)
        .await
        .map_err(|_| "Cannot connect to PostgreSQL.")?;
    sqlx::migrate!()
        .run(&pool)
        .await
        .map_err(|_| "Cannot apply database migrations.")?;
    let default_name = env::var("AETHER_SERVER_NAME")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Aether".into());
    let (instance_id, stored_name): (String, Option<String>) =
        sqlx::query_as("SELECT instance_id, name FROM server_identity WHERE singleton")
            .fetch_one(&pool)
            .await
            .map_err(|_| "Cannot load the server identity.")?;
    let has_admin: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM admin_account WHERE singleton)")
            .fetch_one(&pool)
            .await
            .map_err(|_| "Cannot load the admin account.")?;
    let info = Arc::new(RwLock::new(Info {
        instance_id,
        name: stored_name.unwrap_or(default_name),
        versions: vec![API_VERSION],
        setup_required: !has_admin,
    }));
    let app = router(
        pool,
        public_origin,
        admin_dir,
        info,
        trusted_proxies,
        AccountBackstop::new(),
    );
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .map_err(|_| "Cannot bind AETHER_LISTEN.")?;
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
    .map_err(|_| "Cannot serve HTTP.")
}

fn configured_origin() -> Result<Option<String>, &'static str> {
    let raw = env::var("AETHER_PUBLIC_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            env::var("AETHER_PUBLIC_ORIGIN")
                .ok()
                .filter(|value| !value.trim().is_empty())
        });
    match raw {
        None => Ok(None),
        Some(value) => origin(&value)
            .map(Some)
            .ok_or("Set AETHER_PUBLIC_URL to an HTTPS origin (or http://localhost for local dev), without a path."),
    }
}

pub(crate) fn is_loopback_host(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

fn origin(input: &str) -> Option<String> {
    let input = input.trim();
    let parsed = url::Url::parse(input).ok()?;
    let host = parsed.host_str()?;
    let allowed_scheme = match parsed.scheme() {
        "https" => true,
        "http" => is_loopback_host(host),
        _ => false,
    };
    let origin = parsed.origin().ascii_serialization();
    let trimmed = input.strip_suffix('/').unwrap_or(input);
    let default_port = if parsed.scheme() == "https" {
        ":443"
    } else {
        ":80"
    };
    (allowed_scheme
        && parsed.port() != Some(0)
        && (trimmed == origin || trimmed.strip_suffix(default_port) == Some(origin.as_str())))
    .then_some(origin)
}

fn router(
    pool: PgPool,
    public_origin: Option<String>,
    admin_dir: PathBuf,
    info: Arc<RwLock<Info>>,
    trusted: TrustedProxies,
    backstop: AccountBackstop,
) -> Router {
    Router::new()
        .route("/", get(async || Redirect::temporary("/admin/")))
        .nest(
            "/admin/api",
            admin::router(
                pool.clone(),
                public_origin,
                info.clone(),
                trusted.clone(),
                backstop.clone(),
            ),
        )
        .nest("/v1", api::router(pool, info, trusted, backstop))
        .fallback(move |method, uri| static_file(admin_dir, method, uri))
        .layer(middleware::from_fn(security_headers))
}

async fn security_headers(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; frame-ancestors 'none'; object-src 'none'; base-uri 'none'",
        ),
    );
    response
}

async fn static_file(dir: PathBuf, method: Method, uri: Uri) -> Result<Response, StatusCode> {
    let missing = StatusCode::NOT_FOUND;
    if method != Method::GET && method != Method::HEAD {
        return Err(missing);
    }
    let path = match uri.path() {
        "/admin" => "",
        path => path.strip_prefix("/admin/").ok_or(missing)?,
    };
    if path.starts_with('/')
        || path.split('/').next() == Some("api")
        || path.split('/').any(|part| part.starts_with('.'))
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-_.".contains(&b))
    {
        return Err(missing);
    }
    let root = fs::canonicalize(dir).await.map_err(|_| missing)?;
    let file = if Path::new(path).extension().is_none() {
        "index.html"
    } else {
        path
    };
    let file = fs::canonicalize(root.join(file))
        .await
        .map_err(|_| missing)?;
    if !file.starts_with(&root) {
        return Err(missing);
    }
    let bytes = fs::read(&file).await.map_err(|_| missing)?;
    let mime = mime_guess::from_path(file).first_or_octet_stream();
    Ok((
        [(header::CONTENT_TYPE, mime.to_string())],
        Body::from(bytes),
    )
        .into_response())
}
