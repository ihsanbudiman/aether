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
fn json_comments_are_removed_before_expansion_but_raw_is_literal() {
    let client = Client::new().unwrap();
    let source = r#"{
  "name": "{{name}}", // use this one
  // "name": "{{disabled}}",
  /* "alternate": "héllo",
     "other": "{{absent}}", */
  "url": "https://example.test/a/*b*/",
  "quoted": "\"//still text"
}"#;
    for kind in [Body::Json, Body::Raw] {
        let (base, wire) = reply("204 No Content", "", b"");
        let mut request = draft(base);
        request.method = "POST".into();
        request.body_kind = kind;
        request.body = source.into();
        let mut vars = Vars::from([("name".into(), "Ada // /*test*/".into())]);
        if kind == Body::Raw {
            vars.insert("disabled".into(), "second".into());
            vars.insert("absent".into(), "third".into());
        }
        assert!(request.missing(&vars).is_empty());
        execute(&client, request, vars.clone()).unwrap();
        let message = wire.recv_timeout(WAIT).unwrap();
        let (headers, body) = message.split_once("\r\n\r\n").unwrap();
        if kind == Body::Raw {
            assert_eq!(body, model::expand(source, &vars).unwrap());
        } else {
            assert!(headers.contains("content-type: application/json"));
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(body).unwrap(),
                serde_json::json!({
                    "name": "Ada // /*test*/",
                    "url": "https://example.test/a/*b*/",
                    "quoted": "\"//still text"
                })
            );
        }
    }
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
fn live_stream_crosses_the_preview_limit_and_the_request_deadline_before_eof() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (next, wait) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        for line in BufReader::new(&socket).lines() {
            if line.unwrap().is_empty() {
                break;
            }
        }
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: Text/Event-Stream; charset=utf-8\r\nConnection: close\r\n\r\n: alive\n\nevent: first\ndata: hi\n\n").unwrap();
        wait.recv_timeout(WAIT).unwrap();
        socket.write_all(b"id: big\nevent: rows\ndata: ").unwrap();
        socket
            .write_all(&vec![b'x'; MAX_PREVIEW_BYTES + 1])
            .unwrap();
        socket.write_all(b"\n\ndata: last\n\n").unwrap();
        wait.recv_timeout(WAIT).unwrap();
    });
    let client = Client::new().unwrap();
    let (tx, rows) = mpsc::channel();
    let (done, result) = mpsc::channel();
    let _cancel = client.send_with_events(
        draft(url),
        Vars::new(),
        1,
        None,
        move |batch| {
            for event in batch {
                tx.send(event).unwrap();
            }
        },
        move |response| done.send(response).unwrap(),
    );
    assert_eq!(rows.recv_timeout(WAIT).unwrap().data, "hi");
    assert!(matches!(
        result.recv_timeout(Duration::from_millis(1100)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    next.send(()).unwrap();
    let big = rows.recv_timeout(WAIT).unwrap();
    assert_eq!(big.id, "big");
    assert_eq!(big.data.len(), MAX_PREVIEW_BYTES + 1);
    assert_eq!(rows.recv_timeout(WAIT).unwrap().data, "last");
    next.send(()).unwrap();
    let response = result.recv_timeout(WAIT).unwrap().unwrap();
    server.join().unwrap();
    assert!(!response.truncated);
    assert_eq!(response.bytes, response.raw.len());
    assert!(response.raw.starts_with(": alive\n\n"));
    assert!(response.raw.ends_with("x\n\ndata: last\n\n"));
}

#[test]
fn smaller_desktop_previews_keep_the_full_download() {
    let client = Client::new().unwrap().with_preview_limit(4);
    let (url, _) = reply("200 OK", "Content-Type: text/plain\r\n", b"abcdefgh");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("download");
    let (done, result) = mpsc::channel();
    let _cancel = client.send_with_events(
        draft(url),
        Vars::new(),
        5,
        Some(path.clone()),
        |_| panic!("unexpected event"),
        move |response| done.send(response).unwrap(),
    );
    let response = result.recv_timeout(WAIT).unwrap().unwrap();
    assert!(response.truncated);
    assert_eq!(response.body_bytes(), b"abcd");
    assert_eq!(std::fs::read(path).unwrap(), b"abcdefgh");
}

#[test]
fn preview_uses_decoded_length_without_waiting_for_a_byte_past_the_limit() {
    let client = Client::new().unwrap();
    let preview = |url, limit| {
        let (done, result) = mpsc::channel();
        let _cancel = client.with_preview_limit(limit).send_with_events(
            draft(url),
            Vars::new(),
            2,
            None,
            |_| panic!("unexpected event"),
            move |response| done.send(response).unwrap(),
        );
        result.recv_timeout(WAIT).unwrap().unwrap()
    };
    // The server promises two bytes but stalls after the first.
    let (url, _) = serve(None);
    let response = preview(url, 1);
    assert!(response.truncated);
    assert_eq!(response.body_bytes(), b"a");

    // The wire length of gzip("abcd") exceeds the exact decoded preview.
    let gzip = b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x02\xff\x4b\x4c\x4a\x4e\x01\x00\x11\xcd\x82\xed\x04\x00\x00\x00";
    let (url, _) = reply("200 OK", "Content-Encoding: gzip\r\n", gzip);
    let response = preview(url, 4);
    assert!(!response.truncated);
    assert_eq!(response.body_bytes(), b"abcd");
}

#[test]
fn desktop_stream_detection_does_not_uncap_an_ordinary_response() {
    let client = Client::new().unwrap();
    let (url, _) = reply(
        "200 OK",
        "Content-Type: text/plain\r\n",
        &vec![b'x'; MAX_PREVIEW_BYTES + 1],
    );
    let (done, result) = mpsc::channel();
    let _cancel = client.send_with_events(
        draft(url),
        Vars::new(),
        5,
        None,
        |_| panic!("plain text must not emit events"),
        move |response| done.send(response).unwrap(),
    );
    let response = result.recv_timeout(WAIT).unwrap().unwrap();
    assert!(response.truncated);
    assert_eq!(response.bytes, MAX_PREVIEW_BYTES);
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

#[test]
fn cancelling_inside_a_decoded_event_batch_stops_the_response() {
    let client = Client::new().unwrap();
    // gzip("data: hi\n\n" repeated 4096 times), small enough to arrive in one read.
    let gzip = b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x02\xff\xed\xc6\xb1\x09\x00\x30\x08\x00\xb0\xdd\x2b\x7a\x47\xbf\x11\x1c\xda\xdd\xff\xf1\x0e\x21\x99\x52\xd9\x79\xcf\xfb\x11\x65\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\x66\xb6\x76\x03\xd9\xed\x44\x83\x00\xa0\x00\x00";
    let (url, _) = reply(
        "200 OK",
        "Content-Type: text/event-stream\r\nContent-Encoding: gzip\r\n",
        gzip,
    );
    let (handle, cancel) = mpsc::channel::<Cancel>();
    let (done, result) = mpsc::channel();
    let (seen, batches) = mpsc::channel();
    let mut first = true;
    let request = client.send_with_events(
        draft(url),
        Vars::new(),
        3,
        None,
        move |batch| {
            if !batch.is_empty() {
                seen.send(batch.len()).unwrap();
                if first {
                    first = false;
                    cancel.recv_timeout(WAIT).unwrap().cancel();
                }
            }
        },
        move |response| done.send(response).unwrap(),
    );
    handle.send(request).unwrap();
    let response = result.recv_timeout(WAIT).unwrap();
    assert_eq!(response.err().as_deref(), Some("Request cancelled."));
    assert_eq!(batches.try_iter().count(), 1);
}

#[test]
fn plain_text_event_header_at_the_preview_boundary_waits_for_its_data() {
    for (start, middle, end) in [
        (": heartbeat\nevent: progress\n", "", "data: hi\n\n"),
        ("event: progress", "\n", "data: hi\n\n"),
        ("data: hi\n", "eve", "nt: progress\n\n"),
        ("event: progress\r", "\ndata", ": hi\r\n\r\n"),
        ("event: progress\n", "id: 1\n", "data: hi\n\n"),
    ] {
        split_named_event(start, middle, end);
    }
}

fn split_named_event(start: &'static str, middle: &'static str, end: &'static str) {
    let client = Client::new().unwrap().with_preview_limit(start.len());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (resume, wait) = mpsc::channel();
    let (sent, ready) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        for line in BufReader::new(&socket).lines() {
            if line.unwrap().is_empty() {
                break;
            }
        }
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n",
            start.len() + middle.len() + end.len()
        )
        .unwrap();
        for part in [start, middle].into_iter().filter(|v| !v.is_empty()) {
            socket.write_all(part.as_bytes()).unwrap();
            sent.send(()).unwrap();
            if wait.recv_timeout(WAIT).is_err() {
                return;
            }
        }
        socket.write_all(end.as_bytes()).unwrap();
    });
    let (tx, rows) = mpsc::channel();
    let (done, result) = mpsc::channel();
    let _cancel = client.send_with_events(
        draft(url),
        Vars::new(),
        3,
        None,
        move |events| {
            for event in events {
                tx.send(event).unwrap();
            }
        },
        move |response| done.send(response).unwrap(),
    );
    for part in [start, middle].into_iter().filter(|v| !v.is_empty()) {
        ready.recv_timeout(WAIT).unwrap();
        assert!(
            matches!(
                result.recv_timeout(Duration::from_millis(45)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ),
            "preview returned during {part:?} in {start:?}"
        );
        resume.send(()).unwrap();
    }
    server.join().unwrap();
    let response = result.recv_timeout(WAIT).unwrap().unwrap();
    assert!(!response.truncated);
    let row = rows.try_recv().unwrap();
    assert_eq!(row.name, "progress");
    assert_eq!(row.data, "hi");
    assert_eq!(response.raw, format!("{start}{middle}{end}"));
}

#[test]
fn structured_query_substitution_uses_exact_names_and_encodes_only_replacements() {
    let client = Client::new().unwrap();
    let (url, wire) = reply("200 OK", "", b"ok");
    let mut r = draft("{{origin}}/list?flag&existing=a%2fb#keep".into());
    r.set_url(r.url.clone());
    r.params.push(row("{{key}}", "a & {{a+b}}"));
    r.params.push(row("p", "{{name&x=y#z}}"));
    r.sync_url();
    r.set_url(r.url.clone());
    assert_eq!(r.params.len(), 4);
    assert_eq!(r.params[2].value, "a & {{a+b}}");
    assert_eq!(r.params[3].value, "{{name&x=y#z}}");
    let vars = Vars::from([
        ("origin".into(), url),
        ("key".into(), "n=1".into()),
        ("a+b".into(), "a&b+#c %2F".into()),
        ("a%2Bb".into(), "wrong".into()),
        ("name&x=y#z".into(), "{{inner}}".into()),
    ]);
    execute(&client, r, vars).unwrap();
    let sent = wire.recv_timeout(WAIT).unwrap();
    assert!(sent.starts_with("GET /list?flag&existing=a%2fb&n%3D1=a+%26+a%26b%2B%23c+%252F&p=%7B%7Binner%7D%7D HTTP/1.1"), "{sent}");
}
