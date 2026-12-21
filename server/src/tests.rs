use super::*;
use crate::limits::{AccountBackstop, TrustedProxies};
use axum::{body::to_bytes, extract::ConnectInfo};
use sqlx::postgres::PgConnectOptions;
use tower::ServiceExt;

const INSTANCE: &str = "474ac806-16de-4b44-b42a-f04e3dec5a61";

async fn app() -> Router {
    app_with(TrustedProxies::default()).await
}

async fn app_with(trusted: TrustedProxies) -> Router {
    let pool = PgPoolOptions::new().connect_lazy_with(PgConnectOptions::new_without_pgpass());
    // Even if a test request reaches a query, no connection is possible.
    pool.close().await;
    router(
        pool,
        Some("https://server.example".into()),
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/site"),
        Arc::new(RwLock::new(Info {
            instance_id: INSTANCE.into(),
            name: "Example".into(),
            versions: vec![API_VERSION],
            setup_required: false,
        })),
        trusted,
        AccountBackstop::new(),
    )
}

#[tokio::test]
async fn root_redirects_to_admin_panel() {
    let app = app().await;
    let response = app
        .oneshot(Request::get("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(response.headers()[header::LOCATION], "/admin/");
}

#[tokio::test]
async fn discovery_works_without_auth_and_returns_the_configured_identity() {
    let app = app().await;
    let request = Request::get("/v1/info").body(Body::empty()).unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
    let info: Info = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(info.instance_id, INSTANCE);
    assert_eq!(info.versions, [API_VERSION]);
    assert_eq!(info.name, "Example");
}

#[tokio::test]
async fn neither_a_cookie_nor_a_query_key_can_open_a_desktop_route() {
    let app = app().await;
    for (method, path) in [
        (Method::GET, ""),
        (Method::GET, "/w"),
        (Method::GET, "/w/items/i"),
        (Method::GET, "/w/revisions"),
        (Method::GET, "/w/revisions/42"),
        (Method::PUT, "/w/items/i"),
        (Method::PATCH, "/w/items/i"),
        (Method::DELETE, "/w/items/i"),
    ] {
        let request = Request::builder()
            .method(method)
            .uri(format!("/v1/workspaces{path}?key=synthetic"))
            .header(header::COOKIE, "aether_admin=synthetic")
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(response.headers()[header::WWW_AUTHENTICATE], "Bearer");
        assert!(
            to_bytes(response.into_body(), 128)
                .await
                .unwrap()
                .is_empty()
        );
    }
}

#[tokio::test]
async fn changing_forwarded_addresses_cannot_bypass_a_peer_limit() {
    let app = app().await;
    for attempt in 0..=32 {
        let request = Request::get("/v1/workspaces")
            .extension(ConnectInfo("192.0.2.9:4000".parse::<SocketAddr>().unwrap()))
            .header("x-forwarded-for", format!("192.0.2.{attempt}"))
            .header(header::AUTHORIZATION, "Bearer invalid")
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        if attempt == 32 {
            assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
            assert_eq!(response.headers()[header::RETRY_AFTER], "60");
        } else {
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        }
    }
}

#[tokio::test]
async fn serve_the_site_and_client_routes_but_not_api_typos_or_paths_outside_the_site() {
    let app = app().await;
    for path in [
        "/admin",
        "/admin/",
        "/admin/index.html",
        "/admin/people/one",
    ] {
        let response = app
            .clone()
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "text/html");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(
            response.headers()[header::CONTENT_SECURITY_POLICY],
            "default-src 'self'; frame-ancestors 'none'; object-src 'none'; base-uri 'none'"
        );
        let bytes = to_bytes(response.into_body(), 256).await.unwrap();
        assert_eq!(&bytes[..], include_bytes!("../tests/site/index.html"));
    }
    for path in [
        "/v1/unknown",
        "/admin/api/missing",
        "/admin/../Cargo.toml",
        "/admin/%2e%2e/Cargo.toml",
        "/admin/missing.js",
    ] {
        let response = app
            .clone()
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
}

#[test]
fn public_url_accepts_https_and_loopback_http_without_paths() {
    assert_eq!(
        origin("https://server.example:8443/").as_deref(),
        Some("https://server.example:8443")
    );
    assert_eq!(
        origin("https://server.example:443").as_deref(),
        Some("https://server.example")
    );
    assert_eq!(
        origin("http://localhost:8080/").as_deref(),
        Some("http://localhost:8080")
    );
    assert_eq!(
        origin("http://127.0.0.1:8080").as_deref(),
        Some("http://127.0.0.1:8080")
    );
    assert_eq!(
        origin("http://[::1]:8080").as_deref(),
        Some("http://[::1]:8080")
    );
    for bad in [
        "https://user@server.example",
        "http://server.example",
        "http://localhost.example",
        "https://server.example/admin/..",
        "https://server.example?x",
        "https://server.example#x",
    ] {
        assert!(origin(bad).is_none(), "{bad}");
    }
}

#[tokio::test]
async fn cookie_or_query_auth_cannot_open_new_desktop_account_or_workspace_routes() {
    let app = app().await;
    let workspace = "123e4567-e89b-12d3-a456-426614174001";
    let member = "123e4567-e89b-12d3-a456-426614174002";
    for (method, path) in [
        (Method::GET, "/v1/workspaces"),
        (Method::POST, "/v1/workspaces"),
        (Method::PATCH, &format!("/v1/workspaces/{workspace}")),
        (Method::GET, &format!("/v1/workspaces/{workspace}/members")),
        (Method::POST, &format!("/v1/workspaces/{workspace}/members")),
        (
            Method::PATCH,
            &format!("/v1/workspaces/{workspace}/members/{member}"),
        ),
        (
            Method::DELETE,
            &format!("/v1/workspaces/{workspace}/members/{member}"),
        ),
        (Method::POST, "/v1/auth/logout"),
        (Method::POST, "/v1/account/password"),
        (Method::GET, "/v1/account/keys"),
        (Method::POST, "/v1/account/keys"),
        (Method::DELETE, &format!("/v1/account/keys/{member}")),
    ] {
        let request = Request::builder()
            .method(method)
            .uri(format!("{path}?key=synthetic"))
            .header(header::COOKIE, "aether_admin=synthetic")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"synthetic":true}"#))
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(response.headers()[header::WWW_AUTHENTICATE], "Bearer");
    }
}

#[tokio::test]
async fn login_is_rate_limited_after_ten_failed_attempts_per_peer() {
    let app = app().await;
    for attempt in 0..=10 {
        let request = Request::post("/v1/auth/login")
            .extension(ConnectInfo(
                "192.0.2.10:4000".parse::<SocketAddr>().unwrap(),
            ))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"email":"missing@example.com","password":"wrong-password"}"#,
            ))
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        if attempt == 10 {
            assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
            assert_eq!(response.headers()[header::RETRY_AFTER], "60");
        } else {
            assert_ne!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        }
    }
}

#[tokio::test]
async fn auth_setup_and_login_validate_input_before_opening_a_transaction() {
    let app = app().await;
    for (path, body, expected) in [
        (
            "/v1/auth/setup",
            r#"{"email":"not-an-email","password":"synthetic-password"}"#,
            StatusCode::BAD_REQUEST,
        ),
        (
            "/v1/auth/setup",
            r#"{"email":"admin@example.com","password":"short"}"#,
            StatusCode::BAD_REQUEST,
        ),
        (
            "/v1/auth/setup",
            r#"{"email":"admin@example.com","password":"synthetic-password","extra":true}"#,
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        ("/v1/auth/setup", "{", StatusCode::BAD_REQUEST),
        (
            "/v1/auth/login",
            r#"{"email":"admin@example.com","password":"synthetic-password","extra":true}"#,
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        ("/v1/auth/login", "{", StatusCode::BAD_REQUEST),
    ] {
        let request = Request::post(path)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), expected, "{path} {body}");
    }
}

#[tokio::test]
async fn login_failures_from_other_peers_do_not_lock_one_email() {
    let app = app().await;
    for attempt in 0..=10 {
        let request = Request::post("/v1/auth/login")
            .extension(ConnectInfo(
                format!("192.0.2.{}:4000", attempt + 1)
                    .parse::<SocketAddr>()
                    .unwrap(),
            ))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"email":"  Missing@Example.com ","password":"wrong-password"}"#,
            ))
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        assert_ne!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    }
}

#[tokio::test]
async fn trusted_proxy_forwarded_for_controls_client_ip_limits() {
    let app = app_with(TrustedProxies::parse("10.0.0.0/8, 192.0.2.1").unwrap()).await;
    let login = |peer: &str, forwarded: Option<&str>| {
        let mut request = Request::post("/v1/auth/login")
            .extension(ConnectInfo(peer.parse::<SocketAddr>().unwrap()))
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(forwarded) = forwarded {
            request = request.header("x-forwarded-for", forwarded);
        }
        request
            .body(Body::from(
                r#"{"email":"missing@example.com","password":"wrong-password"}"#,
            ))
            .unwrap()
    };
    for attempt in 0..=10 {
        let response = app
            .clone()
            .oneshot(login("10.0.0.1:4000", Some("198.51.100.7")))
            .await
            .unwrap();
        if attempt == 10 {
            assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        } else {
            assert_ne!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        }
    }
    // A spoofed leftmost entry does not change the rightmost untrusted client IP.
    let response = app
        .clone()
        .oneshot(login(
            "10.0.0.1:4000",
            Some("203.0.113.9, 198.51.100.7, 10.0.0.2"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    // Another client behind the same trusted proxy gets its own budget.
    let response = app
        .clone()
        .oneshot(login("10.0.0.1:4000", Some("198.51.100.8")))
        .await
        .unwrap();
    assert_ne!(response.status(), StatusCode::TOO_MANY_REQUESTS);

    // An untrusted peer cannot rotate its bucket with X-Forwarded-For.
    for attempt in 0..=10 {
        let response = app
            .clone()
            .oneshot(login(
                "192.0.2.50:4000",
                Some(&format!("198.51.100.{}", attempt + 1)),
            ))
            .await
            .unwrap();
        if attempt == 10 {
            assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        } else {
            assert_ne!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        }
    }
}
