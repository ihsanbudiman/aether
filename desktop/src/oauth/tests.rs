use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};

fn provider(replies: Vec<&'static str>) -> (String, Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/token", listener.local_addr().unwrap());
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        for response in replies {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut input = BufReader::new(&mut stream);
            let mut message = String::new();
            while !message.ends_with("\r\n\r\n") {
                assert!(input.read_line(&mut message).unwrap() > 0);
            }
            let len = message
                .lines()
                .find_map(|v| v.strip_prefix("content-length: "))
                .unwrap_or("0")
                .parse::<usize>()
                .unwrap();
            let mut body = vec![0; len];
            input.read_exact(&mut body).unwrap();
            message.push_str(&String::from_utf8(body).unwrap());
            send.send(message).unwrap();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{response}",response.len()).unwrap();
        }
    });
    (url, receive)
}
fn wait(app: &mut App) -> Result<(), String> {
    let start = Instant::now();
    while app.oauth.pending.is_some() {
        update(app)?;
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}
fn app(token: String, grant: Grant) -> App {
    let mut app = App::default();
    app.new_tab();
    open(&mut app);
    app.oauth.form = Form {
        grant,
        id: "client".into(),
        token,
        authorize: "https://example.test/authorize".into(),
        ..Default::default()
    };
    app
}
#[test]
fn pkce_loopback_exchange_apply_and_rotating_refresh() {
    let (url, requests) = provider(vec![
        r#"{"access_token":"access-one","refresh_token":"refresh-one","token_type":"Bearer","expires_in":300}"#,
        r#"{"access_token":"access-two","refresh_token":"refresh-two"}"#,
        r#"{"access_token":"access-three"}"#,
    ]);
    let mut app = app(url, Grant::Pkce);
    begin(&mut app, false).unwrap();
    let Some(Pending::Login(login)) = &app.oauth.pending else {
        panic!()
    };
    let state = url::Url::parse(&login.url)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == "state")
        .unwrap()
        .1
        .to_string();
    let host = login
        .redirect
        .strip_prefix("http://")
        .unwrap()
        .strip_suffix("/callback")
        .unwrap();
    let mut stream = TcpStream::connect(host).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    write!(
        stream,
        "GET /callback?code=test-code&state={state} HTTP/1.1\r\nHost: {host}\r\n\r\n"
    )
    .unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).unwrap();
    assert!(reply.starts_with("HTTP/1.1 200 OK"));
    assert!(!reply.contains("test-code"));
    wait(&mut app).unwrap();
    let req = requests.recv().unwrap();
    assert!(
        req.contains("code=test-code")
            && req.contains("code_verifier=")
            && req.contains("redirect_uri=")
    );
    assert!(app.ws.environments[app.ws.selected].variables.is_empty());
    apply(&mut app).unwrap();
    assert_eq!(app.tab().request.auth, model::Auth::Bearer);
    assert_eq!(app.tab().request.auth_value, "{{oauth_token}}");
    assert!(app.ws.environments[app.ws.selected].variables[0].secret);
    assert_eq!(app.ws.vars()["oauth_token"], "access-one");
    for (previous, new) in [
        ("refresh-one", "access-two"),
        ("refresh-two", "access-three"),
    ] {
        open(&mut app);
        begin(&mut app, true).unwrap();
        wait(&mut app).unwrap();
        let req = requests.recv().unwrap();
        assert!(req.contains("grant_type=refresh_token"));
        assert!(req.contains(&format!("refresh_token={previous}")));
        apply(&mut app).unwrap();
        assert_eq!(app.ws.vars()["oauth_token"], new);
    }
    assert_eq!(app.oauth.saved.as_ref().unwrap().refresh, "refresh-two");
    assert!(app.ws.history.is_empty() && app.console.is_empty());
    let json = serde_json::to_string(&app.tab().request).unwrap();
    assert!(!json.contains("refresh-") && !json.contains("access-"));
    app.new_tab();
    open(&mut app);
    assert!(app.oauth.saved.is_none());
}

#[test]
fn client_credentials_and_manual_refresh_are_encoded_and_errors_are_private() {
    let (url, requests) = provider(vec![
        r#"{"access_token":"one"}"#,
        r#"{"error_description":"sensitive"}"#,
    ]);
    let mut app = app(url, Grant::Client);
    app.oauth.form.secret = "a+b".into();
    app.oauth.form.scope = "read write".into();
    begin(&mut app, false).unwrap();
    wait(&mut app).unwrap();
    let req = requests.recv().unwrap();
    assert!(
        req.contains("authorization: Basic ")
            && req.contains("grant_type=client_credentials&scope=read+write")
    );
    assert!(!req.contains("a+b"));
    app.oauth.ready = None;
    app.oauth.form.body_auth = true;
    app.oauth.form.grant = Grant::Refresh;
    app.oauth.form.manual_refresh = "t+1".into();
    begin(&mut app, false).unwrap();
    assert!(!wait(&mut app).unwrap_err().contains("sensitive"));
    let req = requests.recv().unwrap();
    assert!(req.contains("client_secret=a%2Bb") && req.contains("refresh_token=t%2B1"));
    assert!(!req.contains("authorization:"));
}

#[test]
fn refuses_to_replace_plaintext_variables_and_discards_unapplied_tokens() {
    let mut app = app("https://example.test/token".into(), Grant::Client);
    app.ws.environments[app.ws.selected]
        .variables
        .push(model::Variable {
            name: "oauth_token".into(),
            value: "regular".into(),
            secret: false,
            id: model::id(),
        });
    app.oauth.ready = Some(Tokens {
        access: "access".into(),
        refresh: "refresh".into(),
        expires: None,
        expires_at: None,
    });
    assert!(apply(&mut app).is_err());
    assert_eq!(app.ws.vars()["oauth_token"], "regular");
    app.dismiss();
    assert!(app.oauth.ready.is_none() && app.oauth.saved.is_none());
}

#[test]
fn remembered_grant_refreshes_after_restore_and_forget_keeps_only_access() {
    let (url, requests) = provider(vec![
        r#"{"access_token":"after-restart","refresh_token":"next-refresh"}"#,
    ]);
    let mut first = app(url, Grant::Pkce);
    first.oauth.ready = Some(Tokens {
        access: "first".into(),
        refresh: "refresh-private".into(),
        expires: None,
        expires_at: None,
    });
    first.oauth.remember = true;
    apply(&mut first).unwrap();
    let secret = &first.ws.environments[first.ws.selected].variables[0];
    let id = secret.id.clone();
    let encoded = encode(&first.oauth_accounts[&id], &secret.value);
    assert!(
        !serde_json::to_string(&first.ws)
            .unwrap()
            .contains("refresh-private")
    );
    let mut reopened = App::default();
    reopened.new_tab();
    reopened.ws = first.ws.clone();
    reopened.tab_mut().request = first.tab().request.clone();
    let value = decode(&mut reopened, &id, encoded).unwrap();
    reopened.ws.environments[reopened.ws.selected].variables[0].value = value;
    assert_eq!(reopened.ws.vars()["oauth_token"], "first");
    open(&mut reopened);
    assert!(reopened.oauth.remember);
    begin(&mut reopened, true).unwrap();
    wait(&mut reopened).unwrap();
    assert!(
        requests
            .recv()
            .unwrap()
            .contains("refresh_token=refresh-private")
    );
    apply(&mut reopened).unwrap();
    open(&mut reopened);
    assert_eq!(
        reopened.oauth.saved.as_ref().unwrap().refresh,
        "next-refresh"
    );
    forget(&mut reopened);
    assert!(reopened.oauth_accounts.is_empty());
    assert_eq!(reopened.ws.vars()["oauth_token"], "after-restart");
}

fn automatic(url: String) -> App {
    let mut s = app(url, Grant::Pkce);
    s.setup(std::sync::Arc::new(|| {}));
    s.oauth.ready = Some(Tokens {
        access: "expired".into(),
        refresh: "original-private".into(),
        expires: Some(5),
        expires_at: Some(refresh::now() + 5),
    });
    s.oauth.remember = true;
    s.oauth.automatic = true;
    apply(&mut s).unwrap();
    s
}

#[test]
fn replacing_a_secret_invalidates_manual_refresh_even_when_the_name_is_reused() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut s = automatic(format!("http://{}/token", listener.local_addr().unwrap()));
    s.environments();
    s.envs[s.env_index].variables[0].value = "replacement".into();
    s.commit_environments();
    assert!(s.oauth_accounts.is_empty());
    assert!(s.oauth.saved.is_none());
    open(&mut s);
    assert!(!s.oauth.remember);
    assert!(begin(&mut s, true).is_err());
    assert!(s.oauth.pending.is_none());
    assert_eq!(s.ws.vars()["oauth_token"], "replacement");
}

#[test]
fn session_only_refresh_requires_the_original_secret_and_bearer_request() {
    let mut s = app("http://127.0.0.1:1/token".into(), Grant::Pkce);
    s.oauth.ready = Some(Tokens {
        access: "temporary".into(),
        refresh: "superseded".into(),
        expires: None,
        expires_at: None,
    });
    apply(&mut s).unwrap();
    open(&mut s);
    assert!(s.oauth.saved.is_some());
    let selected = s.ws.selected;
    s.ws.environments[selected].variables[0].id = model::id();
    assert!(begin(&mut s, true).is_err());
    assert!(s.oauth.pending.is_none());
    s.dismiss();
    open(&mut s);
    assert!(s.oauth.saved.is_none());
}

fn finish_refresh(s: &mut App) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while tick(s) {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn concurrent_desktop_and_runner_refresh_once_and_cancel_one_tab() {
    let (url, requests) = provider(vec![
        r#"{"access_token":"new-access","refresh_token":"rotated-private","expires_in":300}"#,
    ]);
    let (resource, traffic) = provider(vec!["{}", "{}"]);
    let mut s = automatic(url);
    s.edit(|r| {
        r.url = resource;
        r.folder = "Team".into();
        r.name = "Example".into();
    });
    let mut saved = s.tab().request.clone();
    saved.revision = 1;
    s.ws.requests.push(saved.clone());
    let id = s.ws.environments[s.ws.selected].variables[0].id.clone();
    s.send();
    s.new_tab();
    s.tab_mut().request = saved;
    s.send();
    s.send();
    assert!(s.tab().error.contains("cancelled"));
    crate::runner::open(&mut s, "Team");
    crate::runner::start_run(&mut s);
    let deadline = Instant::now() + Duration::from_secs(5);
    while s.runner.running {
        crate::runner::drain_events(&mut s);
        tick(&mut s);
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        requests
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .contains("refresh_token=original-private")
    );
    assert_eq!(s.oauth_accounts[&id].refresh, "rotated-private");
    assert_eq!(s.ws.vars()["oauth_token"], "new-access");
    for _ in 0..2 {
        let wire = traffic.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(wire.contains("Bearer new-access") && !wire.contains("private"));
    }
}

#[test]
fn fresh_tokens_skip_exchange_and_later_expiry_uses_rotated_secret() {
    let (url, requests) = provider(vec![
        r#"{"access_token":"one","refresh_token":"next-private","expires_in":300}"#,
        r#"{"access_token":"two","expires_in":300}"#,
    ]);
    let mut s = automatic(url);
    s.network = Some(transport::Client::new().unwrap());
    let binding = Binding::resolve(&s, &s.tab().request).unwrap();
    let id = s.ws.environments[s.ws.selected].variables[0].id.clone();
    for (i, expected) in ["one", "one", "two"].into_iter().enumerate() {
        if i == 2 {
            s.oauth_accounts.get_mut(&id).unwrap().expires_at = Some(0);
        }
        let (reply, rx) = mpsc::channel();
        ensure(
            &mut s,
            binding.clone(),
            Waiter::Runner(Default::default(), reply),
        );
        finish_refresh(&mut s);
        assert_eq!(rx.recv().unwrap().unwrap(), expected);
        if i == 1 {
            assert!(requests.try_recv().is_err());
        } else {
            let exchange = requests.recv_timeout(Duration::from_secs(3)).unwrap();
            assert!(exchange.contains(if i == 0 {
                "refresh_token=original-private"
            } else {
                "refresh_token=next-private"
            }));
        }
    }
    assert_eq!(s.oauth_accounts[&id].refresh, "next-private");
    assert_eq!(s.ws.environments[s.ws.selected].variables[0].id, id);
}

#[test]
fn revoked_rotated_and_stale_credentials_never_dispatch() {
    for scenario in ["revoked", "edited", "cancelled"] {
        let response = if scenario == "revoked" {
            r#"{"error":"invalid_grant","detail":"secret-marker"}"#
        } else {
            r#"{"access_token":"replacement","expires_in":400}"#
        };
        let (url, requests) = provider(vec![response]);
        let mut s = automatic(url);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        s.edit(|r| {
            r.method = "POST".into();
            r.url = format!("http://{}/write", listener.local_addr().unwrap());
        });
        s.send();
        requests.recv_timeout(Duration::from_secs(3)).unwrap();
        match scenario {
            "edited" => s.ws.environments[s.ws.selected].variables[0].value = "edited".into(),
            "cancelled" => s.send(),
            _ => (),
        }
        finish_refresh(&mut s);
        assert!(s.tab().running.is_none());
        assert!(!s.tab().error.contains("secret-marker"));
        assert!(s.tab().error.contains(if scenario == "cancelled" {
            "cancelled"
        } else {
            "authorize again"
        }));
        assert_eq!(
            s.ws.vars()["oauth_token"],
            if scenario == "edited" {
                "edited"
            } else {
                "expired"
            }
        );
        assert!(listener.accept().is_err());
    }
}

#[test]
#[ignore = "run scripts/check-keyring.sh with a disposable D-Bus session and keyring"]
fn private_keyring_round_trip() {
    use crate::persistence::{self, Event, Worker};
    assert_eq!(
        std::env::var("RUNE_ISOLATED_TEST_KEYRING").as_deref(),
        Ok("1")
    );
    let (url, requests) = provider(vec![
        r#"{"access_token":"access-refreshed","refresh_token":"rotated-private","expires_in":500}"#,
    ]);
    let mut initial = app(url, Grant::Pkce);
    initial.oauth.ready = Some(Tokens {
        access: "mock-access".into(),
        refresh: "mock-refresh".into(),
        expires: Some(1),
        expires_at: Some(1),
    });
    initial.oauth.remember = true;
    initial.oauth.automatic = true;
    apply(&mut initial).unwrap();
    let mut saved = initial.tab().request.clone();
    saved.revision = 1;
    initial.ws.requests.push(saved);
    let default = storage::DEFAULT_WORKSPACE;
    let (store, empty) = persistence::open(default).unwrap();
    let worker = Worker::start(store, default, &empty, |_| {});
    worker.secrets(
        &empty.environments,
        &initial.ws.environments,
        &initial.oauth_accounts,
    );
    worker.save(&initial.ws, vec![], None);
    worker.flush().unwrap();
    worker.close();
    drop(initial);
    let mut reopened = App::default();
    reopened.new_tab();
    let start = Instant::now();
    let (store, ws) = loop {
        if let Ok(opened) = persistence::open(default) {
            break opened;
        }
        assert!(start.elapsed() < Duration::from_secs(3));
        thread::sleep(Duration::from_millis(25));
    };
    reopened.ws = ws;
    let snapshot = serde_json::to_string(&reopened.ws).unwrap();
    assert!(!snapshot.contains("mock-access") && !snapshot.contains("mock-refresh"));
    let (tx, rx) = mpsc::channel();
    let _reader = Worker::start(store, default, &reopened.ws, move |e| tx.send(e).unwrap());
    let Event::Secret(id, record) = rx.recv_timeout(Duration::from_secs(5)).unwrap() else {
        panic!("no keyring record")
    };
    let access = decode(&mut reopened, &id, record).unwrap();
    reopened.ws.environments[reopened.ws.selected].variables[0].value = access;
    reopened.tab_mut().request = reopened.ws.requests[0].clone();
    reopened.network = Some(transport::Client::new().unwrap());
    let binding = Binding::resolve(&reopened, &reopened.tab().request).unwrap();
    let (reply, rx) = mpsc::channel();
    ensure(
        &mut reopened,
        binding,
        Waiter::Runner(Default::default(), reply),
    );
    finish_refresh(&mut reopened);
    assert!(
        requests
            .recv()
            .unwrap()
            .contains("refresh_token=mock-refresh")
    );
    assert_eq!(rx.recv().unwrap().unwrap(), "access-refreshed");
    _reader.rotate(
        &id,
        encode(&reopened.oauth_accounts[&id], "access-refreshed"),
    );
    _reader.save(&reopened.ws, vec![], None);
    _reader.flush().unwrap();
    let record = storage::get_secret(&id).unwrap();
    assert!(record.contains("rotated-private") && !record.contains("mock-refresh"));
    storage::delete_secret(&id).unwrap();
    storage::delete_secret(&id).expect("removing an already absent secret is harmless");
}
