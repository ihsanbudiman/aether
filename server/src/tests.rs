use super::*;
use axum::{body::to_bytes, extract::ConnectInfo};
use sqlx::postgres::PgConnectOptions;
use tower::ServiceExt;

const INSTANCE: &str = "474ac806-16de-4b44-b42a-f04e3dec5a61";

async fn app() -> Router {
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
        })),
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
