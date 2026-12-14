//! End-to-end wire checks on ephemeral loopback ports. No external network or API keys.
use model::{Auth, Body, Part, Request, Row};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};
use transport::{Cancel, Client, MAX_JSON_BYTES, MAX_PREVIEW_BYTES, Response};

const WAIT: Duration = Duration::from_secs(5);
type Vars = BTreeMap<String, String>;

/// Respond to a single HTTP request. None holds the response open after the first
/// body byte, so tests can exercise cancellation and timeouts during body reads.
fn serve(reply: Option<Vec<u8>>) -> (String, Receiver<String>) {
    fixture(vec![reply], |bytes| String::from_utf8(bytes).unwrap())
}

fn fixture<T: Send + 'static>(
    replies: Vec<Option<Vec<u8>>>,
    decode: impl Fn(Vec<u8>) -> T + Send + 'static,
) -> (String, Receiver<T>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for reply in replies {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(WAIT)).unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut message = String::new();
            let mut size = 0;
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if let Some(length) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    size = length.trim().parse().unwrap();
                }
                message.push_str(&line);
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0; size];
            reader.read_exact(&mut body).unwrap();
            let mut message = message.into_bytes();
            message.extend(body);
            let _ = tx.send(decode(message));
            match reply {
                Some(bytes) => {
                    let _ = stream.write_all(&bytes);
                }
                None => {
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\na");
                    let _ = stream.read(&mut [0]);
                }
            }
        }
    });
    (format!("http://{address}"), rx)
}

fn reply(status: &str, headers: &str, body: &[u8]) -> (String, Receiver<String>) {
    let mut data = format!(
        "HTTP/1.1 {status}\r\nConnection: close\r\n{headers}Content-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    data.extend(body);
    serve(Some(data))
}

fn draft(url: String) -> Request {
    Request {
        method: "GET".into(),
        url,
        ..Request::default()
    }
}

fn row(key: &str, value: &str) -> Row {
    Row {
        key: key.into(),
        value: value.into(),
        enabled: true,
        ..Row::default()
    }
}

fn launch(
    client: &Client,
    request: Request,
    vars: Vars,
    timeout: u64,
) -> (Cancel, Receiver<Result<Response, String>>) {
    let (tx, rx) = mpsc::channel();
    let handle = client.send(request, vars, timeout, move |result| {
        let _ = tx.send(result);
    });
    (handle, rx)
}

fn execute(client: &Client, request: Request, vars: Vars) -> Result<Response, String> {
    launch(client, request, vars, 3)
        .1
        .recv_timeout(WAIT)
        .unwrap()
}

#[test]
fn request_preserves_url_headers_content_type_and_json_bytes() {
    let client = Client::new().unwrap();
    let (base, wire) = reply(
        "201 Created",
        "X-Item: A\r\nX-Item: B\r\n",
        br#"{"b":2,"a":1}"#,
    );
    let mut request = draft("{{base}}/echo?k=a%2Fb&k=&k=hello+world&flag#skip".into());
    request.method = "POST".into();
    request.body_kind = Body::Json;
    request.body = "{ \"exact\" : \"{{nested}}\" }\n".into();
    request.headers = vec![
        row("X-Item", "one"),
        row("X-Item", "{{second}}"),
        row("Content-Type", "application/vnd.api+json"),
        Row {
            enabled: false,
            ..row("X-Skip", "{{disabled}}")
        },
    ];
    let response = execute(
        &client,
        request,
        Vars::from([
            ("base".into(), base),
            ("nested".into(), "{{second}}".into()),
            ("second".into(), "two".into()),
        ]),
    )
    .unwrap();
    let message = wire.recv_timeout(WAIT).unwrap();
    assert!(message.starts_with("POST /echo?k=a%2Fb&k=&k=hello+world&flag HTTP/1.1\r\n"));
    assert!(message.contains("x-item: one\r\nx-item: two\r\n"));
    assert!(!message.contains("x-skip"));
    assert_eq!(message.matches("content-type:").count(), 1);
    assert!(message.contains("content-type: application/vnd.api+json"));
    assert!(message.ends_with("\r\n\r\n{ \"exact\" : \"{{second}}\" }\n"));
    assert_eq!(response.status, 201);
    assert_eq!(response.raw, r#"{"b":2,"a":1}"#);
    assert_eq!(
        response.pretty.as_deref(),
        Some("{\n  \"b\": 2,\n  \"a\": 1\n}")
    );
    assert_eq!(
        response
            .headers
            .iter()
            .filter(|(k, _)| k == "x-item")
            .count(),
        2
    );
}

#[test]
fn sends_all_auth_modes_and_body_types() {
    let client = Client::new().unwrap();
    for (auth, key, secret, expected, kind, body, mime) in [
        (
            Auth::Bearer,
            "",
            "test-1",
            "authorization: Bearer test-1",
            Body::Json,
            "{}",
            "application/json",
        ),
        (
            Auth::Basic,
            "user",
            "pass",
            "authorization: Basic dXNlcjpwYXNz",
            Body::Raw,
            "{",
            "text/plain",
        ),
        (
            Auth::Header,
            "X-Api-Key",
            "test-2",
            "x-api-key: test-2",
            Body::Form,
            "a=1&a=2%26",
            "application/x-www-form-urlencoded",
        ),
        (
            Auth::Query,
            "key",
            "a&b c",
            "?k=%2f&key=a%26b+c ",
            Body::None,
            "",
            "",
        ),
    ] {
        let (base, wire) = reply("204 No Content", "", b"");
        let mut request = draft(format!("{base}/me?k=%2f"));
        request.method = "PATCH".into();
        request.auth = auth;
        request.auth_key = key.into();
        request.auth_value = "{{token}}".into();
        request.body_kind = kind;
        request.body = body.into();
        let response = execute(
            &client,
            request,
            Vars::from([("token".to_owned(), secret.to_owned())]),
        )
        .unwrap();
        assert_eq!(response.status, 204);
        assert_eq!(response.bytes, 0);
        let message = wire.recv_timeout(WAIT).unwrap();
        assert!(message.contains(expected), "{message}");
        assert!(message.ends_with(&format!("\r\n\r\n{body}")));
        if !mime.is_empty() {
            assert!(message.contains(&format!("content-type: {mime}")));
        }
    }
}

#[test]
fn preserves_http_errors_and_does_not_follow_redirects() {
    let client = Client::new().unwrap();
    for status in [301, 401, 404, 500] {
        let (base, _) = reply(
            &format!("{status} Test"),
            "Location: /next\r\nContent-Type: application/json\r\n",
            b"{oops",
        );
        let res = execute(&client, draft(base), Vars::new()).unwrap();
        assert_eq!(res.status, status);
        assert_eq!(res.raw, "{oops");
        assert_eq!(
            res.redirect
                .as_deref()
                .is_some_and(|link| link.ends_with("/next")),
            status == 301
        );
        assert!(res.pretty.is_none());
        assert!(
            res.headers
                .iter()
                .any(|(k, v)| k == "location" && v == "/next")
        );
    }
}

#[test]
fn rejects_conflicts_invalid_data_and_keeps_errors_private() {
    let client = Client::new().unwrap();
    let secret = "synthetic-credential";
    let closed = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let mut conflict = draft(format!("http://{closed}/?key={secret}"));
    conflict.auth = Auth::Bearer;
    conflict.auth_value = secret.into();
    conflict.headers.push(row("AUTHORIZATION", "other"));
    let mut invalid_json = draft(conflict.url.clone());
    invalid_json.body_kind = Body::Json;
    invalid_json.body = secret.into();
    for (request, hint) in [
        (draft(format!("file:///tmp/{secret}")), "URL"),
        (conflict, "authorization"),
        (invalid_json, "JSON"),
        (
            draft(format!("http://user:{secret}@localhost/")),
            "credentials",
        ),
        (
            draft(format!("http://{closed}/?q={secret}")),
            "Connection refused",
        ),
    ] {
        let e = execute(&client, request, Vars::new()).err().unwrap();
        assert!(e.contains(hint), "{e}");
        assert!(!e.contains(secret));
    }
}

#[test]
fn cancellation_and_body_timeout_do_not_block_new_sends() {
    let client = Client::new().unwrap();
    let (base, wire) = serve(None);
    let (cancel, pending) = launch(&client, draft(base), Vars::new(), 30);
    wire.recv_timeout(WAIT).unwrap();
    let (base, _) = reply("200 OK", "", b"fast");
    assert_eq!(
        execute(&client, draft(base), Vars::new()).unwrap().raw,
        "fast"
    );
    cancel.cancel();
    assert!(
        pending
            .recv_timeout(WAIT)
            .unwrap()
            .err()
            .unwrap()
            .contains("cancelled")
    );

    let (base, _) = serve(None);
    let (_, pending) = launch(&client, draft(base), Vars::new(), 1);
    assert!(
        pending
            .recv_timeout(WAIT)
            .unwrap()
            .err()
            .unwrap()
            .contains("timed out")
    );
}

#[test]
fn bounded_text_and_binary_previews() {
    let client = Client::new().unwrap();
    let (base, _) = reply("200 OK", "", &[0xff, 0x00, 0x80]);
    let res = execute(&client, draft(base), Vars::new()).unwrap();
    assert!(res.binary && res.raw.is_empty());
    assert_eq!(res.bytes, 3);
    assert_eq!(res.body_bytes(), &[0xff, 0x00, 0x80]);

    let (base, _) = reply(
        "200 OK",
        "",
        format!("\"{}\"", "x".repeat(MAX_JSON_BYTES)).as_bytes(),
    );
    let res = execute(&client, draft(base), Vars::new()).unwrap();
    assert!(res.pretty.is_none() && !res.truncated);
    let (base, _) = reply("200 OK", "", &vec![b'x'; MAX_PREVIEW_BYTES + 1]);
    let res = execute(&client, draft(base), Vars::new()).unwrap();
    assert!(res.truncated);
    assert_eq!(res.bytes, MAX_PREVIEW_BYTES);
    assert_eq!(res.raw.len(), MAX_PREVIEW_BYTES);
    assert_eq!(res.body_bytes(), res.raw.as_bytes());
    let mut clipped = vec![b'x'; MAX_PREVIEW_BYTES - 1];
    clipped.extend_from_slice("ü".as_bytes());
    let (base, _) = reply("200 OK", "", &clipped);
    let res = execute(&client, draft(base), Vars::new()).unwrap();
    assert!(res.truncated && !res.binary);
    assert_eq!(res.raw.len(), MAX_PREVIEW_BYTES - 1);
    assert_eq!(res.body_bytes(), &clipped[..MAX_PREVIEW_BYTES]);
}

#[test]
fn multipart_and_binary_send_exact_bytes_without_local_paths() {
    let client = Client::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("payload.bin");
    let body = b"\x00\xff\xfe\x80abc";
    std::fs::write(&file, body).unwrap();
    let file = file.to_str().unwrap();
    for kind in [Body::Binary, Body::Multipart] {
        let (url, wire) = fixture(vec![Some(b"HTTP/1.1 204 OK\r\n\r\n".to_vec())], |v| v);
        let mut request = draft(url);
        request.method = "POST".into();
        request.body_kind = kind;
        request.file_path = file.into();
        request.parts = vec![
            Part {
                name: "key".into(),
                value: "{{value}}".into(),
                enabled: true,
                ..Default::default()
            },
            Part {
                name: "key".into(),
                value: "two".into(),
                enabled: true,
                ..Default::default()
            },
            Part {
                name: "ignored".into(),
                file: true,
                value: "/missing".into(),
                enabled: false,
                ..Default::default()
            },
            Part {
                name: "document".into(),
                value: file.into(),
                file: true,
                enabled: true,
                content_type: "application/vnd.test".into(),
            },
        ];
        if kind == Body::Multipart {
            request
                .headers
                .push(row("Content-Type", "multipart/form-data"));
        }
        execute(
            &client,
            request,
            Vars::from([("value".into(), "one".into())]),
        )
        .unwrap();
        let bytes = wire.recv_timeout(WAIT).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains(file));
        if kind == Body::Binary {
            assert!(text.contains("content-type: application/octet-stream"));
            assert!(bytes.ends_with(body));
        } else {
            assert!(text.contains("multipart/form-data; boundary="));
            assert!(text.contains("name=\"key\"\r\n\r\none"));
            assert!(text.contains("name=\"key\"\r\n\r\ntwo"));
            assert!(text.contains("filename=\"payload.bin\""));
            assert!(text.contains("application/vnd.test"));
            assert!(!text.contains("ignored"));
            assert!(bytes.windows(body.len()).any(|v| v == body));
        }
    }
}

#[test]
fn rejects_missing_unbounded_and_non_regular_uploads_without_exposing_paths() {
    let client = Client::new().unwrap();
    let mut request = draft("http://127.0.0.1:1".into());
    request.body_kind = Body::Binary;
    let dir = tempfile::tempdir().unwrap();
    let large = dir.path().join("sensitive.bin");
    std::fs::File::create(&large)
        .unwrap()
        .set_len(transport::MAX_UPLOAD_BYTES as u64 + 1)
        .unwrap();
    for file in [
        dir.path().to_owned(),
        dir.path().join("sensitive-missing"),
        large,
        "{{sensitive}}".into(),
        "relative-sensitive".into(),
    ] {
        request.file_path = file.to_str().unwrap().to_owned();
        let e = execute(&client, request.clone(), Vars::new())
            .err()
            .unwrap();
        assert!(e.contains("upload"), "{e}");
        assert!(!e.contains("sensitive"));
    }
}

#[test]
fn session_cookies_are_scoped_opt_in_and_editable() {
    let client = Client::new().unwrap();
    let (url, _) = reply(
        "200 OK",
        "Set-Cookie: sid=test; Path=/a; HttpOnly\r\nSet-Cookie: secret=hidden; Secure\r\n",
        b"",
    );
    let mut request = draft(url.clone());
    request.options.cookies = true;
    execute(&client, request, Vars::new()).unwrap();
    assert!(client.cookies_for(&url).is_empty());
    assert_eq!(
        client.cookies_for(&format!("{url}/a/c")),
        vec![("sid".into(), "test".into())]
    );
    assert!(client.cookies_for("http://localhost/a").is_empty());
    for (enabled, manual, expected) in [
        (false, false, None),
        (true, false, Some("sid=test")),
        (true, true, Some("manual=1")),
    ] {
        let (url, wire) = reply(
            "200 OK",
            if enabled {
                ""
            } else {
                "Set-Cookie: disabled=1; Path=/a\r\n"
            },
            b"",
        );
        let mut request = draft(format!("{url}/a"));
        request.options.cookies = enabled;
        if manual {
            request.headers.push(row("Cookie", "manual=1"));
        }
        execute(&client, request, Vars::new()).unwrap();
        let message = wire.recv_timeout(WAIT).unwrap();
        assert_eq!(
            message.lines().find_map(|l| l.strip_prefix("cookie: ")),
            expected
        );
    }
    client.set_cookie(&url, "sid=; Path=/a; Max-Age=0").unwrap();
    assert!(client.cookies_for(&format!("{url}/a")).is_empty());
    let host = "https://api.example.co.uk";
    assert!(client.set_cookie(host, "session=no; Domain=co.uk").is_err());
    assert!(
        client
            .set_cookie(host, "session=no; Domain=other.example.co.uk")
            .is_err()
    );
    client
        .set_cookie(host, "session=ok; Domain=example.co.uk; Secure")
        .unwrap();
    assert_eq!(client.cookies_for("https://example.co.uk").len(), 1);
    assert!(client.cookies_for("http://example.co.uk").is_empty());
    client.clear_cookies();
    assert!(client.cookies_for(host).is_empty());
}

#[test]
fn cross_origin_redirects_strip_arbitrary_headers_jar_and_post_body() {
    let client = Client::new().unwrap();
    let (destination, wire) = reply("200 OK", "Set-Cookie: other=untrusted\r\n", b"done");
    let (source, _) = reply(
        "303 See Other",
        &format!("Location: {destination}/next\r\n"),
        b"",
    );
    client.set_cookie(&source, "sid=sensitive").unwrap();
    let mut request = draft(source);
    request.method = "POST".into();
    request.headers.push(row("X-Private", "sensitive"));
    request.auth = Auth::Bearer;
    request.auth_value = "sensitive".into();
    request.body_kind = Body::Raw;
    request.body = "sensitive".into();
    request.options.follow_redirects = true;
    request.options.cookies = true;
    let response = execute(&client, request, Vars::new()).unwrap();
    assert_eq!(response.raw, "done");
    assert_eq!(response.redirects, [303]);
    assert_eq!(response.hops.len(), 2);
    assert_eq!(response.hops[0].status, 303);
    assert!(response.hops[0].body.is_none());
    assert!(response.hops[1].first_body.is_some());
    let message = wire.recv_timeout(WAIT).unwrap();
    assert!(message.starts_with("GET /next "));
    assert!(!message.contains("sensitive"));
    assert!(!message.contains("content-type"));
    assert_eq!(client.cookies_for(&destination).len(), 1);
}

#[test]
fn delayed_body_and_reused_socket_have_distinct_measurements() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(WAIT)).unwrap();
        let mut reader = BufReader::new(socket);
        for body in ["ok", ""] {
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert!(reader.read_line(&mut headers).unwrap() > 0);
            }
            write!(
                reader.get_mut(),
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )
            .unwrap();
            thread::sleep(Duration::from_millis(15));
            reader.get_mut().write_all(body.as_bytes()).unwrap();
        }
    });
    let client = Client::new().unwrap();
    let first = execute(&client, draft(url.clone()), Vars::new()).unwrap();
    let hop = &first.hops[0];
    assert_eq!(hop.connection, transport::Connection::FirstObserved);
    assert!(hop.first_body.unwrap() >= hop.headers);
    assert!(hop.headers + hop.body.unwrap() >= hop.first_body.unwrap());
    // The response callback may run before hyper returns the socket to the pool.
    thread::sleep(Duration::from_millis(50));
    let second = execute(&client, draft(url), Vars::new()).unwrap();
    assert_eq!(
        second.hops[0].connection,
        transport::Connection::LikelyReused
    );
    assert!(second.hops[0].first_body.is_none());
    assert!(second.hops[0].body.is_some());
    server.join().unwrap();
}

#[test]
fn same_origin_redirects_refresh_cookies_and_stop_at_limit() {
    let client = Client::new().unwrap();
    let hop=Some(b"HTTP/1.1 302 Found\r\nConnection: close\r\nLocation: /next\r\nSet-Cookie: sid=next; Path=/next\r\nContent-Length: 0\r\n\r\n".to_vec());
    let (url, wire) = fixture(vec![hop.clone(), hop], |v| String::from_utf8(v).unwrap());
    let mut request = draft(url);
    request.options.follow_redirects = true;
    request.options.max_redirects = 1;
    request.options.cookies = true;
    request.headers.push(row("X-Custom", "keep"));
    let e = execute(&client, request, Vars::new()).err().unwrap();
    assert!(e.contains("limit"));
    assert!(!wire.recv_timeout(WAIT).unwrap().contains("cookie:"));
    let second = wire.recv_timeout(WAIT).unwrap();
    assert!(second.contains("cookie: sid=next"));
    assert!(second.contains("x-custom: keep"));
}

#[test]
fn preserves_307_instead_of_replaying_writes_and_uploads() {
    let client = Client::new().unwrap();
    for (method, kind) in [("PUT", Body::None), ("POST", Body::Raw), ("GET", Body::Raw)] {
        let (url, _) = reply("307 Temporary Redirect", "Location: /other\r\n", b"confirm");
        let mut request = draft(url);
        request.method = method.into();
        request.options.follow_redirects = true;
        request.body_kind = kind;
        request.body = "private".into();
        let result = execute(&client, request, Vars::new()).unwrap();
        assert_eq!(result.status, 307);
        assert!(result.redirect.unwrap().ends_with("/other"));
    }
}

#[test]
fn custom_method_proxy_and_form_use_selected_wire_settings() {
    let client = Client::new().unwrap();
    let (proxy, wire) = reply("200 OK", "", b"done");
    let mut request = draft("http://127.0.0.1:1/resource".into());
    request.method = "PROPFIND".into();
    request.options.proxy = proxy;
    request.options.http_version = "HTTP/1.1".into();
    request.body_kind = Body::Form;
    request.body = "a=b%20c".into();
    request.parts = vec![Part {
        name: "disabled".into(),
        value: "ignored".into(),
        ..Default::default()
    }];
    execute(&client, request, Vars::new()).unwrap();
    let message = wire.recv_timeout(WAIT).unwrap();
    assert!(message.starts_with("PROPFIND http://127.0.0.1:1/resource HTTP/1.1\r\n"));
    assert!(message.ends_with("\r\n\r\na=b%20c"));
}

#[test]
fn invalid_tls_proxy_and_version_errors_are_sanitized() {
    let client = Client::new().unwrap();
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(b"sensitive").unwrap();
    let path = file.path().to_str().unwrap();
    for hint in ["proxy", "CA", "certificate", "HTTP/2", "method"] {
        let mut request = draft("https://127.0.0.1:1".into());
        match hint {
            "proxy" => request.options.proxy = "http://user:sensitive@127.0.0.1/".into(),
            "CA" => request.options.ca_path = path.into(),
            "certificate" => request.options.identity_path = path.into(),
            "HTTP/2" => request.options.http_version = "sensitive".into(),
            _ => request.method = "invalid method".into(),
        }
        let error = execute(&client, request, Vars::new()).err().unwrap();
        assert!(error.contains(hint), "{error}");
        assert!(!error.contains("sensitive") && !error.contains(path));
    }
}

#[test]
fn per_request_timeout_overrides_workspace() {
    let client = Client::new().unwrap();
    let (url, _) = serve(None);
    let mut request = draft(url);
    request.options.timeout = 1;
    let (_, pending) = launch(&client, request, Vars::new(), 30);
    assert!(
        pending
            .recv_timeout(WAIT)
            .unwrap()
            .err()
            .unwrap()
            .contains("timed out")
    );
}
