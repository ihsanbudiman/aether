//! Cross-pane regressions exercise the complete desktop view and keyboard routing.
use super::{tests::workspace, *};
use crate::viewer::Events;

fn runtime(s: State) -> rune::Runtime<State> {
    let mut rt = rune::Runtime::new(s, crate::view, (1200., 900.), rune::Env::new(true, 1.));
    for &font in rune_theme_opencode::FONTS {
        rt.add_font(font);
    }
    let (sans, mono) = rune_theme_opencode::FAMILIES;
    rt.set_font_families(sans, mono);
    rt.set_system_reduced_motion(true);
    rt.frame(1. / 60.);
    rt
}

fn press(rt: &mut rune::Runtime<State>, key: rune::Key) {
    rt.update(|s, tx| {
        let cmd = matches!(key, rune::Key::Command(_));
        assert!(crate::keys(
            s,
            &rune::KeyEvent {
                key,
                mods: rune::Mods {
                    cmd,
                    ..Default::default()
                }
            },
            tx
        ));
    });
    rt.frame(1. / 60.);
}

#[test]
fn history_can_reach_and_open_the_oldest_of_five_hundred_requests() {
    let mut s = workspace();
    s.show_history(true);
    for i in 0..500 {
        let request = Request {
            id: format!("item-{i}"),
            name: format!("Example {i}"),
            revision: 1,
            ..Default::default()
        };
        s.ws.history.push(model::History {
            request_id: request.id.clone(),
            revision: 1,
            method: "GET".into(),
            status: "200".into(),
            ..Default::default()
        });
        s.ws.requests.push(request);
    }
    let mut rt = runtime(s);
    assert!(
        !rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("history-499"))
    );
    rt.update(|_, tx| tx.scroll_to_bottom_instant("history-list"));
    rt.frame(1. / 60.);
    rt.click("history-499");
    assert_eq!(rt.state.tab().request.id, "item-499");
    assert!(rt.state.tab().running.is_none());
}

#[test]
fn confirming_quit_after_a_keyring_warning_retires_later_checkpoints() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = workspace();
    s.worker = Some(Worker::start_with_writer(
        storage::Store::open_dir(dir.path()).unwrap(),
        "test",
        &s.ws,
        |_| {},
        |_, _| Err("unavailable".into()),
    ));
    s.environments();
    s.envs[s.env_index].variables.push(model::Variable {
        id: model::id(),
        name: "private".into(),
        value: "synthetic".into(),
        secret: true,
    });
    s.commit_environments();
    s.edit(|r| r.url = "http://127.0.0.1/unsaved".into());
    let mut rt = runtime(s);
    rt.update(|s, tx| {
        s.checkpoint_tabs(1., tx);
        s.checkpoint_tabs(2., tx);
        assert!(!s.can_quit());
        assert_eq!(s.dialog, Dialog::Quit);
        s.confirm(tx);
        assert_eq!(s.dialog, Dialog::UnsavedSecrets(Leave::Quit));
        // A person may read the warning longer than the autosave interval.
        s.checkpoint_tabs(3., tx);
        s.checkpoint_tabs(4., tx);
        s.leave_without_secrets(tx);
        s.worker.take().unwrap().close();
    });
    let store = storage::Store::open_dir(dir.path()).unwrap();
    assert!(store.checkpoints().unwrap().is_empty());
}

#[test]
fn refining_the_palette_reveals_the_first_action_before_enter_can_send() {
    let mut s = workspace();
    s.ws.requests = (0..70)
        .map(|i| Request {
            id: format!("req{i}"),
            name: format!("Search test {i}"),
            ..Default::default()
        })
        .collect();
    let mut rt = runtime(s);
    press(&mut rt, rune::Key::Command('k'));
    for _ in 0..18 {
        press(&mut rt, rune::Key::Down);
    }
    assert!(rt.scroll_offset_f64("command-list").unwrap().1 > 0.);
    rt.paste("se");
    rt.frame(1. / 60.);
    assert_eq!(rt.state.command_index, 0);
    assert_eq!(rt.scroll_offset_f64("command-list").unwrap().1, 0.);
    press(&mut rt, rune::Key::Enter);
    assert!(rt.state.tab().url_required);
}

#[test]
fn compact_split_keeps_jsonpath_and_find_results_readable() {
    let raw = format!("[{}0]", "1234,".repeat(10000));
    let mut s = workspace();
    s.sidebar_override = Some(true);
    s.ws.split = 320.;
    s.tab_mut().viewer.filter = true;
    s.tab_mut().viewer.jsonpath = "$".into();
    s.tab_mut().response = Some(transport::Response {
        status: 200,
        redirect: None,
        reason: "OK".into(),
        elapsed_ms: 12,
        bytes: raw.len(),
        headers: vec![("content-type".into(), "application/json".into())],
        pretty: Some(raw.clone()),
        raw,
        binary_body: None,
        truncated: false,
        binary: false,
        headers_ms: 0,
        hops: vec![],
        redirects: vec![],
        protocol: "HTTP/1.1".into(),
    });
    let mut rt = runtime(s);
    rt.set_viewport((760., 540.), 1.);
    rt.frame(1. / 60.);
    rt.click_by_role("button", "Find in response");
    rt.paste("1234");
    rt.frame(1. / 60.);
    let rect = rt
        .elements()
        .iter()
        .find(|e| e.key.as_deref() == Some("response-body-0"))
        .unwrap()
        .rect;
    assert!(rect[3] >= 26., "No readable line at {rect:?}");
}

fn pending_request() -> State {
    let mut s = workspace();
    s.tab_mut().running = Some(Run {
        started: Instant::now(),
        number: 1,
        cancel: None,
        pending: None,
        history: None,
        scripts: Default::default(),
        download: false,
        draft: Default::default(),
        variables: Default::default(),
    });
    s
}

#[test]
fn pending_request_shows_elapsed_time_and_can_be_cancelled_in_a_small_pane() {
    let mut s = pending_request();
    s.tab_mut().sent_as = format!("POST · {}", "Long environment ".repeat(20));
    s.tab_mut().running.as_mut().unwrap().started -= std::time::Duration::from_secs(65);
    let mut rt = runtime(s);
    rt.set_viewport((760., 540.), 1.);
    rt.frame(1. / 60.);
    let trace = rt
        .find_by_role("progressbar", "Waiting for response")
        .unwrap();
    assert_eq!(trace.rect[2..], [22., 22.]);
    // The clock must keep ticking even when reduced motion stops the trace.
    assert!(rt.elements().iter().any(|e| {
        e.text
            .as_deref()
            .is_some_and(|text| text.starts_with("01:"))
    }));
    assert!(rt.next_wake().unwrap() <= std::time::Duration::from_secs(1));
    rt.click_by_role("button", "Cancel pending request");
    assert!(rt.state.tab().running.is_none());
    assert_eq!(rt.state.tab().error, "Request cancelled.");
    rt.settle_all();
    rt.frame(1. / 60.);
    assert!(
        !rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("Waiting for response"))
    );
}

fn expanded_stream() -> rune::Runtime<State> {
    let mut s = pending_request();
    let t = s.tab_mut();
    Events::batch(
        (0..500)
            .map(|i| transport::ServerEvent {
                name: format!("event{i}"),
                data: format!("row{i}"),
                ..Default::default()
            })
            .collect(),
    )
    .append(t);
    let mut rt = runtime(s);
    rt.update(|_, tx| tx.scroll_to_bottom_instant("events"));
    rt.frame(1. / 60.);
    rt.click("event-499");
    rt.frame(1. / 60.);
    assert!(rt.scroll_offset_f64("events").unwrap().1 > 10000.);
    rt
}

#[test]
fn finishing_a_stream_keeps_the_readers_position() {
    let mut rt = expanded_stream();
    let before = rt.scroll_offset_f64("events").unwrap().1;
    rt.update(|s, tx| {
        let raw = (0..500)
            .map(|i| format!("event: event{i}\ndata: row{i}\n\n"))
            .collect::<String>();
        let response = transport::Response {
            status: 200,
            reason: "OK".into(),
            redirect: None,
            elapsed_ms: 1,
            bytes: raw.len(),
            headers: vec![("content-type".into(), "text/event-stream".into())],
            raw,
            pretty: None,
            binary_body: None,
            binary: false,
            truncated: false,
            headers_ms: 0,
            redirects: vec![],
            hops: vec![],
            protocol: "HTTP/1.1".into(),
        };
        s.sink
            .as_ref()
            .unwrap()
            .post(Update::Network(s.tab().id, 1, Box::new(Ok(response)), None));
        s.poll(1., tx);
    });
    for _ in 0..4 {
        rt.frame(1. / 60.);
    }
    assert!(rt.state.tab().response.is_some());
    let after = rt.scroll_offset_f64("events").unwrap().1;
    assert!((after - before).abs() < 100., "{before} to {after}");
}

#[test]
fn cancelling_a_stream_preserves_the_expanded_event_in_view() {
    let mut rt = expanded_stream();
    rt.click_by_role("button", "Cancel stream");
    rt.frame(1. / 60.);
    assert!(rt.state.tab().running.is_none());
    assert!(rt.scroll_offset_f64("events").unwrap().1 > 10000.);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("event-details-499"))
    );
}
