use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

// Exercise the real worker, committed queue and HTTP client without a keyring or account.
fn local_client() -> (tempfile::TempDir, State, TcpListener) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (root, mut s) = state_at(
        Role::Editor,
        &format!("http://{}", listener.local_addr().unwrap()),
    );
    let link = s.link().unwrap();
    s.team.keys.insert(link.account(), "synthetic".into());
    (root, s, listener)
}

fn exchange(
    listener: &TcpListener,
    route: &str,
    condition: Option<&str>,
    body: Option<String>,
) -> Vec<u8> {
    let (mut stream, _) = listener.accept().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(&stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.starts_with(&format!("{route} ")), "Expected {route}");
    let mut length = 0;
    let mut matched = false;
    loop {
        line.clear();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        if let Some((key, value)) = line.split_once(':')
            && key.eq_ignore_ascii_case("Content-Length")
        {
            length = value.trim().parse().unwrap();
        }
        matched |= condition.is_some_and(|expected| line.trim().eq_ignore_ascii_case(expected));
    }
    assert_eq!(matched, condition.is_some());
    let mut request = vec![0; length];
    reader.read_exact(&mut request).unwrap();
    let status = if body.is_some() {
        "200 OK"
    } else {
        "304 Not Modified"
    };
    let body = body.unwrap_or_default();
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    request
}

fn serve(
    listener: TcpListener,
    s: &mut State,
    role: Role,
    reply: Option<Snapshot>,
    saves: u64,
) -> thread::JoinHandle<()> {
    let link = s.link().unwrap();
    let info = shared::Info {
        instance_id: link.instance_id.clone(),
        name: "Test".into(),
        versions: vec![shared::API_VERSION],
    };
    let memberships = shared::Memberships {
        member_id: link.member_id.clone(),
        member_name: link.member_name.clone(),
        workspaces: vec![shared::Assignment {
            id: link.workspace_id.clone(),
            name: link.name.clone(),
            role,
            revision: reply.as_ref().map_or(2, |r| r.revision),
        }],
    };
    let path = format!("/v1/workspaces/{}", link.workspace_id);
    let id = s.tab().request.id.clone();
    s.write_snapshot(None);
    thread::spawn(move || {
        exchange(
            &listener,
            "GET /v1/info",
            None,
            Some(serde_json::to_string(&info).unwrap()),
        );
        exchange(
            &listener,
            "GET /v1/workspaces",
            None,
            Some(serde_json::to_string(&memberships).unwrap()),
        );
        for version in 1..=saves {
            let receipt = shared::Receipt {
                revision: version + 2,
                version: version + 1,
            };
            let raw = exchange(
                &listener,
                &format!("PATCH {path}/items/{id}"),
                Some(&format!("If-Match: \"{version}\"")),
                Some(serde_json::to_string(&receipt).unwrap()),
            );
            let mutation: shared::Mutation = serde_json::from_slice(&raw).unwrap();
            assert_eq!(mutation.item.unwrap().name, format!("Save {version}"));
        }
        exchange(
            &listener,
            &format!("GET {path}"),
            Some("If-None-Match: \"workspace-2\""),
            reply.map(|snap| serde_json::to_string(&snap).unwrap()),
        );
    })
}

fn finish(s: &mut State) {
    let done = s.team.jobs.pop().unwrap().join().unwrap();
    done(s);
    assert_eq!(s.team.schedule[&s.workspace].error, "");
}

#[test]
fn idle_check_preserves_the_last_commit_and_does_not_flash_the_badge() {
    let (_root, mut s, listener) = local_client();
    let server = serve(listener, &mut s, Role::Editor, None, 0);
    let generation = s.link().unwrap().generation.clone();
    s.edit(|r| r.url.push_str("/private"));
    s.sync_link(s.workspace.clone());
    let badge = s.sync_badge().unwrap();
    finish(&mut s);
    server.join().unwrap();
    assert_eq!(badge.label, "Synced");
    assert!(s.link().unwrap().last_sync > 1);
    assert_eq!(s.link().unwrap().generation, generation);
    assert!(s.tab().dirty && !s.tab().outdated);
    assert_eq!(s.dialog, Dialog::None);
    let worker = s.worker.take().unwrap();
    let durable = worker.committed_link().recv().unwrap().unwrap();
    assert_eq!(durable.generation, generation);
    assert_eq!(durable.last_sync, 1);
    worker.close();
}

#[test]
fn manual_refresh_shows_progress_and_saves_role_changes_even_on_304() {
    let (_root, mut s, listener) = local_client();
    let server = serve(listener, &mut s, Role::Viewer, None, 0);
    s.sync_active_now();
    assert_eq!(s.sync_badge().unwrap().label, "Syncing…");
    finish(&mut s);
    server.join().unwrap();
    assert!(s.sync_badge().unwrap().viewer);
    let worker = s.worker.take().unwrap();
    assert_eq!(
        worker.committed_link().recv().unwrap().unwrap().role,
        Role::Viewer
    );
    worker.close();
}

#[test]
fn a_remote_edit_during_review_requires_reviewing_the_new_content() {
    let (_root, mut s, listener) = local_client();
    let id = s.tab().request.id.clone();
    flag_link(&mut s, &id);
    s.send();
    assert_eq!(s.dialog, Dialog::TeamTrust);
    let mut items = s.link().unwrap().queue.items();
    let shared::SharedKind::Http { url, .. } = &mut items.get_mut(&id).unwrap().kind else {
        panic!()
    };
    *url = "https://fixture.invalid/new".into();
    let snapshot = Snapshot {
        revision: 3,
        items: items
            .into_iter()
            .map(|(key, item)| VersionedItem {
                version: if key == id { 2 } else { 1 },
                id: key,
                author: "Peer".into(),
                saved_at: 2,
                item: Some(item),
            })
            .collect(),
    };
    let server = serve(listener, &mut s, Role::Editor, Some(snapshot), 0);
    s.sync_link(s.workspace.clone());
    finish(&mut s);
    server.join().unwrap();
    assert_eq!(s.tab().request.url, "https://fixture.invalid/new");
    assert_eq!(s.dialog, Dialog::None);
    assert!(s.team.trust.is_empty());
    assert!(s.link().unwrap().unreviewed.contains_key(&id));
    s.send();
    assert_eq!(s.dialog, Dialog::TeamTrust);
    s.trust_team_changes();
    assert!(s.allow_team_send(&[&s.tab().draft()]));
    s.worker.take().unwrap().close();
}

#[test]
fn reconnect_drains_consecutive_saves_in_order_up_to_the_exchange_limit() {
    let (_root, mut s, listener) = local_client();
    let id = s.tab().request.id.clone();
    for n in 1..=33 {
        s.edit(|r| r.name = format!("Save {n}"));
        s.save();
    }
    let mut items = s.link().unwrap().queue.items();
    items.get_mut(&id).unwrap().name = "Save 32".into();
    let snapshot = Snapshot {
        revision: 34,
        items: items
            .into_iter()
            .map(|(key, item)| VersionedItem {
                version: if key == id { 33 } else { 1 },
                id: key,
                author: "Member".into(),
                saved_at: 2,
                item: Some(item),
            })
            .collect(),
    };
    let server = serve(listener, &mut s, Role::Editor, Some(snapshot), 32);
    s.sync_link(s.workspace.clone());
    assert_eq!(s.sync_badge().unwrap().label, "Syncing…");
    finish(&mut s);
    server.join().unwrap();
    assert_eq!(s.sync_badge().unwrap().label, "1 pending");
    assert_eq!(s.tab().request.name, "Save 33");
    assert!(!s.tab().outdated);
    let worker = s.worker.take().unwrap();
    let durable = worker.committed_link().recv().unwrap().unwrap();
    assert!(durable.unreviewed.is_empty());
    assert_eq!(durable.queue.ready()[0].version, Some(33));
    worker.close();
}

#[test]
fn failed_poll_keeps_edits_quiet_and_retries_without_a_second_manual_refresh() {
    let (_root, mut s, listener) = local_client();
    let failed = listener.try_clone().unwrap();
    let down = thread::spawn(move || drop(failed.accept().unwrap()));
    s.edit(|r| r.url.push_str("/draft"));
    s.sync_link(s.workspace.clone());
    let done = s.team.jobs.pop().unwrap().join().unwrap();
    done(&mut s);
    down.join().unwrap();
    assert_eq!(s.sync_badge().unwrap().label, "Sync paused");
    assert_eq!(s.dialog, Dialog::None);
    let retry = s.team.schedule[&s.workspace].next.unwrap();
    assert!(s.team.due(retry - Duration::from_millis(1)).is_empty());
    assert_eq!(s.team.due(retry), [s.workspace.clone()]);
    let server = serve(listener, &mut s, Role::Editor, None, 0);
    s.sync_link(s.workspace.clone());
    assert_eq!(s.sync_badge().unwrap().label, "Sync paused");
    finish(&mut s);
    server.join().unwrap();
    assert_eq!(s.sync_badge().unwrap().label, "Synced");
    assert_eq!(s.dialog, Dialog::None);
    assert!(s.tab().dirty && !s.tab().outdated);
    assert!(s.tab().request.url.ends_with("/draft"));
    s.worker.take().unwrap().close();
}
