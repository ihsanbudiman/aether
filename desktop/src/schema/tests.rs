use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};
const DATA: &str = r#"{"data":{"__schema":{"queryType":{"name":"Root"},"types":[{"name":"Root","fields":[{"name":"users","args":[{"name":"id","type":{"kind":"NON_NULL","ofType":{"name":"ID"}}}],"type":{"kind":"LIST","ofType":{"name":"User"}}}]},{"name":"User","fields":[{"name":"email","type":{"name":"String"}},{"name":"enabled","type":{"name":"Boolean"}}]}]}}}"#;
fn app() -> State {
    let mut s = State::default();
    s.new_tab();
    crate::editor::new_graphql(&mut s);
    s.tab_mut().graphql_query = "query { users(id: \"{\") { e".into();
    crate::editor::sync_graphql(&mut s);
    s
}
#[test]
fn nested_completion_and_mode_restore() {
    let mut s = app();
    open(&mut s);
    let schema = parse(DATA).unwrap();
    assert_eq!(
        schema.types["Root"][0].signature,
        "Root.users(id: ID!): [User]"
    );
    s.tab_mut().schema.cache = Some((snapshot(&s).2, schema));
    assert_eq!(choices(&s).len(), 2);
    navigate(&mut s, Key::Down);
    navigate(&mut s, Key::Enter);
    assert!(s.tab().graphql_query.ends_with("enabled"));
    let saved = s.tab().request.clone();
    let id = saved.id.clone();
    let mut fresh = State::default();
    fresh.new_tab();
    fresh.ws.requests.push(saved);
    fresh.open(&id);
    assert!(fresh.tab().graphql && !fresh.tab().dirty);
    assert_eq!(fresh.tab().graphql_query, s.tab().graphql_query);
}
#[test]
fn limits_and_disabled_introspection_leave_editor_usable() {
    assert!(parse(r#"{"errors":[{"message":"private"}]}"#).is_err());
    assert!(parse(&" ".repeat(transport::MAX_JSON_BYTES + 1)).is_err());
    let mut ty = serde_json::json!({"name":"User"});
    for _ in 0..7 {
        ty = serde_json::json!({"kind":"LIST","ofType":ty});
    }
    assert!(reference(&ty, 0).is_err());
    let mut s = app();
    s.ws.environments[s.ws.selected].name = "Prod".into();
    open(&mut s);
    fetch(&mut s, false);
    assert_eq!(s.dialog, Dialog::ProductionSchema);
    assert!(s.network.is_none());
    s.dismiss();
    s.tab_mut().graphql_query = "query { manual }".into();
    crate::editor::sync_graphql(&mut s);
    assert!(s.tab().request.body.contains("manual"));
}
#[test]
fn explicit_introspection_skips_scripts_and_rejects_changed_context() {
    for stale in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut s = app();
        s.edit(|r| {
            r.url = format!("http://{}/graphql", listener.local_addr().unwrap());
            r.auth = model::Auth::Bearer;
            r.auth_value = "synthetic".into();
            r.pre_script = "invalid script".into();
        });
        open(&mut s);
        assert!(s.network.is_none());
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut input = BufReader::new(&mut socket);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert!(input.read_line(&mut headers).unwrap() > 0);
            }
            assert!(headers.contains("Bearer synthetic"));
            let n = headers
                .lines()
                .find_map(|l| l.strip_prefix("content-length: "))
                .unwrap()
                .parse::<usize>()
                .unwrap();
            let mut body = vec![0; n];
            input.read_exact(&mut body).unwrap();
            assert!(String::from_utf8(body).unwrap().contains("__schema"));
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{DATA}",
                DATA.len()
            )
            .unwrap();
        });
        fetch(&mut s, false);
        if stale {
            s.edit(|r| r.auth_value = "other".into());
        }
        let end = Instant::now() + Duration::from_secs(4);
        while !update(&mut s) {
            assert!(Instant::now() < end);
            thread::sleep(Duration::from_millis(5));
        }
        server.join().unwrap();
        assert!(s.ws.history.is_empty());
        assert_eq!(s.tab().schema.cache.is_none(), stale);
        if stale {
            assert_eq!(s.tab().schema.error, STALE);
        } else {
            s.dismiss();
            s.edit(|r| r.url.push_str("/changed"));
            open(&mut s);
            assert!(s.tab().schema.cache.is_none());
        }
    }
}

#[test]
fn completion_tracks_directives_and_the_current_operation() {
    let mut schema = parse(DATA).unwrap();
    schema.mutation = "Write".into();
    assert_eq!(
        context(&schema, "query Read { list: users @include(if: $show) { e"),
        Some("User")
    );
    assert_eq!(
        context(&schema, "# update\nmutation Save { change"),
        Some("Write")
    );
    assert_eq!(
        context(&schema, "mutation Save { change } query Read { us"),
        Some("Root")
    );
}
