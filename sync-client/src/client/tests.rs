use super::*;
use reqwest::header::COOKIE;
use shared::{Mutation, SharedAuth, SharedItem, SharedKind};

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
