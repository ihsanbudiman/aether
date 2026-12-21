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
        setup_required: false,
    };
    let memberships = shared::Memberships {
        member_id: link.member_id.clone(),
        member_name: link.member_name.clone(),
        member_email: String::new(),
        is_server_admin: false,
        must_change_password: false,
        workspaces: vec![shared::Assignment {
            id: link.workspace_id.clone(),
            name: link.name.clone(),
            role,
            revision: reply.as_ref().map_or(2, |r| r.revision),
            default_role: Role::Viewer,
            is_admin: false,
            owner_id: None,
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

#[derive(Debug)]
struct HttpRecord {
    method: String,
    path: String,
    authorization: Option<String>,
    body: Vec<u8>,
}

fn serve_http(replies: Vec<(u16, String)>) -> (String, thread::JoinHandle<Vec<HttpRecord>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let mut records = Vec::new();
        for (code, body) in replies {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let mut parts = line.split_whitespace();
            let method = parts.next().unwrap_or("").to_owned();
            let path = parts.next().unwrap_or("").to_owned();
            let mut length = 0usize;
            let mut authorization = None;
            loop {
                line.clear();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                if let Some((key, value)) = line.split_once(':') {
                    if key.eq_ignore_ascii_case("Content-Length") {
                        length = value.trim().parse().unwrap_or(0);
                    } else if key.eq_ignore_ascii_case("Authorization") {
                        authorization = Some(value.trim().to_owned());
                    }
                }
            }
            let mut request = vec![0; length];
            reader.read_exact(&mut request).unwrap();
            records.push(HttpRecord {
                method,
                path,
                authorization,
                body: request,
            });
            let phrase = match code {
                200 => "OK",
                201 => "Created",
                204 => "No Content",
                403 => "Forbidden",
                404 => "Not Found",
                409 => "Conflict",
                _ => "OK",
            };
            write!(
                stream,
                "HTTP/1.1 {code} {phrase}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
            stream.flush().unwrap();
        }
        records
    });
    (origin, handle)
}

#[test]
fn password_login_handles_required_password_change_with_zero_collections() {
    let member_id = model::id();
    let token = format!("{member_id}.{}", "a".repeat(43));
    let instance = model::id();
    let info = serde_json::json!({
        "instance_id": instance,
        "name": "North",
        "versions": [shared::API_VERSION],
        "setup_required": false,
    })
    .to_string();
    let session = serde_json::json!({
        "token": token,
        "expires_at": null,
        "member_id": member_id,
        "member_name": "Mira",
        "member_email": "mira@example.com",
        "is_server_admin": false,
        "must_change_password": true,
    })
    .to_string();
    let memberships = serde_json::json!({
        "member_id": member_id,
        "member_name": "Mira",
        "member_email": "mira@example.com",
        "is_server_admin": false,
        "must_change_password": true,
        "workspaces": [],
    })
    .to_string();
    let (origin, handle) = serve_http(vec![
        (200, info.clone()),
        (200, session),
        (200, info.clone()),
        (200, memberships),
        (200, info),
        (204, String::new()),
    ]);
    let selection = Selection::login_password(
        origin,
        "mira@example.com".into(),
        "temporary-password".into(),
        None,
        None,
    )
    .unwrap();
    assert!(selection.must_change_password);
    assert!(selection.session);
    assert!(selection.workspaces.is_empty());
    assert_eq!(selection.key, token);
    assert_eq!(selection.member_email, "mira@example.com");
    selection
        .change_password("temporary-password", "new-password", None)
        .unwrap();
    let records = handle.join().unwrap();
    assert_eq!(records.len(), 6);
    assert_eq!(
        (records[1].method.as_str(), records[1].path.as_str()),
        ("POST", "/v1/auth/login")
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[1].body).unwrap(),
        serde_json::json!({"email":"mira@example.com","password":"temporary-password"})
    );
    assert_eq!(
        (records[5].method.as_str(), records[5].path.as_str()),
        ("POST", "/v1/account/password")
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[5].body).unwrap(),
        serde_json::json!({"current_password":"temporary-password","new_password":"new-password"})
    );
}

#[test]
fn collection_access_methods_set_defaults_invite_override_and_remove_members() {
    let member_id = model::id();
    let workspace_id = model::id();
    let target_id = model::id();
    let token = format!("{member_id}.{}", "b".repeat(43));
    let info = serde_json::json!({
        "instance_id": model::id(),
        "name": "North",
        "versions": [shared::API_VERSION],
        "setup_required": false,
    });
    // Keep one consistent instance id for the account and info replies.
    let instance = info["instance_id"].as_str().unwrap().to_owned();
    let info = info.to_string();
    let assignment = serde_json::json!({
        "id": workspace_id,
        "name": "Payments",
        "role": "editor",
        "revision": 0,
        "default_role": "editor",
        "is_admin": true,
        "owner_id": member_id,
    })
    .to_string();
    let member = |role: Option<&str>, effective: &str| {
        serde_json::json!({
            "member_id": target_id,
            "name": "Alex",
            "email": "alex@example.com",
            "is_owner": false,
            "is_server_admin": false,
            "role_override": role,
            "effective_role": effective,
        })
        .to_string()
    };
    let access = serde_json::json!({
        "workspace_id": workspace_id,
        "default_role": "editor",
        "owner_id": member_id,
        "members": [{
            "member_id": target_id,
            "name": "Alex",
            "email": "alex@example.com",
            "is_owner": false,
            "is_server_admin": false,
            "role_override": null,
            "effective_role": "editor",
        }],
    })
    .to_string();
    let replies = vec![
        (200, info.clone()),
        (200, assignment),
        (200, info.clone()),
        (200, member(None, "editor")),
        (200, info.clone()),
        (200, member(Some("viewer"), "viewer")),
        (200, info.clone()),
        (200, member(None, "editor")),
        (200, info.clone()),
        (204, String::new()),
        (200, info),
        (200, access),
    ];
    let (origin, handle) = serve_http(replies);
    let account = super::backend::ServerAccount {
        origin,
        instance_id: instance,
        server_name: "North".into(),
        member_id: member_id.clone(),
        member_name: "Mira".into(),
        member_email: "mira@example.com".into(),
        is_server_admin: true,
        must_change_password: false,
        session: false,
        announced: Vec::new(),
    };
    let updated = account
        .update_default_role(&token, &workspace_id, Role::Editor)
        .unwrap();
    assert_eq!(updated.default_role, Role::Editor);
    let invited = account
        .invite_member(&token, &workspace_id, "alex@example.com", None)
        .unwrap();
    assert_eq!(invited.effective_role, Role::Editor);
    let overridden = account
        .update_member_role(&token, &workspace_id, &target_id, Some(Role::Viewer))
        .unwrap();
    assert_eq!(overridden.role_override, Some(Role::Viewer));
    assert_eq!(overridden.effective_role, Role::Viewer);
    let reset = account
        .update_member_role(&token, &workspace_id, &target_id, None)
        .unwrap();
    assert_eq!(reset.role_override, None);
    assert_eq!(reset.effective_role, Role::Editor);
    account
        .remove_member(&token, &workspace_id, &target_id)
        .unwrap();
    let access = account.workspace_access(&token, &workspace_id).unwrap();
    assert_eq!(access.default_role, Role::Editor);
    assert_eq!(access.members.len(), 1);
    let records = handle.join().unwrap();
    assert_eq!(records.len(), 12);
    assert_eq!(
        (records[1].method.as_str(), records[1].path.as_str()),
        ("PATCH", format!("/v1/workspaces/{workspace_id}").as_str())
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[1].body).unwrap(),
        serde_json::json!({"name":null,"default_role":"editor"})
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[3].body).unwrap(),
        serde_json::json!({"email":"alex@example.com","role":null})
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[5].body).unwrap(),
        serde_json::json!({"role":"viewer"})
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[7].body).unwrap(),
        serde_json::json!({"role":null})
    );
    assert_eq!(
        (records[9].method.as_str(), records[9].path.as_str()),
        (
            "DELETE",
            format!("/v1/workspaces/{workspace_id}/members/{target_id}").as_str()
        )
    );
    assert_eq!(
        (records[11].method.as_str(), records[11].path.as_str()),
        (
            "GET",
            format!("/v1/workspaces/{workspace_id}/members").as_str()
        )
    );
}

#[test]
fn self_service_keys_refresh_create_and_revoke_from_state() {
    let key_id = model::id();
    let token_id = model::id();
    let secret = format!("{token_id}.{}", "c".repeat(43));
    let info = serde_json::json!({
        "instance_id": model::id(),
        "name": "North",
        "versions": [shared::API_VERSION],
        "setup_required": false,
    });
    let instance = info["instance_id"].as_str().unwrap().to_owned();
    let info = info.to_string();
    let list = serde_json::json!([{
        "id": key_id,
        "label": "Laptop",
        "created_at": 10,
        "expires_at": null,
        "last_used_at": null,
        "revoked": false,
        "kind": "api_key",
        "current": false,
    }])
    .to_string();
    let created = serde_json::json!({
        "key": secret,
        "id": token_id,
        "label": "New key",
        "expires_at": null,
        "created_at": 20,
    })
    .to_string();
    let (origin, handle) = serve_http(vec![
        (200, info.clone()),
        (200, list),
        (200, info.clone()),
        (201, created),
        (200, info),
        (204, String::new()),
    ]);
    let (root, mut s) = state_at(Role::Editor, &origin);
    let link = s.link().unwrap().clone();
    let account_key = link.account();
    let account = super::backend::ServerAccount {
        origin: origin.clone(),
        instance_id: instance,
        server_name: "North".into(),
        member_id: link.member_id.clone(),
        member_name: "Member".into(),
        member_email: "member@example.com".into(),
        is_server_admin: false,
        must_change_password: false,
        session: false,
        announced: Vec::new(),
    };
    s.team.accounts.insert(account_key.clone(), account);
    s.team.keys.insert(account_key.clone(), "synthetic".into());

    s.refresh_account_keys(&account_key);
    let done = s.team.jobs.pop().unwrap().join().unwrap();
    done(&mut s);
    assert_eq!(s.account_keys_list(&account_key).len(), 1);
    assert_eq!(
        s.account_keys_list(&account_key)[0].label.as_deref(),
        Some("Laptop")
    );

    s.open_create_key_dialog(&account_key);
    s.team.create_key_label = "New key".into();
    s.team.create_key_days = "30".into();
    s.confirm_create_key();
    let done = s.team.jobs.pop().unwrap().join().unwrap();
    done(&mut s);
    let shown = s.team.created_key.clone().unwrap();
    assert_eq!(shown.key, secret);
    assert_eq!(s.account_keys_list(&account_key).len(), 2);
    assert!(
        !serde_json::to_string(&s.team.account_keys)
            .unwrap()
            .contains(&secret)
    );
    s.dismiss();
    assert!(s.team.created_key.is_none());

    s.revoke_account_key(&account_key, &key_id);
    let done = s.team.jobs.pop().unwrap().join().unwrap();
    done(&mut s);
    assert!(
        s.account_keys_list(&account_key)
            .iter()
            .any(|key| key.id == key_id && key.revoked)
    );
    let records = handle.join().unwrap();
    assert_eq!(records.len(), 6);
    assert_eq!(
        (records[1].method.as_str(), records[1].path.as_str()),
        ("GET", "/v1/account/keys")
    );
    assert_eq!(
        (records[3].method.as_str(), records[3].path.as_str()),
        ("POST", "/v1/account/keys")
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[3].body).unwrap(),
        serde_json::json!({"label":"New key","days":30})
    );
    assert_eq!(
        (records[5].method.as_str(), records[5].path.as_str()),
        ("DELETE", format!("/v1/account/keys/{key_id}").as_str())
    );
    let _ = root;
    s.worker.take().unwrap().close();
}

#[test]
fn invited_collection_discovered_on_poll_appears_available() {
    if !super::isolated_data_dir() {
        return;
    }
    let member_id = model::id();
    let workspace_id = model::id();
    let info = serde_json::json!({
        "instance_id": model::id(),
        "name": "North",
        "versions": [shared::API_VERSION],
        "setup_required": false,
    });
    let instance = info["instance_id"].as_str().unwrap().to_owned();
    let info = info.to_string();
    let memberships = serde_json::json!({
        "member_id": member_id,
        "member_name": "Mira",
        "member_email": "mira@example.com",
        "is_server_admin": false,
        "must_change_password": false,
        "workspaces": [{
            "id": workspace_id,
            "name": "Invited",
            "role": "viewer",
            "revision": 0,
            "default_role": "viewer",
            "is_admin": false,
            "owner_id": model::id(),
        }],
    })
    .to_string();
    let (origin, handle) = serve_http(vec![(200, info.clone()), (200, memberships)]);
    let (_root, mut s) = state_at(Role::Editor, &origin);
    let link = s.link().unwrap().clone();
    let account_key = link.account();
    let account = super::backend::ServerAccount {
        origin: origin.clone(),
        instance_id: instance,
        server_name: "North".into(),
        member_id: link.member_id.clone(),
        member_name: "Member".into(),
        member_email: "member@example.com".into(),
        is_server_admin: false,
        must_change_password: false,
        session: false,
        announced: Vec::new(),
    };
    s.team.accounts.insert(account_key.clone(), account);
    s.team.keys.insert(account_key.clone(), "synthetic".into());
    s.team.links.get_mut(&s.workspace).unwrap().detached = true;
    s.poll_account(account_key.clone());
    let done = s.team.jobs.pop().unwrap().join().unwrap();
    done(&mut s);
    assert!(
        s.notice
            .contains("New shared collection available: Invited")
    );
    assert!(
        s.team
            .available
            .get(&account_key)
            .is_some_and(|list| list.iter().any(|a| a.id == workspace_id))
    );
    assert!(s.workspace_rows().iter().any(|(_, title, id)| {
        id == &format!("remote|{account_key}|{workspace_id}") && title.contains("Invited")
    }));
    handle.join().unwrap();
    while let Some(job) = s.team.jobs.pop() {
        let _ = job.join();
    }
    s.worker.take().unwrap().close();
}

#[test]
fn create_collection_with_editor_default_materializes_local_link() {
    const ENV: &str = "AETHER_TEST_LOOPBACK_DATA";
    if std::env::var_os(ENV).is_none() {
        let dir = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg(std::thread::current().name().unwrap())
            .env(ENV, dir.path())
            .env("RUNE_API_DATA_DIR", dir.path())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let member_id = model::id();
    let instance = model::id();
    let workspace_id = model::id();
    let token = format!("{member_id}.{}", "d".repeat(43));
    let info = serde_json::json!({
        "instance_id": instance,
        "name": "North",
        "versions": [shared::API_VERSION],
        "setup_required": false,
    })
    .to_string();
    let assignment_value = serde_json::json!({
        "id": workspace_id,
        "name": "Payments",
        "role": "editor",
        "revision": 0,
        "default_role": "editor",
        "is_admin": true,
        "owner_id": member_id,
    });
    let assignment = assignment_value.to_string();
    let memberships = serde_json::json!({
        "member_id": member_id,
        "member_name": "Mira",
        "member_email": "mira@example.com",
        "is_server_admin": false,
        "must_change_password": false,
        "workspaces": [assignment_value],
    })
    .to_string();
    let snapshot = serde_json::json!({"revision": 0, "items": []}).to_string();
    let (origin, handle) = serve_http(vec![
        (200, info.clone()),
        (201, assignment),
        (200, info),
        (200, memberships),
        (200, snapshot),
    ]);
    let account = super::backend::ServerAccount {
        origin,
        instance_id: instance,
        server_name: "North".into(),
        member_id: member_id.clone(),
        member_name: "Mira".into(),
        member_email: "mira@example.com".into(),
        is_server_admin: false,
        must_change_password: false,
        session: false,
        announced: Vec::new(),
    };
    let (info, link, created) = account
        .create_collection(&token, "Payments", Role::Editor)
        .unwrap();
    assert_eq!(created.default_role, Role::Editor);
    assert_eq!(created.role, Role::Editor);
    assert!(created.is_admin);
    assert_eq!(info.name, "Payments");
    assert_eq!(link.name, "Payments");
    assert_eq!(link.default_role, Role::Editor);
    assert!(link.is_admin);
    assert!(
        storage::workspace_link(&info.id)
            .unwrap()
            .is_some_and(|raw| raw.contains(&workspace_id))
    );
    let records = handle.join().unwrap();
    assert_eq!(records.len(), 5);
    assert_eq!(
        (records[1].method.as_str(), records[1].path.as_str()),
        ("POST", "/v1/workspaces")
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[1].body).unwrap(),
        serde_json::json!({"name":"Payments","default_role":"editor"})
    );
    assert_eq!(
        (records[4].method.as_str(), records[4].path.as_str()),
        ("GET", format!("/v1/workspaces/{workspace_id}").as_str())
    );
}

#[test]
fn login_password_propagates_two_factor_required_and_sends_otp() {
    let member_id = model::id();
    let token = format!("{member_id}.{}", "a".repeat(43));
    let instance = model::id();
    let info = serde_json::json!({
        "instance_id": instance,
        "name": "North",
        "versions": [shared::API_VERSION],
        "setup_required": false,
    })
    .to_string();
    let session = serde_json::json!({
        "token": token,
        "expires_at": null,
        "member_id": member_id,
        "member_name": "Admin",
        "member_email": "admin@example.com",
        "is_server_admin": true,
        "must_change_password": false,
    })
    .to_string();
    let memberships = serde_json::json!({
        "member_id": member_id,
        "member_name": "Admin",
        "member_email": "admin@example.com",
        "is_server_admin": true,
        "must_change_password": false,
        "workspaces": [],
    })
    .to_string();
    let (origin, handle) = serve_http(vec![
        (200, info.clone()),
        (
            401,
            r#"{"code":"two_factor_required","error":"Two-factor code required."}"#.into(),
        ),
    ]);
    let error = Selection::login_password(
        origin,
        "admin@example.com".into(),
        "synthetic-password".into(),
        None,
        None,
    )
    .unwrap_err();
    assert_eq!(error.code, Some("two_factor_required"));
    let records = handle.join().unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[1].body).unwrap(),
        serde_json::json!({"email":"admin@example.com","password":"synthetic-password"})
    );

    let (origin, handle) = serve_http(vec![
        (200, info.clone()),
        (200, session),
        (200, info),
        (200, memberships),
    ]);
    let selection = Selection::login_password(
        origin,
        "admin@example.com".into(),
        "synthetic-password".into(),
        Some("123456".into()),
        None,
    )
    .unwrap();
    assert!(selection.session);
    let records = handle.join().unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[1].body).unwrap(),
        serde_json::json!({
            "email":"admin@example.com",
            "password":"synthetic-password",
            "otp":"123456"
        })
    );
}

#[test]
fn forced_password_change_after_two_factor_login_clears_old_otp_and_completes() {
    if !super::isolated_data_dir() {
        return;
    }
    let member_id = model::id();
    let instance = model::id();
    let token = format!("{member_id}.{}", "e".repeat(43));
    let info = serde_json::json!({
        "instance_id": instance,
        "name": "North",
        "versions": [shared::API_VERSION],
        "setup_required": false,
    })
    .to_string();
    let session = serde_json::json!({
        "token": token,
        "expires_at": null,
        "member_id": member_id,
        "member_name": "Admin",
        "member_email": "admin@example.com",
        "is_server_admin": true,
        "must_change_password": true,
    })
    .to_string();
    let memberships = serde_json::json!({
        "member_id": member_id,
        "member_name": "Admin",
        "member_email": "admin@example.com",
        "is_server_admin": true,
        "must_change_password": true,
        "workspaces": [],
    })
    .to_string();
    let (origin, handle) = serve_http(vec![
        (200, info.clone()),
        (200, info.clone()),
        (200, session),
        (200, info.clone()),
        (200, memberships),
        (200, info),
        (204, String::new()),
    ]);
    let (_root, mut s) = state_at(Role::Editor, &origin);
    s.team.links.clear();
    s.show(Dialog::AddWorkspace);
    s.team.connect_mode = super::ConnectMode::Password;
    s.input = origin.clone();
    s.team.connect_email = "admin@example.com".into();
    s.team.connect_password = "temporary-password".into();
    s.team.otp_input = "123456".into();
    s.confirm_add_password();
    let done = s.team.jobs.pop().unwrap().join().unwrap();
    done(&mut s);
    assert_eq!(s.team.connect_mode, super::ConnectMode::ForcePasswordChange);
    assert!(s.team.otp_input.is_empty());
    assert!(
        s.team
            .selection
            .as_ref()
            .is_some_and(|sel| sel.must_change_password)
    );

    s.team.connect_password = "new-password".into();
    s.team.connect_password_confirm = "new-password".into();
    s.team.otp_input = "654321".into();
    s.confirm_add_force_password();
    let done = s.team.jobs.pop().unwrap().join().unwrap();
    done(&mut s);
    assert_eq!(s.team.connect_mode, super::ConnectMode::Password);
    assert!(
        s.team
            .selection
            .as_ref()
            .is_some_and(|sel| !sel.must_change_password)
    );
    let account_key = s.team.selection.as_ref().unwrap().account();
    assert!(s.team.accounts.contains_key(&account_key));
    assert_eq!(
        s.team.keys.get(&account_key).map(String::as_str),
        Some(token.as_str())
    );
    while let Some(job) = s.team.jobs.pop() {
        let _ = job.join();
    }
    let records = handle.join().unwrap();
    assert_eq!(records.len(), 7);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[2].body).unwrap(),
        serde_json::json!({
            "email":"admin@example.com",
            "password":"temporary-password",
            "otp":"123456"
        })
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&records[6].body).unwrap(),
        serde_json::json!({
            "current_password":"temporary-password",
            "new_password":"new-password",
            "otp":"654321"
        })
    );
    s.worker.take().unwrap().close();
}

struct CancelledLogin {
    member_id: String,
    instance: String,
    token: String,
    info: String,
    session: String,
    memberships: String,
}

fn cancelled_login_fixture() -> CancelledLogin {
    let member_id = model::id();
    let instance = model::id();
    let token = format!("{member_id}.{}", "d".repeat(43));
    let info = serde_json::json!({
        "instance_id": instance,
        "name": "North",
        "versions": [shared::API_VERSION],
        "setup_required": false,
    })
    .to_string();
    let session = serde_json::json!({
        "token": token,
        "expires_at": null,
        "member_id": member_id,
        "member_name": "Mira",
        "member_email": "mira@example.com",
        "is_server_admin": false,
        "must_change_password": false,
    })
    .to_string();
    let memberships = serde_json::json!({
        "member_id": member_id,
        "member_name": "Mira",
        "member_email": "mira@example.com",
        "is_server_admin": false,
        "must_change_password": false,
        "workspaces": [],
    })
    .to_string();
    CancelledLogin {
        member_id,
        instance,
        token,
        info,
        session,
        memberships,
    }
}

fn account_key_for(origin: &str, instance: &str, member: &str) -> String {
    super::backend::Selection {
        origin: origin.into(),
        key: String::new(),
        instance_id: instance.into(),
        server_name: String::new(),
        member_id: member.into(),
        member_name: String::new(),
        member_email: String::new(),
        is_server_admin: false,
        must_change_password: false,
        session: true,
        workspaces: Vec::new(),
        selected: Default::default(),
    }
    .account()
}

#[test]
fn cancelling_login_revokes_orphaned_session_and_removes_matching_keyring_entry() {
    if !super::isolated_data_dir() {
        return;
    }
    let (_root, mut s) = state_at(Role::Editor, "http://127.0.0.1:9");
    let fixture = cancelled_login_fixture();
    let (origin, handle) = serve_http(vec![
        (200, fixture.info.clone()),
        (200, fixture.info.clone()),
        (200, fixture.session.clone()),
        (200, fixture.info.clone()),
        (200, fixture.memberships.clone()),
        (200, fixture.info.clone()),
        (204, String::new()),
    ]);
    s.team.links.clear();
    s.show(Dialog::AddWorkspace);
    s.team.connect_mode = super::ConnectMode::Password;
    s.input = origin.clone();
    s.team.connect_email = "mira@example.com".into();
    s.team.connect_password = "synthetic-password".into();
    s.confirm_add_password();
    let worker = s.team.jobs.pop().unwrap();
    s.dismiss();
    let done = worker.join().unwrap();
    let account_key = account_key_for(&origin, &fixture.instance, &fixture.member_id);
    assert_eq!(
        crate::state::collaboration::vault::get(&account_key).unwrap(),
        fixture.token
    );
    done(&mut s);
    let records = handle.join().unwrap();
    assert_eq!(records.len(), 7);
    assert_eq!(
        (records[5].method.as_str(), records[5].path.as_str()),
        ("GET", "/v1/info")
    );
    assert_eq!(
        (records[6].method.as_str(), records[6].path.as_str()),
        ("POST", "/v1/auth/logout")
    );
    assert_eq!(
        records[6].authorization,
        Some(format!("Bearer {}", fixture.token))
    );
    assert!(crate::state::collaboration::vault::get(&account_key).is_err());
    s.worker.take().unwrap().close();

    // A newer token written for the same account is not clobbered by stale cleanup.
    let fixture = cancelled_login_fixture();
    let (origin, handle) = serve_http(vec![
        (200, fixture.info.clone()),
        (200, fixture.info.clone()),
        (200, fixture.session.clone()),
        (200, fixture.info.clone()),
        (200, fixture.memberships.clone()),
        (200, fixture.info.clone()),
        (204, String::new()),
    ]);
    let (_root, mut s) = state_at(Role::Editor, &origin);
    s.team.links.clear();
    s.show(Dialog::AddWorkspace);
    s.team.connect_mode = super::ConnectMode::Password;
    s.input = origin.clone();
    s.team.connect_email = "mira@example.com".into();
    s.team.connect_password = "synthetic-password".into();
    s.confirm_add_password();
    let worker = s.team.jobs.pop().unwrap();
    s.dismiss();
    let done = worker.join().unwrap();
    let account_key = account_key_for(&origin, &fixture.instance, &fixture.member_id);
    crate::state::collaboration::vault::set(&account_key, "newer-token").unwrap();
    assert_ne!(fixture.token, "newer-token");
    done(&mut s);
    let records = handle.join().unwrap();
    assert_eq!(records.len(), 7);
    assert_eq!(
        (records[6].method.as_str(), records[6].path.as_str()),
        ("POST", "/v1/auth/logout")
    );
    assert_eq!(
        records[6].authorization,
        Some(format!("Bearer {}", fixture.token))
    );
    assert_eq!(
        crate::state::collaboration::vault::get(&account_key).unwrap(),
        "newer-token"
    );
    s.worker.take().unwrap().close();

    // An already-connected account keeps its saved token when a cancelled
    // login temporarily overwrote it with a newer session token.
    let fixture = cancelled_login_fixture();
    let (origin, handle) = serve_http(vec![
        (200, fixture.info.clone()),
        (200, fixture.info.clone()),
        (200, fixture.session.clone()),
        (200, fixture.info.clone()),
        (200, fixture.memberships.clone()),
        (200, fixture.info.clone()),
        (204, String::new()),
    ]);
    let (_root, mut s) = state_at(Role::Editor, &origin);
    let account_key = account_key_for(&origin, &fixture.instance, &fixture.member_id);
    let saved_token = format!("{}.{}", model::id(), "e".repeat(43));
    s.team.keys.insert(account_key.clone(), saved_token.clone());
    crate::state::collaboration::vault::set(&account_key, &saved_token).unwrap();
    s.team.links.clear();
    s.show(Dialog::AddWorkspace);
    s.team.connect_mode = super::ConnectMode::Password;
    s.input = origin.clone();
    s.team.connect_email = "mira@example.com".into();
    s.team.connect_password = "synthetic-password".into();
    s.confirm_add_password();
    let worker = s.team.jobs.pop().unwrap();
    s.dismiss();
    let done = worker.join().unwrap();
    assert_eq!(
        crate::state::collaboration::vault::get(&account_key).unwrap(),
        fixture.token
    );
    done(&mut s);
    let records = handle.join().unwrap();
    assert_eq!(records.len(), 7);
    assert_eq!(
        (records[6].method.as_str(), records[6].path.as_str()),
        ("POST", "/v1/auth/logout")
    );
    assert_eq!(
        records[6].authorization,
        Some(format!("Bearer {}", fixture.token))
    );
    assert_ne!(
        records[6].authorization,
        Some(format!("Bearer {saved_token}"))
    );
    assert_eq!(
        crate::state::collaboration::vault::get(&account_key).unwrap(),
        saved_token
    );
    s.worker.take().unwrap().close();
}

#[test]
fn cancelled_login_restores_a_saved_token_that_only_existed_in_the_ring() {
    if !super::isolated_data_dir() {
        return;
    }
    let fixture = cancelled_login_fixture();
    let (origin, handle) = serve_http(vec![
        (200, fixture.info.clone()),
        (200, fixture.info.clone()),
        (200, fixture.session.clone()),
        (200, fixture.info.clone()),
        (200, fixture.memberships.clone()),
        (200, fixture.info.clone()),
        (204, String::new()),
    ]);
    let account_key = account_key_for(&origin, &fixture.instance, &fixture.member_id);
    let saved_token = format!("{}.{}", model::id(), "f".repeat(43));
    // Simulate a fresh launch: the token is only in the MemoryRing, with no
    // in-memory team.keys entry or vault cache.
    crate::state::collaboration::vault::put_in_ring_for_test(&account_key, &saved_token);
    let (_root, mut s) = state_at(Role::Editor, &origin);
    assert!(s.team.keys.is_empty());
    s.team.links.clear();
    s.show(Dialog::AddWorkspace);
    s.team.connect_mode = super::ConnectMode::Password;
    s.input = origin.clone();
    s.team.connect_email = "mira@example.com".into();
    s.team.connect_password = "synthetic-password".into();
    s.confirm_add_password();
    let worker = s.team.jobs.pop().unwrap();
    s.dismiss();
    let done = worker.join().unwrap();
    assert_eq!(
        crate::state::collaboration::vault::get(&account_key).unwrap(),
        fixture.token
    );
    done(&mut s);
    let records = handle.join().unwrap();
    assert_eq!(records.len(), 7);
    assert_eq!(
        (records[6].method.as_str(), records[6].path.as_str()),
        ("POST", "/v1/auth/logout")
    );
    assert_eq!(
        records[6].authorization,
        Some(format!("Bearer {}", fixture.token))
    );
    assert_ne!(
        records[6].authorization,
        Some(format!("Bearer {saved_token}"))
    );
    assert_eq!(
        crate::state::collaboration::vault::get(&account_key).unwrap(),
        saved_token
    );
    s.worker.take().unwrap().close();
}

#[test]
fn password_change_cleanup_keeps_only_previous_tokens_the_server_still_accepts() {
    let fixture = cancelled_login_fixture();
    let previous = format!("{}.{}", model::id(), "e".repeat(43));
    // A manual API key survives the password change.
    let (origin, handle) = serve_http(vec![
        (200, fixture.info.clone()),
        (200, fixture.memberships.clone()),
    ]);
    assert!(crate::state::collaboration::previous_still_valid(
        &origin,
        &fixture.instance,
        &previous
    ));
    let records = handle.join().unwrap();
    assert_eq!(records[1].authorization, Some(format!("Bearer {previous}")));
    // A revoked session is dropped.
    let (origin, handle) = serve_http(vec![
        (200, fixture.info.clone()),
        (401, r#"{"error":"unauthorized"}"#.into()),
    ]);
    assert!(!crate::state::collaboration::previous_still_valid(
        &origin,
        &fixture.instance,
        &previous
    ));
    handle.join().unwrap();
}

#[test]
fn double_cancel_resolves_the_previous_token_chain() {
    if !super::isolated_data_dir() {
        return;
    }
    let account = "server:double-cancel";
    let t1 = format!("{}.{}", model::id(), "1".repeat(43));
    let t2 = format!("{}.{}", model::id(), "2".repeat(43));
    let t3 = format!("{}.{}", model::id(), "3".repeat(43));
    crate::state::collaboration::vault::put_in_ring_for_test(account, &t1);

    // Sign-in A swaps T1 -> T2 and is cancelled; its cleanup is still pending.
    let (stored_a, prev_a) = crate::state::collaboration::store_key_for(account, &t2);
    assert!(stored_a);
    assert_eq!(prev_a.as_deref(), Some(t1.as_str()));
    crate::state::collaboration::remember_orphaned(account, &t2, prev_a.as_deref());

    // Sign-in B swaps T2 -> T3 before A's cleanup runs; it must chain past T2.
    let (stored_b, prev_b) = crate::state::collaboration::store_key_for(account, &t3);
    assert!(stored_b);
    assert_eq!(prev_b.as_deref(), Some(t1.as_str()));
    crate::state::collaboration::remember_orphaned(account, &t3, prev_b.as_deref());

    crate::state::collaboration::restore_after_orphan(account, &t2, stored_a, prev_a);
    crate::state::collaboration::forget_orphaned(account, &t2);
    crate::state::collaboration::restore_after_orphan(account, &t3, stored_b, prev_b);
    crate::state::collaboration::forget_orphaned(account, &t3);
    assert_eq!(
        crate::state::collaboration::vault::get(account).unwrap(),
        t1
    );
}
