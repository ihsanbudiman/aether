use super::*;
use axum::body::{Body, to_bytes};
use serde_json::Value;
use shared::API_VERSION;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tower::ServiceExt;

const ORIGIN: &str = "https://admin.example:8443";

fn info() -> Arc<RwLock<Info>> {
    Arc::new(RwLock::new(Info {
        instance_id: "474ac806-16de-4b44-b42a-f04e3dec5a61".into(),
        name: "Example".into(),
        versions: vec![API_VERSION],
        setup_required: false,
    }))
}

async fn reject(request: Request, status: StatusCode) {
    reject_with_origin(request, status, Some(ORIGIN.into())).await;
}

async fn reject_with_origin(request: Request, status: StatusCode, origin: Option<String>) {
    // No test may connect. Even an accidental SQL call must fail before I/O.
    let pool = PgPoolOptions::new().connect_lazy_with(PgConnectOptions::new_without_pgpass());
    pool.close().await;
    let app = Router::new().nest(
        "/admin/api",
        router(
            pool,
            origin,
            info(),
            crate::limits::TrustedProxies::default(),
            crate::limits::AccountBackstop::new(),
        ),
    );
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), status);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
    let bytes = to_bytes(response.into_body(), 1024).await.unwrap();
    let error = serde_json::from_slice::<Value>(&bytes).unwrap();
    assert!(error["error"].is_string());
    assert!(!error.to_string().contains("synthetic"));
}

fn write(endpoint: &str) -> Request {
    let session = credentials::token().unwrap();
    Request::post(format!("/admin/api/{endpoint}"))
        .header(header::HOST, "admin.example:8443")
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, format!("other=foo; aether_admin={session}"))
        .header("x-csrf-token", credentials::csrf(&session))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"synthetic":true}"#))
        .unwrap()
}

#[tokio::test]
async fn desktop_keys_do_not_authenticate_any_management_route() {
    for endpoint in ["session", "state", "me/state"] {
        let request = Request::get(format!("/admin/api/{endpoint}"))
            .header(header::AUTHORIZATION, "Bearer synthetic")
            .body(Body::empty())
            .unwrap();
        reject(request, StatusCode::UNAUTHORIZED).await;
    }
    for path in [
        "keys",
        "me/password",
        "me/workspaces",
        "me/workspaces/123e4567-e89b-12d3-a456-426614174001",
        "me/workspaces/123e4567-e89b-12d3-a456-426614174001/members",
        "me/keys",
        "me/keys/revoke",
    ] {
        let mut request = write(path);
        request.headers_mut().insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer synthetic"),
        );
        reject(request, StatusCode::UNAUTHORIZED).await;
    }
    let anonymous = Request::get("/admin/api/state")
        .body(Body::empty())
        .unwrap();
    reject(anonymous, StatusCode::UNAUTHORIZED).await;
}

#[tokio::test]
async fn every_write_checks_origin_and_session_bound_csrf_before_reading_json() {
    for path in [
        "setup",
        "login",
        "logout",
        "settings",
        "account",
        "account/2fa/start",
        "account/2fa/enable",
        "account/2fa/disable",
        "workspaces",
        "members",
        "members/bulk",
        "access",
        "keys",
        "revoke",
        "me/password",
        "me/workspaces",
        "me/workspaces/123e4567-e89b-12d3-a456-426614174001",
        "me/workspaces/123e4567-e89b-12d3-a456-426614174001/members",
        "me/workspaces/123e4567-e89b-12d3-a456-426614174001/members/123e4567-e89b-12d3-a456-426614174002/role",
        "me/workspaces/123e4567-e89b-12d3-a456-426614174001/members/123e4567-e89b-12d3-a456-426614174002/remove",
        "me/keys",
        "me/keys/revoke",
    ] {
        let mut request = write(path);
        request.headers_mut().remove("origin");
        reject(request, StatusCode::FORBIDDEN).await;
        let mut request = write(path);
        request.headers_mut().remove("x-csrf-token");
        reject(request, StatusCode::FORBIDDEN).await;
        let mut request = write(path);
        let swapped = credentials::csrf(&credentials::token().unwrap());
        request
            .headers_mut()
            .insert("x-csrf-token", swapped.parse().unwrap());
        reject(request, StatusCode::FORBIDDEN).await;
        reject(write(path), StatusCode::UNPROCESSABLE_ENTITY).await;
    }
}

#[tokio::test]
async fn exact_origin_and_unambiguous_headers_are_required() {
    for wrong in [
        "https://admin.example",
        "https://admin.example:8443/",
        "https://admin.example.evil:8443",
        "null",
    ] {
        let mut request = write("setup");
        request
            .headers_mut()
            .insert(header::ORIGIN, wrong.parse().unwrap());
        reject(request, StatusCode::FORBIDDEN).await;
    }
    for name in ["origin", "x-csrf-token", "cookie"] {
        let mut request = write("setup");
        let value = request.headers()[name].clone();
        request.headers_mut().append(name, value);
        reject(request, StatusCode::FORBIDDEN).await;
    }
}

#[tokio::test]
async fn zero_config_mode_enforces_same_origin_against_host_header() {
    let mut valid = write("workspaces");
    valid
        .headers_mut()
        .insert(header::HOST, "localhost:8080".parse().unwrap());
    valid
        .headers_mut()
        .insert(header::ORIGIN, "http://localhost:8080".parse().unwrap());
    *valid.body_mut() = Body::from(r#"{"name":"Local"}"#);
    // Reaches the closed pool, proving Origin == Host passed.
    reject_with_origin(valid, StatusCode::INTERNAL_SERVER_ERROR, None).await;

    let mut mismatched = write("workspaces");
    mismatched
        .headers_mut()
        .insert(header::HOST, "localhost:8080".parse().unwrap());
    mismatched
        .headers_mut()
        .insert(header::ORIGIN, "http://evil.example".parse().unwrap());
    *mismatched.body_mut() = Body::from(r#"{"name":"Local"}"#);
    reject_with_origin(mismatched, StatusCode::FORBIDDEN, None).await;
}

#[tokio::test]
async fn valid_browser_commands_reach_storage_without_echoing_sensitive_input() {
    for (path, body) in [
        (
            "setup",
            json!({"username":"admin","password":"synthetic-password","server_name":"North"}),
        ),
        (
            "login",
            json!({"username":"admin","password":"synthetic-password"}),
        ),
        ("settings", json!({"server_name":"North"})),
        (
            "account",
            json!({"current_password":"synthetic-password","username":"owner"}),
        ),
        (
            "account/2fa/start",
            json!({"current_password":"synthetic-password"}),
        ),
        ("account/2fa/enable", json!({"otp":"123456"})),
        (
            "account/2fa/disable",
            json!({"current_password":"synthetic-password"}),
        ),
        (
            "workspaces",
            json!({"name":"North","id":"w","archived":true}),
        ),
        (
            "workspaces",
            json!({"name":"North","default_role":"editor"}),
        ),
        (
            "members",
            json!({"name":"Mira","email":"mira@example.com","password":"synthetic-password","must_change_password":true}),
        ),
        (
            "members",
            json!({"id":"m","name":"Mira","email":"mira@example.com","password":"synthetic-password"}),
        ),
        (
            "access",
            json!({"member_id":"m","workspace_id":"w","role":null}),
        ),
        (
            "access",
            json!({"member_id":"m","workspace_id":"w","role":"default"}),
        ),
        (
            "access",
            json!({"updates":[{"member_id":"m","workspace_id":"w","role":"editor"}]}),
        ),
        (
            "members/bulk",
            json!({"users":[{"email":"mira@example.com"}],"initial_password":"synthetic-password"}),
        ),
        ("keys", json!({"member_id":"m","days":90})),
        ("keys", json!({"member_id":"m","days":null})),
        ("revoke", json!({"id":"k"})),
    ] {
        let mut request = write(path);
        *request.body_mut() = Body::from(body.to_string());
        // The closed pool rejects the transaction, not the request schema.
        reject(request, StatusCode::INTERNAL_SERVER_ERROR).await;
    }
}

#[tokio::test]
async fn setup_and_account_validate_password_length() {
    let mut short = write("setup");
    *short.body_mut() = Body::from(r#"{"username":"admin","password":"short"}"#);
    reject(short, StatusCode::BAD_REQUEST).await;

    let mut empty_update = write("account");
    *empty_update.body_mut() = Body::from(r#"{"current_password":"synthetic-password"}"#);
    reject(empty_update, StatusCode::BAD_REQUEST).await;
}

#[tokio::test]
async fn bulk_members_and_member_fields_validate_before_storage() {
    for (body, expected) in [
        (
            json!({"users":[],"initial_password":"synthetic-password"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"users":(0..51).map(|i| json!({"email":format!("user{i}@example.com")})).collect::<Vec<_>>(),"initial_password":"synthetic-password"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"users":[{"email":"not-an-email"}],"initial_password":"synthetic-password"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"users":[{"email":"mira@example.com"}],"initial_password":"short"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"users":[{"email":"mira@example.com"},{"email":"MIRA@example.com"}],"initial_password":"synthetic-password"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"users":[{"email":"mira@example.com"}],"initial_password":"synthetic-password","extra":true}),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
    ] {
        let mut request = write("members/bulk");
        *request.body_mut() = Body::from(body.to_string());
        reject(request, expected).await;
    }

    let mut missing_email = write("members");
    *missing_email.body_mut() = Body::from(r#"{"name":"Mira"}"#);
    reject(missing_email, StatusCode::BAD_REQUEST).await;

    let mut bad_email = write("members");
    *bad_email.body_mut() = Body::from(r#"{"name":"Mira","email":"not-an-email"}"#);
    reject(bad_email, StatusCode::BAD_REQUEST).await;

    let mut short_password = write("members");
    *short_password.body_mut() =
        Body::from(r#"{"name":"Mira","email":"mira@example.com","password":"short"}"#);
    reject(short_password, StatusCode::BAD_REQUEST).await;
}

#[tokio::test]
async fn forged_cookie_member_creation_is_rejected_before_hashing() {
    for (path, body) in [
        (
            "members",
            json!({"email":"mira@example.com","password":"synthetic-password"}),
        ),
        (
            "members/bulk",
            json!({"users":[{"email":"mira@example.com"}],"initial_password":"synthetic-password"}),
        ),
    ] {
        crate::credentials::reset_hash_calls();
        let mut request = write(path);
        *request.body_mut() = Body::from(body.to_string());
        reject(request, StatusCode::INTERNAL_SERVER_ERROR).await;
        assert_eq!(crate::credentials::hash_calls(), 0, "{path}");
    }
}

#[tokio::test]
async fn non_get_verbs_require_origin_and_session_bound_csrf() {
    for method in [Method::PATCH, Method::DELETE, Method::PUT] {
        let request = Request::builder()
            .method(method.clone())
            .uri("/admin/api/state")
            .header(header::HOST, "admin.example:8443")
            .body(Body::empty())
            .unwrap();
        reject(request, StatusCode::FORBIDDEN).await;

        let mut request = write("state");
        *request.method_mut() = method.clone();
        request.headers_mut().remove("origin");
        reject(request, StatusCode::FORBIDDEN).await;
    }
}

#[tokio::test]
async fn member_input_validation_runs_before_storage() {
    let mut short = write("me/password");
    *short.body_mut() =
        Body::from(r#"{"current_password":"synthetic-password","new_password":"short"}"#);
    reject(short, StatusCode::BAD_REQUEST).await;

    let long_password = "a".repeat(257);
    let mut long = write("me/password");
    *long.body_mut() = Body::from(
        json!({"current_password":"synthetic-password","new_password":long_password}).to_string(),
    );
    reject(long, StatusCode::BAD_REQUEST).await;

    let mut empty_name = write("me/workspaces");
    *empty_name.body_mut() = Body::from(r#"{"name":"   ","default_role":"viewer"}"#);
    reject(empty_name, StatusCode::BAD_REQUEST).await;

    for days in [0, 366] {
        let mut bad_days = write("me/keys");
        *bad_days.body_mut() = Body::from(json!({"label":"Test","days":days}).to_string());
        reject(bad_days, StatusCode::BAD_REQUEST).await;
    }
}
