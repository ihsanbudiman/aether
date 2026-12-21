use super::*;
use reqwest::header::COOKIE;
use shared::{LoginRequest, Mutation, Role, SetupRequest, SharedAuth, SharedItem, SharedKind};
use std::io::{BufRead, BufReader, Read, Write};
use std::thread;

const URL: &str = "https://north.example:8443";
const SERVER: &str = "123e4567-e89b-12d3-a456-426614174000";
const WORKSPACE: &str = "123e4567-e89b-12d3-a456-426614174001";
const ID: &str = "123e4567-e89b-12d3-a456-426614174002";
const KEY: &str = "synthetic-key-only";

// No requests leave the process. Inspect the public request and supply the response in memory.
fn connect(instance: &str, version: u32) -> Result<Client, Error> {
    Client::connect(
        |secure| build_http(Http::builder().tls_built_in_root_certs(false), secure),
        URL,
        KEY,
        Some(SERVER),
        |request| {
            let request = request.build().unwrap();
            assert_eq!(request.method(), Method::GET);
            assert_eq!(request.url().as_str(), format!("{URL}/v1/info"));
            assert!(!request.headers().contains_key(AUTHORIZATION));
            assert!(!request.headers().contains_key(COOKIE));
            assert!(request.body().is_none());
            Ok(Info {
                instance_id: instance.into(),
                name: "North".into(),
                versions: vec![version],
                setup_required: false,
            })
        },
    )
}

#[test]
fn origins_cannot_smuggle_credentials_or_normalized_paths() {
    assert_eq!(
        origin(" HTTPS://NORTH.example:443/ ").unwrap(),
        "https://north.example"
    );
    assert_eq!(origin("https://[::1]:8443/").unwrap(), "https://[::1]:8443");
    assert_eq!(
        origin("http://localhost:8080/").unwrap(),
        "http://localhost:8080"
    );
    assert_eq!(
        origin("http://127.0.0.1:8080").unwrap(),
        "http://127.0.0.1:8080"
    );
    assert_eq!(origin("http://[::1]:8080").unwrap(), "http://[::1]:8080");
    for bad in [
        "http://north.example",
        "http://localhost.example",
        "https://user:pass@north.example",
        "https://@north.example",
        "https://north.example?key",
        "https://north.example#",
        "https://north.example/./",
        "https://north.example/%2e%2e",
        "https://north.example/team/..",
        "https:///north.example",
        "https://north.example\\",
        "https://north.ex\nample",
        "https://north.example:0",
    ] {
        assert!(origin(bad).is_err(), "{bad}");
    }
}

#[test]
fn changed_identity_or_api_never_yields_an_authenticated_client() {
    for (instance, version) in [
        (WORKSPACE, API_VERSION),
        (SERVER, API_VERSION + 1),
        ("invalid", API_VERSION),
    ] {
        let error = connect(instance, version).err().unwrap();
        assert_eq!(error.status(), None);
        assert!(!format!("{error:?} {error}").contains(KEY));
    }
    let client = connect(SERVER, API_VERSION).unwrap();
    let request = client.request(Method::GET, "").build().unwrap();
    assert_eq!(request.url().as_str(), format!("{URL}/v1/workspaces"));
    assert_eq!(request.headers()[AUTHORIZATION], format!("Bearer {KEY}"));
    assert!(request.headers()[AUTHORIZATION].is_sensitive());
    assert!(!format!("{request:?}").contains(KEY));
    assert!(!request.headers().contains_key(COOKIE));
}

#[test]
fn only_create_uses_a_wildcard_and_deletes_keep_their_operation_id() {
    let client = connect(SERVER, API_VERSION).unwrap();
    for (action, method, version) in [
        (Action::Create, Method::PUT, None),
        (Action::Update, Method::PATCH, Some(5)),
        (Action::Restore, Method::PATCH, Some(5)),
        (Action::Delete, Method::DELETE, Some(5)),
    ] {
        let op = Operation {
            id: ID.into(),
            version,
            mutation: Mutation {
                operation_id: uuid::Uuid::new_v4().to_string(),
                action,
                item: (action != Action::Delete).then(|| SharedItem {
                    id: ID.into(),
                    parent_id: None,
                    name: "Orders".into(),
                    description: String::new(),
                    auth: SharedAuth::default(),
                    kind: SharedKind::Folder {},
                }),
            },
        };
        let request = client
            .write_request(WORKSPACE, &op)
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(request.method(), method);
        assert_eq!(
            request.url().as_str(),
            format!("{URL}/v1/workspaces/{WORKSPACE}/items/{ID}")
        );
        assert_eq!(
            request.headers().get(IF_MATCH).map(|v| v.to_str().unwrap()),
            version.map(|_| "\"5\"")
        );
        assert_eq!(
            request
                .headers()
                .get(IF_NONE_MATCH)
                .map(|v| v.to_str().unwrap()),
            version.is_none().then_some("*")
        );
        assert_eq!(
            request.body().unwrap().as_bytes().unwrap(),
            serde_json::to_vec(&op.mutation).unwrap()
        );
        assert!(client.write_request("../other", &op).is_err());
        let mut invalid = op.clone();
        invalid.version = Some(0);
        assert!(client.write_request(WORKSPACE, &invalid).is_err());
        invalid = op.clone();
        invalid.id = format!("{ID}?wrong");
        assert!(client.write_request(WORKSPACE, &invalid).is_err());
    }
}

#[test]
fn snapshot_request_adds_a_conditional_etag_only_for_a_known_revision() {
    let client = connect(SERVER, API_VERSION).unwrap();
    for (known, expected) in [
        (None, None),
        (Some(0), Some("\"workspace-0\"")),
        (Some(17), Some("\"workspace-17\"")),
    ] {
        let request = client
            .snapshot_request(WORKSPACE, known)
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(request.method(), Method::GET);
        assert_eq!(
            request.url().as_str(),
            format!("{URL}/v1/workspaces/{WORKSPACE}")
        );
        assert_eq!(request.headers()[AUTHORIZATION], format!("Bearer {KEY}"));
        assert_eq!(
            request
                .headers()
                .get(IF_NONE_MATCH)
                .map(|value| value.to_str().unwrap()),
            expected
        );
    }
    assert!(client.snapshot_request("../other", Some(1)).is_err());
}

#[test]
fn snapshot_if_changed_maps_304_to_none_only_when_it_sends_the_header() {
    use std::io::{BufRead, BufReader, Write};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut headers = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                headers.push_str(&line);
            }
            requests.push(headers);
            stream
                .write_all(b"HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n")
                .unwrap();
            stream.flush().unwrap();
        }
        requests
    });
    let client = Client::connect(
        |secure| build_http(Http::builder().tls_built_in_root_certs(false), secure),
        &origin,
        KEY,
        Some(SERVER),
        |_| {
            Ok(Info {
                instance_id: SERVER.into(),
                name: "Local".into(),
                versions: vec![API_VERSION],
                setup_required: false,
            })
        },
    )
    .unwrap();
    assert!(
        client
            .snapshot_if_changed(WORKSPACE, Some(12))
            .unwrap()
            .is_none()
    );
    let error = match client.snapshot_if_changed(WORKSPACE, None) {
        Ok(_) => panic!("304 without a conditional header must fail"),
        Err(error) => error,
    };
    assert_eq!(error.status(), Some(304));
    let requests = server.join().unwrap();
    assert!(
        requests[0]
            .lines()
            .any(|line| line.eq_ignore_ascii_case("if-none-match: \"workspace-12\""))
    );
    assert!(
        !requests[1]
            .lines()
            .any(|line| line.to_ascii_lowercase().starts_with("if-none-match:"))
    );
}

#[test]
fn permission_failures_are_distinct_from_conflicts_and_never_include_response_text() {
    for code in [302, 401, 403, 404, 409, 412, 429, 500] {
        assert_eq!(Error::http(code).status(), Some(code));
    }
    assert_ne!(Error::http(403).to_string(), Error::http(412).to_string());
    let error = decode::<u64>(KEY.as_bytes(), SMALL).unwrap_err();
    assert!(!format!("{error} {error:?}").contains(KEY));
    assert_eq!(decode::<u64>(b"42".as_slice(), 2).unwrap(), 42);
    assert!(decode::<u64>(b"42 ".as_slice(), 2).is_err());
}

#[test]
fn pooled_polls_recheck_identity_and_scope_credentials_to_each_request() {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(stream);
        for key in [None, Some("first"), None, Some("second"), None] {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let route = if key.is_none() { "info" } else { "workspaces" };
            assert!(line.starts_with(&format!("GET /v1/{route} ")));
            let mut authorized = false;
            loop {
                line.clear();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                if let Some((header, value)) = line.split_once(':') {
                    assert!(!header.eq_ignore_ascii_case("cookie"));
                    if header.eq_ignore_ascii_case("authorization") {
                        let expected = key.expect("no key on discovery");
                        assert!(!authorized && value.trim() == format!("Bearer {expected}"));
                        authorized = true;
                    }
                }
            }
            assert_eq!(authorized, key.is_some());
            let payload = if key.is_some() {
                serde_json::json!({"member_id":ID,"workspaces":[]})
            } else {
                serde_json::json!({"instance_id":SERVER,"versions":[API_VERSION],"name":"Test"})
            }
            .to_string();
            write!(reader.get_mut(), "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nSet-Cookie: test=ignored\r\n\r\n{payload}", payload.len()).unwrap();
        }
    });
    for key in ["first", "second"] {
        let client = Client::new(&url, key, Some(SERVER)).unwrap();
        assert_eq!(client.memberships().unwrap().member_id, ID);
    }
    assert!(Client::new(&url, "third", Some(WORKSPACE)).is_err());
    server.join().unwrap();
}

#[derive(Debug)]
struct Recorded {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Recorded {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

fn serve(replies: Vec<(u16, String)>) -> (String, thread::JoinHandle<Vec<Recorded>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let mut records = Vec::new();
        for (code, body) in replies {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request_line = String::new();
            reader.read_line(&mut request_line).unwrap();
            let mut parts = request_line.split_whitespace();
            let method = parts.next().unwrap_or("").to_owned();
            let path = parts.next().unwrap_or("").to_owned();
            let mut headers = Vec::new();
            let mut content_length = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                if let Some((key, value)) = line.trim_end_matches(['\r', '\n']).split_once(':') {
                    let key = key.trim().to_ascii_lowercase();
                    let value = value.trim().to_owned();
                    if key == "content-length" {
                        content_length = value.parse().unwrap_or(0);
                    }
                    headers.push((key, value));
                }
            }
            let mut body_bytes = vec![0u8; content_length];
            if content_length > 0 {
                reader.read_exact(&mut body_bytes).unwrap();
            }
            records.push(Recorded {
                method,
                path,
                headers,
                body: body_bytes,
            });
            let phrase = match code {
                200 => "OK",
                201 => "Created",
                204 => "No Content",
                400 => "Bad Request",
                401 => "Unauthorized",
                403 => "Forbidden",
                404 => "Not Found",
                409 => "Conflict",
                422 => "Unprocessable Entity",
                _ => "OK",
            };
            let response = format!(
                "HTTP/1.1 {code} {phrase}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let mut stream = stream;
            stream.write_all(response.as_bytes()).unwrap();
            stream.flush().unwrap();
        }
        records
    });
    (origin, handle)
}

fn info_json(setup_required: bool) -> String {
    serde_json::json!({
        "instance_id": SERVER,
        "name": "North",
        "versions": [API_VERSION],
        "setup_required": setup_required,
    })
    .to_string()
}

fn session_json(is_server_admin: bool, must_change_password: bool) -> String {
    serde_json::json!({
        "token": format!("{ID}.{}", "a".repeat(43)),
        "expires_at": null,
        "member_id": ID,
        "member_name": "Mira",
        "member_email": "mira@example.com",
        "is_server_admin": is_server_admin,
        "must_change_password": must_change_password,
    })
    .to_string()
}

fn assignment_json(name: &str, role: &str, default_role: &str) -> String {
    serde_json::json!({
        "id": WORKSPACE,
        "name": name,
        "role": role,
        "revision": 0,
        "default_role": default_role,
        "is_admin": true,
        "owner_id": ID,
    })
    .to_string()
}

fn member_json(role_override: Option<&str>) -> String {
    serde_json::json!({
        "member_id": ID,
        "name": "Mira",
        "email": "mira@example.com",
        "is_owner": false,
        "is_server_admin": false,
        "role_override": role_override,
        "effective_role": "viewer",
    })
    .to_string()
}

#[test]
fn probe_reads_setup_state_without_credentials() {
    let (origin, handle) = serve(vec![(200, info_json(true))]);
    let info = Client::probe(&origin, Some(SERVER)).unwrap();
    assert!(info.setup_required);
    assert_eq!(info.instance_id, SERVER);
    let records = handle.join().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].method, "GET");
    assert_eq!(records[0].path, "/v1/info");
    assert!(records[0].header("authorization").is_none());
    assert!(records[0].header("cookie").is_none());
    assert!(records[0].body.is_empty());
}

#[test]
fn login_and_setup_send_json_without_cookies_or_auth_and_hide_secrets_in_errors() {
    let (origin, handle) = serve(vec![
        (200, info_json(false)),
        (200, session_json(false, false)),
    ]);
    let login = LoginRequest {
        email: "mira@example.com".into(),
        password: "synthetic-password".into(),
        otp: None,
    };
    let (info, session) = Client::login(&origin, Some(SERVER), &login).unwrap();
    assert!(!info.setup_required);
    assert_eq!(session.member_email, "mira@example.com");
    let records = handle.join().unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].path, "/v1/info");
    assert_eq!(records[1].method, "POST");
    assert_eq!(records[1].path, "/v1/auth/login");
    assert!(records[1].header("authorization").is_none());
    assert!(records[1].header("cookie").is_none());
    assert_eq!(records[1].header("content-type"), Some("application/json"));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[1].body).unwrap(),
        serde_json::json!({"email":"mira@example.com","password":"synthetic-password"})
    );

    let (origin, handle) = serve(vec![
        (200, info_json(false)),
        (401, r#"{"error":"synthetic-password"}"#.into()),
    ]);
    let error = Client::login(&origin, Some(SERVER), &login).unwrap_err();
    assert_eq!(error.status(), Some(401));
    assert_eq!(error.to_string(), "Invalid email or password.");
    assert!(!format!("{error} {error:?}").contains("synthetic-password"));
    handle.join().unwrap();

    let (origin, handle) = serve(vec![(
        200,
        serde_json::json!({
            "instance_id": WORKSPACE,
            "name": "North",
            "versions": [API_VERSION],
            "setup_required": false,
        })
        .to_string(),
    )]);
    let error = Client::login(&origin, Some(SERVER), &login).unwrap_err();
    assert_eq!(error.status(), None);
    assert!(!format!("{error} {error:?}").contains("synthetic-password"));
    handle.join().unwrap();

    let (origin, handle) = serve(vec![
        (200, info_json(true)),
        (201, session_json(true, false)),
    ]);
    let setup = SetupRequest {
        email: "admin@example.com".into(),
        name: Some("Admin".into()),
        password: "synthetic-password".into(),
        server_name: Some("North".into()),
    };
    let (info, session) = Client::setup(&origin, &setup).unwrap();
    assert!(!info.setup_required);
    assert!(session.is_server_admin);
    let records = handle.join().unwrap();
    assert_eq!(records[1].method, "POST");
    assert_eq!(records[1].path, "/v1/auth/setup");
    assert!(records[1].header("authorization").is_none());
    assert!(records[1].header("cookie").is_none());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[1].body).unwrap(),
        serde_json::to_value(&setup).unwrap()
    );

    let (origin, handle) = serve(vec![
        (200, info_json(true)),
        (403, r#"{"error":"synthetic-password"}"#.into()),
    ]);
    let error = Client::setup(&origin, &setup).unwrap_err();
    assert_eq!(error.status(), Some(403));
    assert!(!format!("{error} {error:?}").contains("synthetic-password"));
    handle.join().unwrap();
}

#[test]
fn account_and_collection_methods_send_exact_requests_and_map_errors() {
    let access = serde_json::json!({
        "workspace_id": WORKSPACE,
        "default_role": "viewer",
        "owner_id": ID,
        "members": [{
            "member_id": ID,
            "name": "Mira",
            "email": "mira@example.com",
            "is_owner": true,
            "is_server_admin": false,
            "role_override": null,
            "effective_role": "editor",
        }],
    })
    .to_string();
    let replies = vec![
        (200, info_json(false)),
        (204, String::new()),
        (422, String::new()),
        (400, String::new()),
        (201, assignment_json("Team", "editor", "editor")),
        (200, assignment_json("Renamed", "editor", "viewer")),
        (200, access),
        (200, member_json(None)),
        (404, String::new()),
        (409, String::new()),
        (200, member_json(None)),
        (204, String::new()),
        (404, String::new()),
        (204, String::new()),
    ];
    let (origin, handle) = serve(replies);
    let client = Client::new(&origin, KEY, Some(SERVER)).unwrap();

    client
        .change_password("old-password", "new-password", None)
        .unwrap();
    let error = client
        .change_password("old-password", "new-password", None)
        .unwrap_err();
    assert_eq!(error.status(), Some(422));
    assert_eq!(error.to_string(), "Current password is incorrect.");
    let error = client
        .change_password("old-password", "new-password", None)
        .unwrap_err();
    assert_eq!(error.status(), Some(400));
    assert_eq!(
        error.to_string(),
        "Password must be between 8 and 256 characters."
    );

    let created = client.create_workspace("Team", Role::Editor).unwrap();
    assert_eq!(created.id, WORKSPACE);
    assert_eq!(created.role, Role::Editor);
    assert_eq!(created.default_role, Role::Editor);
    assert!(created.is_admin);

    let updated = client
        .update_workspace(WORKSPACE, Some("Renamed"), None)
        .unwrap();
    assert_eq!(updated.name, "Renamed");
    assert_eq!(updated.default_role, Role::Viewer);

    let access = client.workspace_access(WORKSPACE).unwrap();
    assert_eq!(access.workspace_id, WORKSPACE);
    assert_eq!(access.default_role, Role::Viewer);
    assert_eq!(access.members.len(), 1);
    assert!(access.members[0].is_owner);
    assert_eq!(access.members[0].effective_role, Role::Editor);

    let invited = client
        .invite_member(WORKSPACE, "mira@example.com", None)
        .unwrap();
    assert_eq!(invited.member_id, ID);
    let error = client
        .invite_member(WORKSPACE, "missing@example.com", None)
        .unwrap_err();
    assert_eq!(error.status(), Some(404));
    assert_eq!(error.to_string(), "No active user found with that email.");
    let error = client
        .invite_member(WORKSPACE, "mira@example.com", Some(Role::Viewer))
        .unwrap_err();
    assert_eq!(error.status(), Some(409));
    assert_eq!(
        error.to_string(),
        "That user already has access to this collection."
    );

    let updated_role = client.update_member_role(WORKSPACE, ID, None).unwrap();
    assert_eq!(updated_role.member_id, ID);
    assert_eq!(updated_role.role_override, None);

    client.remove_member(WORKSPACE, ID).unwrap();
    let error = client.remove_member(WORKSPACE, ID).unwrap_err();
    assert_eq!(error.status(), Some(404));

    client.logout().unwrap();

    let records = handle.join().unwrap();
    assert_eq!(records.len(), 14);
    assert_eq!(records[0].method, "GET");
    assert_eq!(records[0].path, "/v1/info");
    for record in &records[1..] {
        assert_eq!(
            record.header("authorization"),
            Some(format!("Bearer {KEY}").as_str())
        );
        assert!(record.header("cookie").is_none());
    }
    assert_eq!(
        (records[1].method.as_str(), records[1].path.as_str()),
        ("POST", "/v1/account/password")
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[1].body).unwrap(),
        serde_json::json!({"current_password":"old-password","new_password":"new-password"})
    );
    assert_eq!(
        (records[4].method.as_str(), records[4].path.as_str()),
        ("POST", "/v1/workspaces")
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[4].body).unwrap(),
        serde_json::json!({"name":"Team","default_role":"editor"})
    );
    assert_eq!(
        (records[5].method.as_str(), records[5].path.as_str()),
        ("PATCH", format!("/v1/workspaces/{WORKSPACE}").as_str())
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[5].body).unwrap(),
        serde_json::json!({"name":"Renamed","default_role":null})
    );
    assert_eq!(
        (records[6].method.as_str(), records[6].path.as_str()),
        (
            "GET",
            format!("/v1/workspaces/{WORKSPACE}/members").as_str()
        )
    );
    assert_eq!(
        (records[7].method.as_str(), records[7].path.as_str()),
        (
            "POST",
            format!("/v1/workspaces/{WORKSPACE}/members").as_str()
        )
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[7].body).unwrap(),
        serde_json::json!({"email":"mira@example.com","role":null})
    );
    assert_eq!(
        (records[10].method.as_str(), records[10].path.as_str()),
        (
            "PATCH",
            format!("/v1/workspaces/{WORKSPACE}/members/{ID}").as_str()
        )
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[10].body).unwrap(),
        serde_json::json!({"role":null})
    );
    assert_eq!(
        (records[11].method.as_str(), records[11].path.as_str()),
        (
            "DELETE",
            format!("/v1/workspaces/{WORKSPACE}/members/{ID}").as_str()
        )
    );
    assert_eq!(
        (records[13].method.as_str(), records[13].path.as_str()),
        ("POST", "/v1/auth/logout")
    );
}

#[test]
fn self_service_key_methods_list_create_and_revoke_only_with_auth() {
    let list = serde_json::json!([
        {
            "id": ID,
            "label": "laptop",
            "created_at": 100,
            "expires_at": 200,
            "last_used_at": null,
            "revoked": false,
            "kind": "api_key",
            "current": false,
        },
        {
            "id": WORKSPACE,
            "label": null,
            "created_at": 101,
            "expires_at": null,
            "last_used_at": 150,
            "revoked": false,
            "kind": "session",
            "current": true,
        },
    ])
    .to_string();
    let created = serde_json::json!({
        "key": format!("{ID}.{}", "b".repeat(43)),
        "id": ID,
        "label": "laptop",
        "expires_at": 300,
        "created_at": 100,
    })
    .to_string();
    let (origin, handle) = serve(vec![
        (200, info_json(false)),
        (200, list),
        (201, created),
        (204, String::new()),
        (404, String::new()),
    ]);
    let client = Client::new(&origin, KEY, Some(SERVER)).unwrap();
    let keys = client.list_keys().unwrap();
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0].kind, "api_key");
    assert!(!keys[0].current);
    assert_eq!(keys[1].kind, "session");
    assert!(keys[1].current);
    let created = client.create_key(Some("laptop"), Some(30)).unwrap();
    assert_eq!(created.id, ID);
    assert!(created.key.starts_with(&format!("{ID}.")));
    client.revoke_key(ID).unwrap();
    let error = client.revoke_key(ID).unwrap_err();
    assert_eq!(error.status(), Some(404));
    let records = handle.join().unwrap();
    assert_eq!(records.len(), 5);
    for record in &records[1..] {
        assert_eq!(
            record.header("authorization"),
            Some(format!("Bearer {KEY}").as_str())
        );
    }
    assert_eq!(
        (records[1].method.as_str(), records[1].path.as_str()),
        ("GET", "/v1/account/keys")
    );
    assert_eq!(
        (records[2].method.as_str(), records[2].path.as_str()),
        ("POST", "/v1/account/keys")
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[2].body).unwrap(),
        serde_json::json!({"label":"laptop","days":30})
    );
    assert_eq!(
        (records[3].method.as_str(), records[3].path.as_str()),
        ("DELETE", format!("/v1/account/keys/{ID}").as_str())
    );
    assert_eq!(
        (records[4].method.as_str(), records[4].path.as_str()),
        ("DELETE", format!("/v1/account/keys/{ID}").as_str())
    );
}

#[test]
fn two_factor_required_errors_are_distinct_and_otp_is_forwarded() {
    let (origin, handle) = serve(vec![
        (200, info_json(false)),
        (
            401,
            r#"{"code":"two_factor_required","error":"Two-factor code required."}"#.into(),
        ),
        (200, info_json(false)),
        (200, session_json(true, false)),
        (200, info_json(false)),
        (401, r#"{"code":"two_factor_required"}"#.into()),
        (204, String::new()),
    ]);
    let login = LoginRequest {
        email: "admin@example.com".into(),
        password: "synthetic-password".into(),
        otp: None,
    };
    let error = Client::login(&origin, Some(SERVER), &login).unwrap_err();
    assert_eq!(error.status(), Some(401));
    assert_eq!(error.code(), Some("two_factor_required"));
    assert_eq!(
        error.to_string(),
        "Enter your authenticator or recovery code."
    );

    let login_with_otp = LoginRequest {
        otp: Some("123456".into()),
        ..login.clone()
    };
    Client::login(&origin, Some(SERVER), &login_with_otp).unwrap();
    let client = Client::new(&origin, KEY, Some(SERVER)).unwrap();
    let error = client
        .change_password("old-password", "new-password", None)
        .unwrap_err();
    assert_eq!(error.status(), Some(401));
    assert_eq!(error.code(), Some("two_factor_required"));
    client
        .change_password("old-password", "new-password", Some("654321"))
        .unwrap();
    let records = handle.join().unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[3].body).unwrap(),
        serde_json::json!({
            "email":"admin@example.com",
            "password":"synthetic-password",
            "otp":"123456"
        })
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[5].body).unwrap(),
        serde_json::json!({
            "current_password":"old-password",
            "new_password":"new-password"
        })
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[6].body).unwrap(),
        serde_json::json!({
            "current_password":"old-password",
            "new_password":"new-password",
            "otp":"654321"
        })
    );
}
