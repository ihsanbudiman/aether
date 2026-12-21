//! Postgres-backed integration tests for member web-console access.
//! They run when DATABASE_URL is set, each in an isolated PostgreSQL schema,
//! and are skipped when DATABASE_URL is unset.
use super::*;
use crate::limits::{AccountBackstop, TrustedProxies};
use argon2::password_hash::PasswordHasher;
use argon2::{Algorithm, Argon2, Params, Version, password_hash::SaltString};
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::ConnectInfo,
};
use serde_json::Value;
use shared::API_VERSION;
use sqlx::postgres::PgPoolOptions;
use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc, RwLock,
        atomic::{AtomicU32, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use tower::ServiceExt;
use uuid::Uuid;

const ORIGIN: &str = "https://server.example";
const HOST: &str = "server.example";

static PEER_COUNTER: AtomicU32 = AtomicU32::new(1);

fn next_peer() -> String {
    let n = PEER_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("10.{}.{}.{}", (n >> 16) & 255, (n >> 8) & 255, n & 255)
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_secs() as i64
}

fn cheap_hash(password: &str) -> String {
    let salt = SaltString::encode_b64(b"0123456789abcdef").expect("salt");
    let params = Params::new(8, 1, 1, None).expect("params");
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password(password.as_bytes(), &salt)
        .expect("hash")
        .to_string()
}

fn decode_base32(input: &str) -> Vec<u8> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut buffer: u32 = 0;
    let mut bits = 0;
    let mut out = Vec::new();
    for byte in input.bytes() {
        let value = ALPHABET
            .iter()
            .position(|&candidate| candidate == byte)
            .expect("base32 digit") as u32;
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    out
}

fn totp_code(secret: &str, at: i64) -> String {
    let key = ring::hmac::Key::new(
        ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
        &decode_base32(secret),
    );
    let mac = ring::hmac::sign(&key, &(at / 30).to_be_bytes());
    let bytes = mac.as_ref();
    let offset = (bytes[19] & 15) as usize;
    let value = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) & 0x7fff_ffff;
    format!("{:06}", value % 1_000_000)
}

struct TestDb {
    admin_pool: sqlx::PgPool,
    pool: sqlx::PgPool,
    schema: String,
}

impl TestDb {
    async fn setup() -> Option<Self> {
        let url = std::env::var("DATABASE_URL").ok()?;
        let admin_pool = PgPoolOptions::new()
            .max_connections(2)
            .connect(&url)
            .await
            .expect("connect DATABASE_URL");
        let schema = format!("member_console_{}", Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin_pool)
            .await
            .expect("create schema");
        let hook_schema = schema.clone();
        let pool = PgPoolOptions::new()
            .max_connections(8)
            .after_connect(move |conn, _| {
                let schema = hook_schema.clone();
                Box::pin(async move {
                    sqlx::query(&format!("SET search_path TO {schema}"))
                        .execute(&mut *conn)
                        .await?;
                    Ok(())
                })
            })
            .connect(&url)
            .await
            .expect("connect test schema");
        sqlx::migrate!()
            .run(&pool)
            .await
            .expect("apply migrations to test schema");
        Some(Self {
            admin_pool,
            pool,
            schema,
        })
    }

    async fn cleanup(self) {
        self.pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .execute(&self.admin_pool)
            .await
            .expect("drop schema");
        self.admin_pool.close().await;
    }

    async fn insert_member(
        &self,
        email: &str,
        name: &str,
        password_hash: Option<&str>,
        disabled: bool,
        must_change_password: bool,
    ) -> String {
        let id = Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO members
                (id, name, email, password_hash, disabled, must_change_password, is_server_admin)
             VALUES ($1, $2, $3, $4, $5, $6, false)",
        )
        .bind(&id)
        .bind(name)
        .bind(email)
        .bind(password_hash)
        .bind(disabled)
        .bind(must_change_password)
        .execute(&self.pool)
        .await
        .expect("insert member");
        id
    }
}

fn make_app(pool: sqlx::PgPool) -> Router {
    crate::router(
        pool,
        Some(ORIGIN.into()),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/site"),
        Arc::new(RwLock::new(Info {
            instance_id: "474ac806-16de-4b44-b42a-f04e3dec5a61".into(),
            name: "Test".into(),
            versions: vec![API_VERSION],
            setup_required: false,
        })),
        TrustedProxies::default(),
        AccountBackstop::new(),
    )
}

#[derive(Clone)]
struct Browser {
    cookie: String,
    csrf: String,
    set_cookie: String,
}

fn cookie_from_headers(headers: &HeaderMap) -> String {
    headers
        .get(header::SET_COOKIE)
        .expect("Set-Cookie")
        .to_str()
        .expect("cookie text")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_owned()
}

async fn send(
    app: &Router,
    method: Method,
    full_path: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
    peer: &str,
) -> (StatusCode, HeaderMap, Value) {
    let mut builder = Request::builder()
        .method(method.clone())
        .uri(full_path)
        .header(header::HOST, HOST);
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    if method != Method::GET && method != Method::HEAD {
        builder = builder
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(csrf) = csrf {
            builder = builder.header("x-csrf-token", csrf);
        }
    }
    let request = builder
        .extension(ConnectInfo(
            format!("{peer}:4000").parse::<SocketAddr>().unwrap(),
        ))
        .body(match body {
            Some(value) => Body::from(value.to_string()),
            None => Body::empty(),
        })
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, headers, json)
}

async fn admin_call(
    app: &Router,
    method: Method,
    path: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
    peer: &str,
) -> (StatusCode, HeaderMap, Value) {
    send(
        app,
        method,
        &format!("/admin/api/{path}"),
        cookie,
        csrf,
        body,
        peer,
    )
    .await
}

async fn v1_call(
    app: &Router,
    method: Method,
    path: &str,
    bearer: Option<&str>,
    body: Option<Value>,
    peer: &str,
) -> (StatusCode, HeaderMap, Value) {
    let mut builder = Request::builder()
        .method(method.clone())
        .uri(format!("/v1/{path}"))
        .header(header::HOST, HOST);
    if let Some(bearer) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
    }
    if method != Method::GET {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    let request = builder
        .extension(ConnectInfo(
            format!("{peer}:4000").parse::<SocketAddr>().unwrap(),
        ))
        .body(match body {
            Some(value) => Body::from(value.to_string()),
            None => Body::empty(),
        })
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, headers, json)
}

async fn open_guest(app: &Router, peer: &str) -> Browser {
    let (status, headers, body) =
        admin_call(app, Method::GET, "session", None, None, None, peer).await;
    assert_eq!(status, StatusCode::OK);
    let set_cookie = headers
        .get(header::SET_COOKIE)
        .expect("anonymous cookie")
        .to_str()
        .unwrap()
        .to_owned();
    Browser {
        cookie: cookie_from_headers(&headers),
        csrf: body["csrf"].as_str().unwrap().to_owned(),
        set_cookie,
    }
}

async fn session_for(app: &Router, cookie: &str, peer: &str) -> Value {
    let (status, _, body) =
        admin_call(app, Method::GET, "session", Some(cookie), None, None, peer).await;
    assert_eq!(status, StatusCode::OK);
    body
}

async fn sign_in(
    app: &Router,
    email: &str,
    password: &str,
    peer: &str,
) -> (StatusCode, HeaderMap, Value) {
    let guest = open_guest(app, peer).await;
    admin_call(
        app,
        Method::POST,
        "login",
        Some(&guest.cookie),
        Some(&guest.csrf),
        Some(json!({ "email": email, "password": password })),
        peer,
    )
    .await
}

async fn signed_in_browser(app: &Router, email: &str, password: &str, peer: &str) -> Browser {
    let (status, headers, body) = sign_in(app, email, password, peer).await;
    assert_eq!(status, StatusCode::OK, "login failed: {body}");
    assert_eq!(body, json!({}));
    let set_cookie = headers
        .get(header::SET_COOKIE)
        .expect("rotated cookie")
        .to_str()
        .unwrap()
        .to_owned();
    let cookie = cookie_from_headers(&headers);
    let session = session_for(app, &cookie, &next_peer()).await;
    assert_eq!(session["authenticated"], true);
    Browser {
        cookie,
        csrf: session["csrf"].as_str().unwrap().to_owned(),
        set_cookie,
    }
}

async fn setup_admin(app: &Router, password: &str) -> Browser {
    let guest = open_guest(app, &next_peer()).await;
    let (status, headers, body) = admin_call(
        app,
        Method::POST,
        "setup",
        Some(&guest.cookie),
        Some(&guest.csrf),
        Some(json!({
            "email": "admin@example.com",
            "name": "Admin",
            "password": password,
            "server_name": "Test"
        })),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "setup failed: {body}");
    let cookie = cookie_from_headers(&headers);
    let session = session_for(app, &cookie, &next_peer()).await;
    assert_eq!(session["kind"], "admin");
    Browser {
        cookie,
        csrf: session["csrf"].as_str().unwrap().to_owned(),
        set_cookie: headers
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned(),
    }
}

async fn create_member(
    app: &Router,
    admin: &Browser,
    email: &str,
    name: &str,
    password: &str,
    must_change_password: bool,
) -> String {
    let (status, _, body) = admin_call(
        app,
        Method::POST,
        "members",
        Some(&admin.cookie),
        Some(&admin.csrf),
        Some(json!({
            "email": email,
            "name": name,
            "password": password,
            "must_change_password": must_change_password
        })),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "create member failed: {body}");
    body["id"].as_str().unwrap().to_owned()
}

async fn create_workspace(
    app: &Router,
    browser: &Browser,
    name: &str,
    default_role: &str,
) -> String {
    let (status, _, body) = admin_call(
        app,
        Method::POST,
        "me/workspaces",
        Some(&browser.cookie),
        Some(&browser.csrf),
        Some(json!({ "name": name, "default_role": default_role })),
        &next_peer(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "create workspace failed: {body}"
    );
    body["id"].as_str().unwrap().to_owned()
}

async fn invite(
    app: &Router,
    browser: &Browser,
    workspace: &str,
    email: &str,
    role: Value,
) -> (StatusCode, Value) {
    let mut payload = json!({ "email": email });
    if !role.is_null() {
        payload["role"] = role;
    }
    let (status, _, body) = admin_call(
        app,
        Method::POST,
        &format!("me/workspaces/{workspace}/members"),
        Some(&browser.cookie),
        Some(&browser.csrf),
        Some(payload),
        &next_peer(),
    )
    .await;
    (status, body)
}

#[tokio::test]
async fn member_can_sign_in_and_gets_member_session_kind() {
    let Some(db) = TestDb::setup().await else {
        return;
    };
    let app = make_app(db.pool.clone());
    let admin = setup_admin(&app, "admin-password").await;
    let member_id = create_member(
        &app,
        &admin,
        "mira@example.com",
        "Mira",
        "member-password",
        false,
    )
    .await;

    let admin_session = session_for(&app, &admin.cookie, &next_peer()).await;
    assert_eq!(admin_session["kind"], "admin");
    assert_eq!(admin_session["is_server_admin"], true);
    assert_eq!(admin_session["must_change_password"], false);
    assert!(admin_session["member_id"].as_str().is_some());

    let guest = open_guest(&app, &next_peer()).await;
    assert!(
        guest.set_cookie.contains("HttpOnly")
            && guest.set_cookie.contains("SameSite=Strict")
            && guest.set_cookie.contains("Secure")
            && guest.set_cookie.contains("Path=/")
    );

    let (status, headers, body) = admin_call(
        &app,
        Method::POST,
        "login",
        Some(&guest.cookie),
        Some(&guest.csrf),
        Some(json!({ "email": "mira@example.com", "password": "member-password" })),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({}));
    let set_cookie = headers
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert!(
        set_cookie.contains("HttpOnly")
            && set_cookie.contains("SameSite=Strict")
            && set_cookie.contains("Secure")
    );
    let member_cookie = cookie_from_headers(&headers);
    assert_ne!(member_cookie, guest.cookie);
    let session = session_for(&app, &member_cookie, &next_peer()).await;
    assert_eq!(session["authenticated"], true);
    assert_eq!(session["kind"], "member");
    assert_eq!(session["is_server_admin"], false);
    assert_eq!(session["must_change_password"], false);
    assert_eq!(session["member_id"], member_id);
    assert_eq!(session["display_name"], "Mira");
    assert_eq!(session["username"], "mira@example.com");
    assert_eq!(session["email"], "mira@example.com");

    let admin_again =
        signed_in_browser(&app, "admin@example.com", "admin-password", &next_peer()).await;
    let session = session_for(&app, &admin_again.cookie, &next_peer()).await;
    assert_eq!(session["kind"], "admin");
    db.cleanup().await;
}

#[tokio::test]
async fn forced_password_change_blocks_console_until_completed() {
    let Some(db) = TestDb::setup().await else {
        return;
    };
    let app = make_app(db.pool.clone());
    let admin = setup_admin(&app, "admin-password").await;
    create_member(
        &app,
        &admin,
        "mira@example.com",
        "Mira",
        "temporary-password",
        true,
    )
    .await;
    let member =
        signed_in_browser(&app, "mira@example.com", "temporary-password", &next_peer()).await;
    let session = session_for(&app, &member.cookie, &next_peer()).await;
    assert_eq!(session["kind"], "member");
    assert_eq!(session["must_change_password"], true);

    let (status, _, body) = admin_call(
        &app,
        Method::GET,
        "me/state",
        Some(&member.cookie),
        None,
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "Change your password before continuing.");

    for (path, payload) in [
        (
            "me/workspaces",
            json!({"name": "Blocked", "default_role": "viewer"}),
        ),
        ("me/keys", json!({"label": "Blocked", "days": 7})),
        ("me/keys/revoke", json!({"id": Uuid::new_v4().to_string()})),
    ] {
        let (status, _, body) = admin_call(
            &app,
            Method::POST,
            path,
            Some(&member.cookie),
            Some(&member.csrf),
            Some(payload),
            &next_peer(),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {body}");
    }

    let (status, _, _) = admin_call(
        &app,
        Method::POST,
        "logout",
        Some(&member.cookie),
        Some(&member.csrf),
        Some(json!({})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let member =
        signed_in_browser(&app, "mira@example.com", "temporary-password", &next_peer()).await;
    let (status, _, body) = admin_call(
        &app,
        Method::POST,
        "me/password",
        Some(&member.cookie),
        Some(&member.csrf),
        Some(json!({
            "current_password": "wrong-password",
            "new_password": "new-member-password"
        })),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"], "Current password is incorrect.");

    let (status, _, _) = admin_call(
        &app,
        Method::POST,
        "me/password",
        Some(&member.cookie),
        Some(&member.csrf),
        Some(json!({
            "current_password": "temporary-password",
            "new_password": "short"
        })),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, headers, body) = admin_call(
        &app,
        Method::POST,
        "me/password",
        Some(&member.cookie),
        Some(&member.csrf),
        Some(json!({
            "current_password": "temporary-password",
            "new_password": "new-member-password"
        })),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["must_change_password"], false);
    let rotated = cookie_from_headers(&headers);
    assert_ne!(rotated, member.cookie);
    let old = session_for(&app, &member.cookie, &next_peer()).await;
    assert_eq!(old["authenticated"], false);
    let session = session_for(&app, &rotated, &next_peer()).await;
    assert_eq!(session["authenticated"], true);
    assert_eq!(session["must_change_password"], false);
    let csrf = session["csrf"].as_str().unwrap().to_owned();
    let (status, _, body) = admin_call(
        &app,
        Method::GET,
        "me/state",
        Some(&rotated),
        None,
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, _) = admin_call(
        &app,
        Method::POST,
        "me/workspaces",
        Some(&rotated),
        Some(&csrf),
        Some(json!({"name": "Unlocked", "default_role": "viewer"})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    db.cleanup().await;
}

#[tokio::test]
async fn member_sees_only_visible_collections_and_own_keys() {
    let Some(db) = TestDb::setup().await else {
        return;
    };
    let app = make_app(db.pool.clone());
    let admin = setup_admin(&app, "admin-password").await;
    create_member(
        &app,
        &admin,
        "mira@example.com",
        "Mira",
        "mira-password",
        false,
    )
    .await;
    create_member(
        &app,
        &admin,
        "alex@example.com",
        "Alex",
        "alex-password",
        false,
    )
    .await;
    let mira = signed_in_browser(&app, "mira@example.com", "mira-password", &next_peer()).await;
    let alex = signed_in_browser(&app, "alex@example.com", "alex-password", &next_peer()).await;

    let mira_owned = create_workspace(&app, &mira, "Mira Owned", "viewer").await;
    let alex_shared = create_workspace(&app, &alex, "Alex Shared", "editor").await;
    let hidden = create_workspace(&app, &alex, "Alex Hidden", "viewer").await;
    let (status, _) = invite(
        &app,
        &alex,
        &alex_shared,
        "mira@example.com",
        json!("viewer"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let archived_owned = create_workspace(&app, &mira, "Mira Archived", "viewer").await;

    let (status, _, body) = admin_call(
        &app,
        Method::POST,
        "workspaces",
        Some(&admin.cookie),
        Some(&admin.csrf),
        Some(json!({"id": archived_owned, "name": "Mira Archived", "archived": true})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, body) = admin_call(
        &app,
        Method::POST,
        "workspaces",
        Some(&admin.cookie),
        Some(&admin.csrf),
        Some(json!({"name": "Admin Only"})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let _admin_only = body["id"].as_str().unwrap().to_owned();

    let (status, _, mira_key) = admin_call(
        &app,
        Method::POST,
        "me/keys",
        Some(&mira.cookie),
        Some(&mira.csrf),
        Some(json!({"label": "Mira Laptop", "days": 30})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{mira_key}");
    let mira_key_id = mira_key["id"].as_str().unwrap().to_owned();
    let (status, _, alex_key) = admin_call(
        &app,
        Method::POST,
        "me/keys",
        Some(&alex.cookie),
        Some(&alex.csrf),
        Some(json!({"label": "Alex Laptop", "days": 30})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let alex_key_id = alex_key["id"].as_str().unwrap().to_owned();

    let (status, _, state) = admin_call(
        &app,
        Method::GET,
        "me/state",
        Some(&mira.cookie),
        None,
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{state}");
    let workspaces = state["workspaces"].as_array().unwrap();
    let names: Vec<&str> = workspaces
        .iter()
        .map(|w| w["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["Alex Shared", "Mira Owned"]);
    let owned = workspaces
        .iter()
        .find(|w| w["id"] == mira_owned.as_str())
        .unwrap();
    assert_eq!(owned["is_admin"], true);
    assert_eq!(owned["role"], "editor");
    assert_eq!(owned["default_role"], "viewer");
    let shared = workspaces
        .iter()
        .find(|w| w["id"] == alex_shared.as_str())
        .unwrap();
    assert_eq!(shared["is_admin"], false);
    assert_eq!(shared["role"], "viewer");
    assert!(!workspaces.iter().any(|w| w["id"] == hidden.as_str()));
    assert!(
        !workspaces
            .iter()
            .any(|w| w["id"] == archived_owned.as_str())
    );

    let keys = state["keys"].as_array().unwrap();
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0]["id"], mira_key_id);
    assert!(!keys.iter().any(|k| k["id"] == alex_key_id));
    assert!(state.get("members").is_none());
    assert!(state.get("activity").is_none());
    assert!(state["server"].get("username").is_none());
    assert_eq!(state["member"]["email"], "mira@example.com");
    assert_eq!(state["server"]["name"], "Test");
    assert_eq!(state["server"]["api_version"], 1);
    db.cleanup().await;
}

#[tokio::test]
async fn member_gets_403_on_every_admin_only_endpoint() {
    let Some(db) = TestDb::setup().await else {
        return;
    };
    let app = make_app(db.pool.clone());
    let admin = setup_admin(&app, "admin-password").await;
    let member_id = create_member(
        &app,
        &admin,
        "mira@example.com",
        "Mira",
        "member-password",
        false,
    )
    .await;
    let member = signed_in_browser(&app, "mira@example.com", "member-password", &next_peer()).await;
    let guest = open_guest(&app, &next_peer()).await;
    let workspace_id = Uuid::new_v4().to_string();
    let key_id = Uuid::new_v4().to_string();
    let routes: Vec<(Method, &str, Option<Value>)> = vec![
        (Method::GET, "state", None),
        (
            Method::POST,
            "settings",
            Some(json!({"server_name": "Hijack"})),
        ),
        (
            Method::POST,
            "account",
            Some(json!({"current_password": "member-password", "name": "Hijack"})),
        ),
        (
            Method::POST,
            "account/2fa/start",
            Some(json!({"current_password": "member-password"})),
        ),
        (
            Method::POST,
            "account/2fa/enable",
            Some(json!({"otp": "123456"})),
        ),
        (
            Method::POST,
            "account/2fa/disable",
            Some(json!({"current_password": "member-password"})),
        ),
        (Method::POST, "workspaces", Some(json!({"name": "Hijack"}))),
        (
            Method::POST,
            "members",
            Some(json!({"email": "new@example.com", "password": "synthetic-password"})),
        ),
        (
            Method::POST,
            "members/bulk",
            Some(json!({
                "users": [{"email": "new@example.com"}],
                "initial_password": "synthetic-password"
            })),
        ),
        (
            Method::POST,
            "access",
            Some(json!({"member_id": member_id, "workspace_id": workspace_id, "role": "editor"})),
        ),
        (
            Method::POST,
            "keys",
            Some(json!({"member_id": member_id, "days": 30})),
        ),
        (Method::POST, "revoke", Some(json!({"id": key_id}))),
    ];
    crate::credentials::reset_hash_calls();
    for (method, path, payload) in &routes {
        let is_get = *method == Method::GET;
        let (status, _, body) = admin_call(
            &app,
            method.clone(),
            path,
            Some(&member.cookie),
            if is_get { None } else { Some(&member.csrf) },
            payload.clone(),
            &next_peer(),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {body}");
        assert_eq!(body["error"], "Administrator access required.", "{path}");
        let (status, _, _) = admin_call(
            &app,
            method.clone(),
            path,
            Some(&guest.cookie),
            if is_get { None } else { Some(&guest.csrf) },
            payload.clone(),
            &next_peer(),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "anonymous {path}");
    }
    assert_eq!(crate::credentials::hash_calls(), 0);
    db.cleanup().await;
}

#[tokio::test]
async fn collection_admin_can_create_edit_invite_change_role_and_remove() {
    let Some(db) = TestDb::setup().await else {
        return;
    };
    let app = make_app(db.pool.clone());
    let admin = setup_admin(&app, "admin-password").await;
    let mira_id = create_member(
        &app,
        &admin,
        "mira@example.com",
        "Mira",
        "mira-password",
        false,
    )
    .await;
    create_member(
        &app,
        &admin,
        "alex@example.com",
        "Alex",
        "alex-password",
        false,
    )
    .await;
    create_member(
        &app,
        &admin,
        "sam@example.com",
        "Sam",
        "sam-password",
        false,
    )
    .await;
    let (status, _, disabled_body) = admin_call(
        &app,
        Method::POST,
        "members",
        Some(&admin.cookie),
        Some(&admin.csrf),
        Some(json!({
            "email": "disabled@example.com",
            "name": "Disabled",
            "password": "disabled-password",
            "disabled": true
        })),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{disabled_body}");
    let mira = signed_in_browser(&app, "mira@example.com", "mira-password", &next_peer()).await;
    let alex = signed_in_browser(&app, "alex@example.com", "alex-password", &next_peer()).await;

    let workspace = create_workspace(&app, &mira, "Payments", "viewer").await;
    let (status, _, body) = admin_call(
        &app,
        Method::POST,
        &format!("me/workspaces/{workspace}"),
        Some(&mira.cookie),
        Some(&mira.csrf),
        Some(json!({"name": "Payments API", "default_role": "editor"})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["name"], "Payments API");
    assert_eq!(body["default_role"], "editor");

    let (status, _, access) = admin_call(
        &app,
        Method::GET,
        &format!("me/workspaces/{workspace}/members"),
        Some(&mira.cookie),
        None,
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{access}");
    let rows = access["members"].as_array().unwrap();
    assert!(
        rows.iter()
            .any(|m| m["member_id"] == mira_id && m["is_owner"] == true)
    );
    assert!(rows.iter().any(|m| m["is_server_admin"] == true));
    assert_eq!(
        rows.len(),
        2,
        "uninvited members must not be listed: {access}"
    );

    let (status, body) = invite(
        &app,
        &mira,
        &workspace,
        "nobody@example.com",
        json!("viewer"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body["error"],
        "No user with that email. Ask your server admin to add them."
    );
    let (status, body) = invite(
        &app,
        &mira,
        &workspace,
        "disabled@example.com",
        json!("viewer"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body["error"],
        "No user with that email. Ask your server admin to add them."
    );
    for protected in ["mira@example.com", "admin@example.com"] {
        let (status, body) = invite(&app, &mira, &workspace, protected, json!("viewer")).await;
        assert_eq!(status, StatusCode::CONFLICT, "{protected}");
        assert_eq!(
            body["error"],
            "The collection owner and server administrator always have access."
        );
    }

    let (status, invited) =
        invite(&app, &mira, &workspace, "alex@example.com", json!("viewer")).await;
    assert_eq!(status, StatusCode::OK, "{invited}");
    assert_eq!(invited["effective_role"], "viewer");
    let alex_id = invited["member_id"].as_str().unwrap().to_owned();
    let (status, body) = invite(&app, &mira, &workspace, "alex@example.com", json!("viewer")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body["error"],
        "This user already has access to this workspace."
    );

    let (status, _, alex_state) = admin_call(
        &app,
        Method::GET,
        "me/state",
        Some(&alex.cookie),
        None,
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let alex_ws = alex_state["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["id"] == workspace.as_str())
        .unwrap();
    assert_eq!(alex_ws["role"], "viewer");
    assert_eq!(alex_ws["is_admin"], false);

    let (status, _, updated) = admin_call(
        &app,
        Method::POST,
        &format!("me/workspaces/{workspace}/members/{alex_id}/role"),
        Some(&mira.cookie),
        Some(&mira.csrf),
        Some(json!({"role": "editor"})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["effective_role"], "editor");
    let (status, _, updated) = admin_call(
        &app,
        Method::POST,
        &format!("me/workspaces/{workspace}/members/{alex_id}/role"),
        Some(&mira.cookie),
        Some(&mira.csrf),
        Some(json!({"role": null})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["role_override"], Value::Null);
    assert_eq!(updated["effective_role"], "editor");

    let server_admin_id = session_for(&app, &admin.cookie, &next_peer()).await["member_id"]
        .as_str()
        .unwrap()
        .to_owned();
    for (target, path_suffix) in [
        (mira_id.as_str(), format!("members/{mira_id}/remove")),
        (
            server_admin_id.as_str(),
            format!("members/{server_admin_id}/remove"),
        ),
    ] {
        let (status, _, body) = admin_call(
            &app,
            Method::POST,
            &format!("me/workspaces/{workspace}/{path_suffix}"),
            Some(&mira.cookie),
            Some(&mira.csrf),
            Some(json!({})),
            &next_peer(),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "remove {target}: {body}");
        assert_eq!(
            body["error"],
            "The collection owner and server administrator always have access."
        );
    }
    for target in [mira_id.as_str(), server_admin_id.as_str()] {
        let (status, _, body) = admin_call(
            &app,
            Method::POST,
            &format!("me/workspaces/{workspace}/members/{target}/role"),
            Some(&mira.cookie),
            Some(&mira.csrf),
            Some(json!({"role": "viewer"})),
            &next_peer(),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "role {target}: {body}");
    }

    let (status, _, _) = admin_call(
        &app,
        Method::POST,
        &format!("me/workspaces/{workspace}/members/{alex_id}/remove"),
        Some(&mira.cookie),
        Some(&mira.csrf),
        Some(json!({})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, alex_state) = admin_call(
        &app,
        Method::GET,
        "me/state",
        Some(&alex.cookie),
        None,
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !alex_state["workspaces"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["id"] == workspace.as_str())
    );
    let (status, _, missing) = admin_call(
        &app,
        Method::POST,
        &format!("me/workspaces/{workspace}/members/{}/role", Uuid::new_v4()),
        Some(&mira.cookie),
        Some(&mira.csrf),
        Some(json!({"role": "viewer"})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(missing["error"], "Member not found.");
    db.cleanup().await;
}

#[tokio::test]
async fn non_admin_and_archived_collection_management_follows_v1_semantics() {
    let Some(db) = TestDb::setup().await else {
        return;
    };
    let app = make_app(db.pool.clone());
    let admin = setup_admin(&app, "admin-password").await;
    create_member(
        &app,
        &admin,
        "mira@example.com",
        "Mira",
        "mira-password",
        false,
    )
    .await;
    create_member(
        &app,
        &admin,
        "alex@example.com",
        "Alex",
        "alex-password",
        false,
    )
    .await;
    create_member(
        &app,
        &admin,
        "sam@example.com",
        "Sam",
        "sam-password",
        false,
    )
    .await;
    let mira = signed_in_browser(&app, "mira@example.com", "mira-password", &next_peer()).await;
    let alex = signed_in_browser(&app, "alex@example.com", "alex-password", &next_peer()).await;
    let sam = signed_in_browser(&app, "sam@example.com", "sam-password", &next_peer()).await;
    let workspace = create_workspace(&app, &mira, "Team", "viewer").await;
    let (status, _) = invite(&app, &mira, &workspace, "alex@example.com", json!("viewer")).await;
    assert_eq!(status, StatusCode::OK);

    for (browser, expected) in [
        (&alex, StatusCode::FORBIDDEN),
        (&sam, StatusCode::NOT_FOUND),
    ] {
        let (status, _, body) = admin_call(
            &app,
            Method::POST,
            &format!("me/workspaces/{workspace}"),
            Some(&browser.cookie),
            Some(&browser.csrf),
            Some(json!({"name": "Hijack"})),
            &next_peer(),
        )
        .await;
        assert_eq!(status, expected);
        if expected == StatusCode::FORBIDDEN {
            assert_eq!(
                body["error"],
                "Only the collection admin can manage this workspace."
            );
        } else {
            assert_eq!(body["error"], "Workspace not found.");
        }
        let (status, _, _) = admin_call(
            &app,
            Method::GET,
            &format!("me/workspaces/{workspace}/members"),
            Some(&browser.cookie),
            None,
            None,
            &next_peer(),
        )
        .await;
        assert_eq!(status, expected);
        let (status, _) = invite(
            &app,
            browser,
            &workspace,
            "sam@example.com",
            json!("viewer"),
        )
        .await;
        assert_eq!(status, expected);
        let (status, _, _) = admin_call(
            &app,
            Method::POST,
            &format!("me/workspaces/{workspace}/members/{}/role", Uuid::new_v4()),
            Some(&browser.cookie),
            Some(&browser.csrf),
            Some(json!({"role": "viewer"})),
            &next_peer(),
        )
        .await;
        assert_eq!(status, expected);
        let (status, _, _) = admin_call(
            &app,
            Method::POST,
            &format!(
                "me/workspaces/{workspace}/members/{}/remove",
                Uuid::new_v4()
            ),
            Some(&browser.cookie),
            Some(&browser.csrf),
            Some(json!({})),
            &next_peer(),
        )
        .await;
        assert_eq!(status, expected);
    }

    let (status, _, _) = admin_call(
        &app,
        Method::POST,
        &format!("me/workspaces/{workspace}"),
        Some(&mira.cookie),
        Some(&mira.csrf),
        Some(json!({"name": "Renamed", "archived": true})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let (status, _, body) = admin_call(
        &app,
        Method::POST,
        "workspaces",
        Some(&admin.cookie),
        Some(&admin.csrf),
        Some(json!({"id": workspace, "name": "Team", "archived": true})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, body) = admin_call(
        &app,
        Method::POST,
        &format!("me/workspaces/{workspace}"),
        Some(&mira.cookie),
        Some(&mira.csrf),
        Some(json!({"name": "After archive"})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], "Workspace not found.");
    let (status, _, _) = admin_call(
        &app,
        Method::GET,
        &format!("me/workspaces/{workspace}/members"),
        Some(&mira.cookie),
        None,
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, _) = admin_call(
        &app,
        Method::GET,
        "me/state",
        Some(&mira.cookie),
        None,
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    db.cleanup().await;
}

#[tokio::test]
async fn member_manages_only_own_api_keys() {
    let Some(db) = TestDb::setup().await else {
        return;
    };
    let app = make_app(db.pool.clone());
    let admin = setup_admin(&app, "admin-password").await;
    create_member(
        &app,
        &admin,
        "mira@example.com",
        "Mira",
        "mira-password",
        false,
    )
    .await;
    create_member(
        &app,
        &admin,
        "alex@example.com",
        "Alex",
        "alex-password",
        false,
    )
    .await;
    let mira = signed_in_browser(&app, "mira@example.com", "mira-password", &next_peer()).await;
    let alex = signed_in_browser(&app, "alex@example.com", "alex-password", &next_peer()).await;

    let (status, _, first) = admin_call(
        &app,
        Method::POST,
        "me/keys",
        Some(&mira.cookie),
        Some(&mira.csrf),
        Some(json!({"label": "Laptop", "days": 30})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    assert!(first["key"].as_str().unwrap().contains('.'));
    assert_eq!(first["label"], "Laptop");
    assert!(first["expires_at"].as_i64().unwrap() > now());
    assert!(first["created_at"].as_i64().is_some());
    let first_id = first["id"].as_str().unwrap().to_owned();
    let first_token = first["key"].as_str().unwrap().to_owned();

    let (status, _, second) = admin_call(
        &app,
        Method::POST,
        "me/keys",
        Some(&mira.cookie),
        Some(&mira.csrf),
        Some(json!({"label": "CI", "days": null})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{second}");
    assert_eq!(second["expires_at"], Value::Null);
    let second_id = second["id"].as_str().unwrap().to_owned();

    let (status, _, body) = admin_call(
        &app,
        Method::POST,
        "me/keys",
        Some(&mira.cookie),
        Some(&mira.csrf),
        Some(json!({"label": "Third", "days": 7})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body["error"],
        "You already have two active API keys. Revoke one first."
    );

    let (status, _, state) = admin_call(
        &app,
        Method::GET,
        "me/state",
        Some(&mira.cookie),
        None,
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let keys = state["keys"].as_array().unwrap();
    let old = keys.iter().find(|k| k["id"] == first_id.as_str()).unwrap();
    assert!(old["expires_at"].as_i64().unwrap() <= now() + 15 * 60);

    let (status, _, alex_key) = admin_call(
        &app,
        Method::POST,
        "me/keys",
        Some(&alex.cookie),
        Some(&alex.csrf),
        Some(json!({"label": "Alex", "days": 30})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let alex_key_id = alex_key["id"].as_str().unwrap().to_owned();
    let (status, _, body) = admin_call(
        &app,
        Method::POST,
        "me/keys/revoke",
        Some(&mira.cookie),
        Some(&mira.csrf),
        Some(json!({"id": alex_key_id})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], "API key not found.");
    let (status, _, alex_state) = admin_call(
        &app,
        Method::GET,
        "me/state",
        Some(&alex.cookie),
        None,
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(alex_state["keys"][0]["revoked"], false);

    let (status, _, _) = admin_call(
        &app,
        Method::POST,
        "me/keys/revoke",
        Some(&mira.cookie),
        Some(&mira.csrf),
        Some(json!({"id": second_id})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, body) = admin_call(
        &app,
        Method::POST,
        "me/keys",
        Some(&mira.cookie),
        Some(&mira.csrf),
        Some(json!({"label": "Replacement", "days": 7})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    for days in [0, 366] {
        let (status, _, _) = admin_call(
            &app,
            Method::POST,
            "me/keys",
            Some(&mira.cookie),
            Some(&mira.csrf),
            Some(json!({"label": "Bad", "days": days})),
            &next_peer(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "days {days}");
    }

    let (status, _, _) = v1_call(
        &app,
        Method::GET,
        "workspaces",
        Some(&first_token),
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    db.cleanup().await;
}

#[tokio::test]
async fn successful_console_logins_from_one_office_ip_do_not_use_up_the_ip_budget() {
    let Some(db) = TestDb::setup().await else {
        return;
    };
    let app = make_app(db.pool.clone());
    let _admin = setup_admin(&app, "admin-password").await;
    let hash = cheap_hash("correct-password");
    let peer = "198.51.100.77";
    // More colleagues than the 10-per-minute per-IP budget sign in from one office IP.
    for n in 0..12 {
        let email = format!("colleague{n}@example.com");
        db.insert_member(&email, &format!("Colleague {n}"), Some(&hash), false, false)
            .await;
        let (status, _, body) = sign_in(&app, &email, "correct-password", peer).await;
        assert_eq!(status, StatusCode::OK, "login {n} failed: {body}");
    }
    // Failed attempts are still charged: ten wrong passwords exhaust the budget.
    for n in 0..10 {
        let (status, _, _) = sign_in(&app, "colleague0@example.com", "wrong-password", peer).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "failure {n}");
    }
    let (status, _, _) = sign_in(&app, "colleague1@example.com", "correct-password", peer).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    db.cleanup().await;
}

#[tokio::test]
async fn rate_limits_and_shared_backstop_apply_to_member_console_login() {
    let Some(db) = TestDb::setup().await else {
        return;
    };
    let app = make_app(db.pool.clone());
    let _admin = setup_admin(&app, "admin-password").await;
    let hash = cheap_hash("correct-password");
    db.insert_member("mira@example.com", "Mira", Some(&hash), false, false)
        .await;
    db.insert_member("alex@example.com", "Alex", Some(&hash), false, false)
        .await;
    db.insert_member("disabled@example.com", "Disabled", Some(&hash), true, false)
        .await;

    let guest = open_guest(&app, &next_peer()).await;
    for (email, password) in [
        ("missing@example.com", "wrong-password"),
        ("mira@example.com", "wrong-password"),
        ("disabled@example.com", "correct-password"),
    ] {
        let (status, _, body) = admin_call(
            &app,
            Method::POST,
            "login",
            Some(&guest.cookie),
            Some(&guest.csrf),
            Some(json!({ "email": email, "password": password })),
            &next_peer(),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{email}");
        assert_eq!(body["error"], "Invalid email or password.");
    }

    let peer = "203.0.113.50";
    let guest = open_guest(&app, peer).await;
    for attempt in 0..10 {
        let (status, _, _) = admin_call(
            &app,
            Method::POST,
            "login",
            Some(&guest.cookie),
            Some(&guest.csrf),
            Some(json!({ "email": "mira@example.com", "password": "wrong-password" })),
            peer,
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "attempt {attempt}");
    }
    let (status, headers, _) = admin_call(
        &app,
        Method::POST,
        "login",
        Some(&guest.cookie),
        Some(&guest.csrf),
        Some(json!({ "email": "mira@example.com", "password": "wrong-password" })),
        peer,
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(headers[header::RETRY_AFTER], "60");

    let peer = "203.0.113.51";
    let guest = open_guest(&app, peer).await;
    for attempt in 0..10 {
        let (status, _, _) = admin_call(
            &app,
            Method::POST,
            "login",
            Some(&guest.cookie),
            Some(&guest.csrf),
            Some(json!({ "email": "alex@example.com", "password": "wrong-password" })),
            peer,
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "alex attempt {attempt}");
    }
    let (status, _, _) = admin_call(
        &app,
        Method::POST,
        "login",
        Some(&guest.cookie),
        Some(&guest.csrf),
        Some(json!({ "email": "alex@example.com", "password": "wrong-password" })),
        peer,
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    let other_peer = "203.0.113.52";
    let other_guest = open_guest(&app, other_peer).await;
    let (status, _, _) = admin_call(
        &app,
        Method::POST,
        "login",
        Some(&other_guest.cookie),
        Some(&other_guest.csrf),
        Some(json!({ "email": "alex@example.com", "password": "wrong-password" })),
        other_peer,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Shared AccountBackstop across desktop and admin login for a normal member.
    db.insert_member(
        "backstop@example.com",
        "Backstop",
        Some(&hash),
        false,
        false,
    )
    .await;
    let guest = open_guest(&app, "10.99.0.1").await;
    for attempt in 0..100u32 {
        let peer = format!("10.98.{}.{}", (attempt / 250) + 1, (attempt % 250) + 1);
        if attempt % 2 == 0 {
            let (status, _, _) = admin_call(
                &app,
                Method::POST,
                "login",
                Some(&guest.cookie),
                Some(&guest.csrf),
                Some(json!({ "email": "backstop@example.com", "password": "wrong-password" })),
                &peer,
            )
            .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "admin attempt {attempt}");
        } else {
            let (status, _, _) = v1_call(
                &app,
                Method::POST,
                "auth/login",
                None,
                Some(json!({ "email": "backstop@example.com", "password": "wrong-password" })),
                &peer,
            )
            .await;
            assert_eq!(
                status,
                StatusCode::UNAUTHORIZED,
                "desktop attempt {attempt}"
            );
        }
    }
    let (status, _, _) = admin_call(
        &app,
        Method::POST,
        "login",
        Some(&guest.cookie),
        Some(&guest.csrf),
        Some(json!({ "email": "backstop@example.com", "password": "correct-password" })),
        "10.97.0.1",
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    let (status, _, _) = v1_call(
        &app,
        Method::POST,
        "auth/login",
        None,
        Some(json!({ "email": "backstop@example.com", "password": "correct-password" })),
        "10.97.0.2",
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);

    let (status, _, _) = sign_in(&app, "alex@example.com", "correct-password", "10.97.0.3").await;
    assert_eq!(status, StatusCode::OK);
    db.cleanup().await;
}

#[tokio::test]
async fn disabled_member_cannot_sign_in_and_active_sessions_are_revoked() {
    let Some(db) = TestDb::setup().await else {
        return;
    };
    let app = make_app(db.pool.clone());
    let admin = setup_admin(&app, "admin-password").await;
    let member_id = create_member(
        &app,
        &admin,
        "mira@example.com",
        "Mira",
        "member-password",
        false,
    )
    .await;
    let member = signed_in_browser(&app, "mira@example.com", "member-password", &next_peer()).await;
    let (status, _, _) = admin_call(
        &app,
        Method::GET,
        "me/state",
        Some(&member.cookie),
        None,
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, body) = admin_call(
        &app,
        Method::POST,
        "members",
        Some(&admin.cookie),
        Some(&admin.csrf),
        Some(json!({"id": member_id, "disabled": true})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, _, _) = admin_call(
        &app,
        Method::GET,
        "me/state",
        Some(&member.cookie),
        None,
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let session = session_for(&app, &member.cookie, &next_peer()).await;
    assert_eq!(session["authenticated"], false);
    let (status, _, body) =
        sign_in(&app, "mira@example.com", "member-password", &next_peer()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "Invalid email or password.");
    db.cleanup().await;
}

#[tokio::test]
async fn password_change_and_reset_revoke_web_and_desktop_sessions_without_affecting_other_members()
{
    let Some(db) = TestDb::setup().await else {
        return;
    };
    let app = make_app(db.pool.clone());
    let admin = setup_admin(&app, "admin-password").await;
    let mira_id = create_member(
        &app,
        &admin,
        "mira@example.com",
        "Mira",
        "mira-password",
        false,
    )
    .await;
    create_member(
        &app,
        &admin,
        "alex@example.com",
        "Alex",
        "alex-password",
        false,
    )
    .await;

    let mira_one = signed_in_browser(&app, "mira@example.com", "mira-password", &next_peer()).await;
    let mira_two = signed_in_browser(&app, "mira@example.com", "mira-password", &next_peer()).await;
    let alex_web = signed_in_browser(&app, "alex@example.com", "alex-password", &next_peer()).await;

    let (status, _, desktop) = v1_call(
        &app,
        Method::POST,
        "auth/login",
        None,
        Some(json!({"email": "mira@example.com", "password": "mira-password"})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let desktop_token = desktop["token"].as_str().unwrap().to_owned();
    let (status, _, key) = admin_call(
        &app,
        Method::POST,
        "me/keys",
        Some(&mira_one.cookie),
        Some(&mira_one.csrf),
        Some(json!({"label": "Manual", "days": 30})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let manual_token = key["key"].as_str().unwrap().to_owned();

    let (status, headers, body) = admin_call(
        &app,
        Method::POST,
        "me/password",
        Some(&mira_one.cookie),
        Some(&mira_one.csrf),
        Some(json!({
            "current_password": "mira-password",
            "new_password": "mira-new-password"
        })),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rotated = cookie_from_headers(&headers);
    assert_eq!(body["must_change_password"], false);
    for stale in [&mira_one.cookie, &mira_two.cookie] {
        let (status, _, _) = admin_call(
            &app,
            Method::GET,
            "me/state",
            Some(stale),
            None,
            None,
            &next_peer(),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (status, _, _) = admin_call(
        &app,
        Method::GET,
        "me/state",
        Some(&rotated),
        None,
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = v1_call(
        &app,
        Method::GET,
        "workspaces",
        Some(&desktop_token),
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, _) = v1_call(
        &app,
        Method::GET,
        "workspaces",
        Some(&manual_token),
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = admin_call(
        &app,
        Method::GET,
        "me/state",
        Some(&alex_web.cookie),
        None,
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Desktop password change revokes that member's web sessions too.
    let (status, _, alex_desktop) = v1_call(
        &app,
        Method::POST,
        "auth/login",
        None,
        Some(json!({"email": "alex@example.com", "password": "alex-password"})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let alex_token = alex_desktop["token"].as_str().unwrap().to_owned();
    let (status, _, _) = v1_call(
        &app,
        Method::POST,
        "account/password",
        Some(&alex_token),
        Some(json!({
            "current_password": "alex-password",
            "new_password": "alex-new-password"
        })),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _, _) = admin_call(
        &app,
        Method::GET,
        "me/state",
        Some(&alex_web.cookie),
        None,
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Admin password reset revokes the member's web sessions.
    let (status, _, _) = admin_call(
        &app,
        Method::POST,
        "members",
        Some(&admin.cookie),
        Some(&admin.csrf),
        Some(json!({
            "id": mira_id,
            "password": "temporary-password",
            "must_change_password": true
        })),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = admin_call(
        &app,
        Method::GET,
        "me/state",
        Some(&rotated),
        None,
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let mira_temp =
        signed_in_browser(&app, "mira@example.com", "temporary-password", &next_peer()).await;
    let (status, _, _) = admin_call(
        &app,
        Method::GET,
        "me/state",
        Some(&mira_temp.cookie),
        None,
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = admin_call(
        &app,
        Method::POST,
        "members",
        Some(&admin.cookie),
        Some(&admin.csrf),
        Some(json!({
            "id": mira_id,
            "password": "temporary-password-2",
            "must_change_password": true
        })),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = admin_call(
        &app,
        Method::GET,
        "me/state",
        Some(&mira_temp.cookie),
        None,
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Server-admin password change revokes only the admin's other web sessions.
    let admin_two =
        signed_in_browser(&app, "admin@example.com", "admin-password", &next_peer()).await;
    let alex_web_two =
        signed_in_browser(&app, "alex@example.com", "alex-new-password", &next_peer()).await;
    let (status, headers, body) = admin_call(
        &app,
        Method::POST,
        "account",
        Some(&admin.cookie),
        Some(&admin.csrf),
        Some(json!({
            "current_password": "admin-password",
            "new_password": "admin-new-password"
        })),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let admin_rotated = cookie_from_headers(&headers);
    let (status, _, _) = admin_call(
        &app,
        Method::GET,
        "state",
        Some(&admin_two.cookie),
        None,
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, _) = admin_call(
        &app,
        Method::GET,
        "state",
        Some(&admin_rotated),
        None,
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = admin_call(
        &app,
        Method::GET,
        "me/state",
        Some(&alex_web_two.cookie),
        None,
        None,
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    db.cleanup().await;
}

#[tokio::test]
async fn server_admin_2fa_does_not_prompt_normal_members() {
    let Some(db) = TestDb::setup().await else {
        return;
    };
    let app = make_app(db.pool.clone());
    let admin = setup_admin(&app, "admin-password").await;
    create_member(
        &app,
        &admin,
        "mira@example.com",
        "Mira",
        "member-password",
        false,
    )
    .await;

    let (status, _, start) = admin_call(
        &app,
        Method::POST,
        "account/2fa/start",
        Some(&admin.cookie),
        Some(&admin.csrf),
        Some(json!({"current_password": "admin-password"})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{start}");
    let secret = start["totp_secret"].as_str().unwrap();
    let code = totp_code(secret, now());
    let (status, _, enabled) = admin_call(
        &app,
        Method::POST,
        "account/2fa/enable",
        Some(&admin.cookie),
        Some(&admin.csrf),
        Some(json!({"otp": code})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{enabled}");
    assert_eq!(enabled["recovery_codes"].as_array().unwrap().len(), 10);

    let guest = open_guest(&app, &next_peer()).await;
    let (status, _, body) = admin_call(
        &app,
        Method::POST,
        "login",
        Some(&guest.cookie),
        Some(&guest.csrf),
        Some(json!({"email": "admin@example.com", "password": "admin-password"})),
        &next_peer(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["mfa_required"], true);

    let member = signed_in_browser(&app, "mira@example.com", "member-password", &next_peer()).await;
    let session = session_for(&app, &member.cookie, &next_peer()).await;
    assert_eq!(session["kind"], "member");
    assert_eq!(session["must_change_password"], false);
    db.cleanup().await;
}
