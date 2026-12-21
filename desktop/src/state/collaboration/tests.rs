use super::backend::review_between;
use super::*;
use crate::persistence::Worker;
use crate::state::TreeItem;
use model::Request;
use shared::{Role, Snapshot, VersionedItem};
use sync_client::Queue;

pub(crate) fn isolated_data_dir() -> bool {
    const ROOT: &str = "AETHER_TEST_COLLAB_DATA_ROOT";
    if let Some(root) = std::env::var_os(ROOT) {
        assert_eq!(storage::data_dir().unwrap(), std::path::Path::new(&root));
        return true;
    }
    let dir = tempfile::tempdir().unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg(std::thread::current().name().unwrap())
        .env(ROOT, dir.path())
        .env("RUNE_API_DATA_DIR", dir.path())
        .status()
        .unwrap();
    assert!(status.success());
    false
}

pub(crate) fn state(role: Role) -> (tempfile::TempDir, State) {
    state_at(role, "https://test.invalid")
}

fn state_at(role: Role, origin: &str) -> (tempfile::TempDir, State) {
    let root = tempfile::tempdir().unwrap();
    let mut s = super::super::tests::workspace();
    s.workspace = model::id();
    let r = Request {
        folder: "Collection".into(),
        name: "One".into(),
        url: "https://fixture.invalid/one".into(),
        revision: 1,
        ..Default::default()
    };
    s.ws.requests.push(r.clone());
    s.ws.environments.clear();
    s.tab_mut().request = r;
    sharing::ensure_ids(&mut s.ws);
    let items = sharing::project(&s.ws)
        .unwrap()
        .into_iter()
        .map(|(id, item)| VersionedItem {
            id,
            version: 1,
            author: "Peer".into(),
            saved_at: 1,
            item: Some(item),
        })
        .collect();
    let link = Link {
        origin: origin.into(),
        instance_id: model::id(),
        member_id: model::id(),
        member_name: "Member".into(),
        member_email: String::new(),
        workspace_id: model::id(),
        name: "Team".into(),
        role,
        default_role: Role::Viewer,
        is_admin: false,
        queue: Queue::from_snapshot(Snapshot { revision: 2, items }).unwrap(),
        unreviewed: Default::default(),
        last_sync: 1,
        detached: false,
        forgotten: false,
        locked: false,
        generation: model::id(),
    };
    let mut store = storage::Store::open_dir(root.path()).unwrap();
    store
        .commit_sync(&s.ws, &[], &[], &link.encode().unwrap())
        .unwrap();
    s.team.opened(&s.workspace, Some(link));
    s.worker = Some(Worker::start_with_writer(
        store,
        &s.workspace,
        &s.ws,
        |_| {},
        |_, _| panic!("No keyring edits"),
    ));
    (root, s)
}

fn install_remote_change(s: &mut State, name: &str, url: &str) {
    let id = s.tab().request.id.clone();
    let mut link = s.link().unwrap().clone();
    let mut items = link.queue.items();
    let item = items.get_mut(&id).unwrap();
    item.name = name.into();
    let shared::SharedKind::Http {
        url: remote_url, ..
    } = &mut item.kind
    else {
        panic!()
    };
    *remote_url = url.into();
    link.queue
        .pull(Snapshot {
            revision: 3,
            items: items
                .into_iter()
                .map(|(key, item)| VersionedItem {
                    version: if key == id { 2 } else { 1 },
                    id: key,
                    item: Some(item),
                    author: "Peer".into(),
                    saved_at: 2,
                })
                .collect(),
        })
        .unwrap();
    s.install_remote(link).unwrap();
}

pub(crate) fn flag_link(s: &mut State, id: &str) {
    s.team
        .links
        .get_mut(&s.workspace)
        .unwrap()
        .unreviewed
        .insert(id.to_owned(), None);
}

fn flag_current_request(s: &mut State) -> String {
    let id = s.tab().request.id.clone();
    let trusted = s.link().unwrap().queue.items()[&id].clone();
    install_remote_change(s, "One", "https://attacker.invalid/");
    assert_eq!(s.tab().request.url, "https://attacker.invalid/");
    s.team
        .links
        .get_mut(&s.workspace)
        .unwrap()
        .unreviewed
        .insert(id.clone(), Some(trusted));
    let target = s.tab().request.clone();
    assert!(!s.allow_team_send(&[&target]));
    s.dismiss();
    id
}

fn runtime(s: State) -> rune::Runtime<State> {
    rune::Runtime::new(s, crate::view, (1200., 900.), rune::Env::new(true, 1.))
}

fn shared_folder(id: &str, name: &str) -> shared::SharedItem {
    shared::SharedItem {
        id: id.into(),
        parent_id: None,
        name: name.into(),
        description: String::new(),
        auth: shared::SharedAuth::default(),
        kind: shared::SharedKind::Folder {},
    }
}

fn shared_http(id: &str, parent: &str, url: &str) -> shared::SharedItem {
    shared::SharedItem {
        id: id.into(),
        parent_id: Some(parent.into()),
        name: "One".into(),
        description: String::new(),
        auth: shared::SharedAuth::default(),
        kind: shared::SharedKind::Http {
            method: "GET".into(),
            url: url.into(),
            params: Vec::new(),
            headers: Vec::new(),
            graphql: false,
            timeout: 0,
            http_version: String::new(),
            body: shared::SharedBody::Empty {},
        },
    }
}

fn postman_collection(name: &str, url: &str) -> String {
    serde_json::json!({
        "info": {"name": name},
        "item": [{
            "name": "Ping",
            "request": {"method": "GET", "url": url}
        }]
    })
    .to_string()
}

#[test]
fn autosave_never_queues_typing_and_two_explicit_saves_survive_restart_in_order() {
    let (root, mut s) = state(Role::Editor);
    let id = s.tab().request.id.clone();
    s.edit(|r| r.url.push_str("/first"));
    s.persist();
    assert_eq!(s.link().unwrap().queue.pending(), 0);
    s.save();
    s.save();
    s.edit(|r| r.url.push_str("/second"));
    s.save();
    let worker = s.worker.take().unwrap();
    worker.flush().unwrap();
    worker.close();
    let store = storage::Store::open_dir(root.path()).unwrap();
    let versions = store.revisions(&id).unwrap();
    assert_eq!(versions.len(), 2);
    assert!(versions[0].request.url.ends_with("/second"));
    assert!(versions[1].request.url.ends_with("/first"));
    let mut q = Link::load(&store).unwrap().unwrap().queue;
    assert_eq!(q.pending(), 2);
    let op = q.ready().pop().unwrap();
    assert_eq!(op.id, id);
    assert!(
        matches!(&op.mutation.item.as_ref().unwrap().kind, shared::SharedKind::Http { url, .. } if url.ends_with("/first"))
    );
    q.acknowledge(
        &op,
        shared::Receipt {
            version: 2,
            revision: 3,
        },
    )
    .unwrap();
    assert_eq!(q.ready()[0].version, Some(2));
}

#[test]
fn a_failed_commit_cannot_hand_an_uncommitted_write_to_the_network_worker() {
    let (_root, mut s) = state(Role::Editor);
    s.ws.sidebar = f32::NAN;
    s.edit(|r| r.name = "Not committed".into());
    s.save();
    assert_eq!(s.link().unwrap().queue.pending(), 1);
    assert!(
        s.worker
            .as_ref()
            .unwrap()
            .committed_link()
            .recv()
            .unwrap()
            .is_err()
    );
    s.worker.take().unwrap().close();
}

#[test]
fn merge_with_a_marked_secret_is_rejected_before_approval_or_network_access() {
    let (_root, mut s) = state(Role::Editor);
    s.edit(|r| r.name = "My edit".into());
    s.save();
    let link = s.team.links.get_mut(&s.workspace).unwrap();
    let op = link.queue.ready().pop().unwrap();
    link.queue.blocked(&op).unwrap();
    let conflict = link.queue.conflicts().pop().unwrap();
    let mut merged = conflict.local.clone().unwrap();
    merged.description = "synthetic-secret-value".into();
    s.ws.environments.push(model::Environment {
        name: "Local".into(),
        variables: vec![model::Variable {
            id: model::id(),
            name: "value".into(),
            value: merged.description.clone(),
            secret: true,
        }],
    });
    s.dialog = Dialog::TeamReview;
    s.team.review = Some((conflict, link.generation.clone()));
    s.resolve_team(Choice::Merge(Box::new(merged)));
    assert!(s.notice.contains("marked secret"));
    assert!(s.team.jobs.is_empty());
    let link = s.link().unwrap();
    assert_eq!(link.queue.status(&op.id), Some("Conflict"));
    assert!(link.queue.ready().is_empty());
    assert!(!link.encode().unwrap().contains("synthetic-secret"));
    s.worker.take().unwrap().close();
}

#[test]
fn viewer_and_editor_send_immediately_and_viewer_save_is_read_only() {
    for (role, viewer) in [(Role::Viewer, true), (Role::Editor, false)] {
        let (_root, mut s) = state(role);
        assert_eq!(s.is_viewer(), viewer);
        assert_eq!(s.team_save_label(), "Save");
        s.edit(|r| r.url.push_str("/local"));
        let target = s.tab().request.clone();
        assert!(s.allow_team_send(&[&target]));
        assert!(s.allow_team_send(&[&target]));
        assert_ne!(s.dialog, Dialog::Connections);
        if viewer {
            s.save();
            assert_eq!(s.link().unwrap().queue.pending(), 0);
            assert!(s.notice.contains("read-only"));
            assert_eq!(s.dialog, Dialog::None);
        }
        s.worker.take().unwrap().close();
    }
}

#[test]
fn review_gate_blocks_flagged_request_and_ancestor_folder_until_trust() {
    let (_root, mut s) = state(Role::Editor);
    let request_id = s.tab().request.id.clone();
    let folder_id = s.ws.folder_ids["Collection"].clone();
    let generation = s.link().unwrap().generation.clone();
    s.team
        .links
        .get_mut(&s.workspace)
        .unwrap()
        .unreviewed
        .insert(request_id.clone(), None);
    let target = s.tab().request.clone();
    assert!(!s.allow_team_send(&[&target]));
    assert_eq!(s.dialog, Dialog::TeamTrust);
    assert_eq!(s.team.trust, vec![request_id]);
    s.trust_team_changes();
    assert_eq!(s.dialog, Dialog::None);
    assert!(s.link().unwrap().unreviewed.is_empty());
    assert_ne!(s.link().unwrap().generation, generation);
    assert!(s.notice.contains("trusted"));
    let committed = s
        .worker
        .as_ref()
        .unwrap()
        .committed_link()
        .recv()
        .unwrap()
        .unwrap();
    assert!(committed.unreviewed.is_empty());
    let target = s.tab().request.clone();
    assert!(s.allow_team_send(&[&target]));

    let before = s.link().unwrap().generation.clone();
    s.team
        .links
        .get_mut(&s.workspace)
        .unwrap()
        .unreviewed
        .insert(folder_id.clone(), None);
    let target = s.tab().request.clone();
    assert!(!s.allow_team_send(&[&target]));
    assert_eq!(s.dialog, Dialog::TeamTrust);
    assert_eq!(s.team.trust, vec![folder_id]);
    s.trust_team_changes();
    assert_eq!(s.dialog, Dialog::None);
    assert!(s.link().unwrap().unreviewed.is_empty());
    assert_ne!(s.link().unwrap().generation, before);
    s.worker.take().unwrap().close();
}

#[test]
fn viewer_can_trust_review_changes_locally() {
    let (_root, mut s) = state(Role::Viewer);
    let id = s.tab().request.id.clone();
    s.team
        .links
        .get_mut(&s.workspace)
        .unwrap()
        .unreviewed
        .insert(id, None);
    let target = s.tab().request.clone();
    assert!(!s.allow_team_send(&[&target]));
    assert_eq!(s.dialog, Dialog::TeamTrust);
    s.trust_team_changes();
    assert_eq!(s.dialog, Dialog::None);
    assert!(s.link().unwrap().unreviewed.is_empty());
    s.worker.take().unwrap().close();
}

#[test]
fn staging_clears_a_flag_only_when_the_saved_change_is_reverted() {
    let (_root, mut s) = state(Role::Editor);
    let id = s.tab().request.id.clone();
    let mut trusted = s.link().unwrap().queue.items()[&id].clone();
    s.team
        .links
        .get_mut(&s.workspace)
        .unwrap()
        .unreviewed
        .insert(id.clone(), Some(trusted.clone()));
    s.edit(|r| r.name = "Renamed".into());
    s.save();
    assert!(!s.link().unwrap().unreviewed.contains_key(&id));

    if let shared::SharedKind::Http { url, .. } = &mut trusted.kind {
        *url = "https://trusted.invalid/".into();
    }
    s.team
        .links
        .get_mut(&s.workspace)
        .unwrap()
        .unreviewed
        .insert(id.clone(), Some(trusted));
    s.edit(|r| r.name = "Renamed again".into());
    s.save();
    assert!(s.link().unwrap().unreviewed.contains_key(&id));
    s.edit(|r| r.url = "https://trusted.invalid/".into());
    s.save();
    assert!(!s.link().unwrap().unreviewed.contains_key(&id));

    s.team
        .links
        .get_mut(&s.workspace)
        .unwrap()
        .unreviewed
        .insert(id.clone(), None);
    s.edit(|r| r.name = "Teammate-created edit".into());
    s.save();
    assert_eq!(s.link().unwrap().unreviewed.get(&id), Some(&None));
    s.worker.take().unwrap().close();
}

#[test]
fn resolution_keeps_the_earliest_trusted_item_and_merge_clears_flags() {
    let (_root, mut s) = state(Role::Editor);
    let id = s.tab().request.id.clone();
    let before = s.link().unwrap().queue.items()[&id].clone();
    let mut after = before.clone();
    if let shared::SharedKind::Http { url, .. } = &mut after.kind {
        *url = "https://attacker.invalid/".into();
    }
    let mut link = s.link().unwrap().clone();
    link.review_resolution(&id, Some(&before), Some(&after), false);
    assert_eq!(link.unreviewed.get(&id), Some(&Some(before.clone())));
    let mut later = after.clone();
    later.name = "Later".into();
    link.review_resolution(&id, Some(&after), Some(&later), false);
    assert_eq!(link.unreviewed.get(&id), Some(&Some(before.clone())));
    link.review_resolution(&id, Some(&later), Some(&before), false);
    assert!(!link.unreviewed.contains_key(&id));
    link.review_resolution(&id, Some(&before), Some(&after), false);
    assert!(link.unreviewed.contains_key(&id));
    link.review_resolution(&id, Some(&before), Some(&after), true);
    assert!(!link.unreviewed.contains_key(&id));

    link.review_resolution("new-request", None, Some(&after), false);
    assert_eq!(link.unreviewed.get("new-request"), Some(&None));
    let folder_id = s.ws.folder_ids["Collection"].clone();
    let folder = link.queue.items()[&folder_id].clone();
    link.review_resolution("new-folder", None, Some(&folder), false);
    assert!(!link.unreviewed.contains_key("new-folder"));
    let mut authenticated = folder;
    authenticated.auth.scheme = shared::SharedScheme::Bearer;
    link.review_resolution("new-auth-folder", None, Some(&authenticated), false);
    assert_eq!(link.unreviewed.get("new-auth-folder"), Some(&None));
    s.worker.take().unwrap().close();
}

#[test]
fn legacy_link_json_with_review_field_upgrades() {
    let (_root, mut s) = state(Role::Editor);
    let link = s.link().unwrap().clone();
    let mut value = serde_json::to_value(&link).unwrap();
    let object = value.as_object_mut().unwrap();
    object.remove("member_name");
    object.remove("member_email");
    object.remove("is_admin");
    object.remove("default_role");
    object.insert("review".into(), serde_json::json!(["req-1", "folder-1"]));
    let decoded = Link::decode(&value.to_string()).unwrap();
    assert_eq!(decoded.member_name, "");
    assert_eq!(decoded.member_email, "");
    assert!(!decoded.is_admin);
    assert_eq!(decoded.default_role, Role::Viewer);
    assert_eq!(decoded.workspace_id, link.workspace_id);
    assert_eq!(decoded.role, Role::Editor);
    s.worker.take().unwrap().close();
}

#[test]
fn outdated_tab_never_blocks_send_and_reload_latest_pulls_server_copy() {
    let (_root, mut s) = state(Role::Editor);
    let id = s.tab().request.id.clone();
    s.edit(|r| r.name = "My draft".into());
    install_remote_change(&mut s, "Server name", "https://another.invalid/");
    assert!(s.tab().outdated);
    assert_eq!(s.tab().request.name, "My draft");
    assert_eq!(s.ws.requests[0].name, "Server name");
    assert_eq!(s.ws.requests[0].url, "https://another.invalid/");
    let target = s.tab().request.clone();
    assert!(s.allow_team_send(&[&target]));
    assert_eq!(s.dialog, Dialog::None);
    assert_eq!(s.team_save_label(), "Save");
    assert_eq!(s.link().unwrap().queue.pending(), 0);
    s.reload_latest();
    assert!(!s.tab().outdated);
    assert!(!s.tab().dirty);
    assert_eq!(s.tab().request.id, id);
    assert_eq!(s.tab().request.name, "Server name");
    assert_eq!(s.tab().request.url, "https://another.invalid/");
    assert!(s.notice.contains("Reloaded latest"));
    s.worker.take().unwrap().close();
}

#[test]
fn outdated_save_prompts_and_cancel_leaves_state_unchanged() {
    let (_root, mut s) = state(Role::Editor);
    s.edit(|r| r.name = "My draft".into());
    install_remote_change(&mut s, "Server name", "https://another.invalid/");
    assert!(s.tab().outdated);
    s.save();
    assert_eq!(s.dialog, Dialog::OutdatedSave(false));
    assert!(s.tab().outdated);
    assert_eq!(s.tab().request.name, "My draft");
    assert_eq!(s.ws.requests[0].name, "Server name");
    assert_eq!(s.link().unwrap().queue.pending(), 0);
    s.dismiss();
    assert_eq!(s.dialog, Dialog::None);
    assert!(s.tab().outdated);
    assert_eq!(s.tab().request.name, "My draft");
    assert_eq!(s.ws.requests[0].name, "Server name");
    assert_eq!(s.link().unwrap().queue.pending(), 0);
    s.worker.take().unwrap().close();
}

#[test]
fn overwrite_with_mine_from_outdated_prompt_enqueues_my_version() {
    let (_root, mut s) = state(Role::Editor);
    let id = s.tab().request.id.clone();
    s.edit(|r| r.name = "My draft".into());
    install_remote_change(&mut s, "Server name", "https://another.invalid/");
    s.save();
    assert_eq!(s.dialog, Dialog::OutdatedSave(false));
    assert_eq!(s.link().unwrap().queue.pending(), 0);
    let mut rt = runtime(s);
    rt.update(|s, tx| s.overwrite_outdated(tx));
    let s = &mut rt.state;
    assert_eq!(s.dialog, Dialog::None);
    assert!(!s.tab().outdated);
    assert_eq!(s.tab().request.name, "My draft");
    assert_eq!(s.ws.requests[0].name, "My draft");
    let link = s.link().unwrap();
    assert_eq!(link.queue.pending(), 1);
    let op = link.queue.ready().pop().unwrap();
    assert_eq!(op.id, id);
    assert_eq!(op.version, Some(2));
    assert!(
        matches!(&op.mutation.item.as_ref().unwrap().kind, shared::SharedKind::Http { url, .. } if url.ends_with("/one"))
    );
    assert_eq!(op.mutation.item.as_ref().unwrap().name, "My draft");
    assert!(s.notice.contains("Saved."));
    s.worker.take().unwrap().close();
}

#[test]
fn reload_latest_from_outdated_prompt_discards_the_draft() {
    let (_root, mut s) = state(Role::Editor);
    s.edit(|r| r.name = "My draft".into());
    install_remote_change(&mut s, "Server name", "https://another.invalid/");
    s.save();
    assert_eq!(s.dialog, Dialog::OutdatedSave(false));
    s.reload_outdated();
    assert_eq!(s.dialog, Dialog::None);
    assert!(!s.tab().outdated);
    assert!(!s.tab().dirty);
    assert_eq!(s.tab().request.name, "Server name");
    assert_eq!(s.tab().request.url, "https://another.invalid/");
    assert_eq!(s.link().unwrap().queue.pending(), 0);
    assert!(s.notice.contains("Reloaded latest"));
    s.worker.take().unwrap().close();
}

#[test]
fn save_before_close_from_outdated_tab_closes_after_overwrite() {
    let (_root, mut s) = state(Role::Editor);
    let id = s.tab().request.id.clone();
    s.edit(|r| r.name = "My draft".into());
    install_remote_change(&mut s, "Server name", "https://another.invalid/");
    s.close(0);
    assert_eq!(s.dialog, Dialog::Close);
    let mut rt = runtime(s);
    rt.update(|s, tx| {
        s.save_before_close(tx);
        assert_eq!(s.dialog, Dialog::OutdatedSave(false));
        assert_eq!(s.link().unwrap().queue.pending(), 0);
        s.overwrite_outdated(tx);
    });
    let s = &mut rt.state;
    assert_eq!(s.dialog, Dialog::None);
    assert!(!s.tabs.iter().any(|t| t.request.id == id));
    assert_eq!(s.ws.requests[0].name, "My draft");
    let link = s.link().unwrap();
    assert_eq!(link.queue.pending(), 1);
    let op = link.queue.ready().pop().unwrap();
    assert_eq!(op.id, id);
    assert_eq!(op.version, Some(2));
    s.worker.take().unwrap().close();
}

#[test]
fn save_before_close_from_outdated_tab_with_literal_credential_uses_save_dialog() {
    let (_root, mut s) = state(Role::Editor);
    let id = s.tab().request.id.clone();
    s.edit(|r| {
        r.name = "My draft".into();
        r.auth = model::Auth::Bearer;
        r.auth_value = "literal-secret".into();
    });
    install_remote_change(&mut s, "Server name", "https://another.invalid/");
    s.close(0);
    assert_eq!(s.dialog, Dialog::Close);
    let mut rt = runtime(s);
    rt.update(|s, tx| {
        s.save_before_close(tx);
        assert_eq!(s.dialog, Dialog::OutdatedSave(false));
        assert_eq!(s.link().unwrap().queue.pending(), 0);
        s.overwrite_outdated(tx);
        assert_eq!(s.dialog, Dialog::Save);
        assert!(!s.check);
        assert_eq!(s.link().unwrap().queue.pending(), 0);
    });
    rt.frame(1. / 60.);
    assert_eq!(
        rt.find_all_by_role("checkbox", "Omit these fields from the saved copy")
            .len(),
        1
    );
    rt.update(|s, tx| {
        s.check = true;
        s.confirm(tx);
    });
    let s = &mut rt.state;
    assert_eq!(s.dialog, Dialog::None);
    let tab = s.tabs.iter().find(|t| t.request.id == id).unwrap();
    assert!(tab.dirty);
    assert_eq!(tab.request.auth, model::Auth::Bearer);
    assert_eq!(tab.request.auth_value, "literal-secret");
    assert!(
        s.notice
            .contains("Saved without credentials. The open draft still contains them.")
    );
    assert_eq!(s.ws.requests[0].name, "My draft");
    assert_eq!(s.ws.requests[0].auth, model::Auth::None);
    assert!(s.ws.requests[0].auth_value.is_empty());
    let link = s.link().unwrap();
    assert_eq!(link.queue.pending(), 1);
    assert_eq!(link.queue.ready().len(), 1);
    let op = link.queue.ready().pop().unwrap();
    assert_eq!(op.id, id);
    assert_eq!(op.version, Some(2));
    s.worker.take().unwrap().close();
}

#[test]
fn outdated_deleted_save_offers_restore_mine() {
    let (_root, mut s) = state(Role::Editor);
    let id = s.tab().request.id.clone();
    s.edit(|r| r.name = "My draft".into());
    let mut link = s.link().unwrap().clone();
    let items = link.queue.items();
    link.queue
        .pull(Snapshot {
            revision: 3,
            items: items
                .into_iter()
                .map(|(key, item)| {
                    let deleted = key == id;
                    VersionedItem {
                        version: if deleted { 2 } else { 1 },
                        id: key,
                        item: (!deleted).then_some(item),
                        author: "Peer".into(),
                        saved_at: 2,
                    }
                })
                .collect(),
        })
        .unwrap();
    s.install_remote(link).unwrap();
    assert!(s.tab().outdated);
    assert!(s.ws.requests.is_empty());
    s.save();
    assert_eq!(s.dialog, Dialog::OutdatedSave(true));
    assert_eq!(s.link().unwrap().queue.pending(), 0);
    let mut rt = runtime(s);
    rt.update(|s, tx| s.overwrite_outdated(tx));
    let s = &mut rt.state;
    assert_eq!(s.dialog, Dialog::Save);
    assert!(s.ws.requests.is_empty());
    assert_eq!(s.link().unwrap().queue.pending(), 0);
    rt.update(|s, tx| s.confirm(tx));
    let s = &mut rt.state;
    assert_eq!(s.dialog, Dialog::None);
    assert_eq!(s.ws.requests[0].name, "My draft");
    assert_eq!(s.link().unwrap().queue.pending(), 1);
    s.worker.take().unwrap().close();
}

#[test]
fn undo_delete_restores_directly_in_linked_editor_workspace() {
    let (_root, mut s) = state(Role::Editor);
    let id = s.ws.requests[0].id.clone();
    s.manage(&id);
    s.ask_delete();
    s.delete();
    assert!(s.ws.requests.is_empty());
    assert_eq!(s.ws.trash.len(), 1);
    crate::organize::undo(&mut s);
    assert!(s.ws.trash.is_empty());
    assert_eq!(s.ws.requests.len(), 1);
    assert_eq!(s.ws.requests[0].id, id);
    assert_eq!(s.link().unwrap().queue.pending(), 2);
    assert!(s.notice.contains("Restored from Trash"));
    s.worker.take().unwrap().close();
}

#[test]
fn editor_collection_import_stages_in_linked_workspace() {
    let (_root, mut s) = state(Role::Editor);
    s.import_text(postman_collection(
        "Team API",
        "https://import.invalid/ping",
    ));
    assert_eq!(s.dialog, Dialog::Preview);
    s.finish_import();
    assert_eq!(s.dialog, Dialog::None);
    assert_eq!(s.ws.requests.len(), 2);
    let imported =
        s.ws.requests
            .iter()
            .find(|r| r.url == "https://import.invalid/ping")
            .unwrap();
    assert_eq!(imported.folder, "Team API");
    assert!(s.notice.contains("Imported 1 requests."));
    let link = s.link().unwrap();
    assert!(link.queue.pending() >= 1);
    assert_eq!(link.queue.status(&imported.id), Some("Pending"));
    s.worker.take().unwrap().close();
}

#[test]
fn linked_collection_import_rejects_viewers_secrets_and_binary_bodies() {
    let (_root, mut viewer) = state(Role::Viewer);
    viewer.import_text(postman_collection(
        "Team API",
        "https://import.invalid/ping",
    ));
    assert_eq!(viewer.dialog, Dialog::Preview);
    viewer.finish_import();
    assert!(viewer.notice.contains("read-only"));
    assert_eq!(viewer.ws.requests.len(), 1);
    assert_eq!(viewer.link().unwrap().queue.pending(), 0);
    assert_eq!(viewer.dialog, Dialog::Preview);
    viewer.worker.take().unwrap().close();

    let (_root, mut secret) = state(Role::Editor);
    secret.ws.environments.push(model::Environment {
        name: "Local".into(),
        variables: vec![model::Variable {
            id: model::id(),
            name: "token".into(),
            value: "synthetic-secret-value".into(),
            secret: true,
        }],
    });
    secret.import_text(postman_collection(
        "Secret API",
        "https://import.invalid/synthetic-secret-value",
    ));
    assert_eq!(secret.dialog, Dialog::Preview);
    secret.finish_import();
    assert!(secret.notice.contains("marked secret"));
    assert_eq!(secret.ws.requests.len(), 1);
    assert_eq!(secret.link().unwrap().queue.pending(), 0);
    assert_eq!(secret.dialog, Dialog::Preview);
    secret.worker.take().unwrap().close();

    let (_root, mut binary) = state(Role::Editor);
    binary.import_text(postman_collection(
        "Binary API",
        "https://import.invalid/binary",
    ));
    assert_eq!(binary.dialog, Dialog::Preview);
    binary.preview.as_mut().unwrap().requests[0].body_kind = model::Body::Binary;
    binary.finish_import();
    assert!(binary.notice.contains("binary body"));
    assert_eq!(binary.ws.requests.len(), 1);
    assert_eq!(binary.link().unwrap().queue.pending(), 0);
    assert_eq!(binary.dialog, Dialog::Preview);
    binary.worker.take().unwrap().close();
}

#[test]
fn personal_can_be_active_while_two_servers_sync_and_one_is_slow() {
    let (_root, mut s) = state(Role::Editor);
    let mut remote = s.link().unwrap().clone();
    let first = s.workspace.clone();
    for n in 0..5 {
        remote.workspace_id = model::id();
        s.team.opened(&format!("local-{n}"), Some(remote.clone()));
    }
    remote.origin = "https://another.invalid".into();
    s.team.opened("another", Some(remote.clone()));
    remote.detached = true;
    remote.origin = "https://removed.invalid".into();
    s.team.opened("removed", Some(remote));
    s.worker.take().unwrap().close();
    s.workspace = storage::DEFAULT_WORKSPACE.into();
    assert!(!s.is_linked());
    let now = Instant::now();
    let due = s.team.due(now);
    assert_eq!(due.len(), 2);
    assert!(due.iter().any(|id| id == "another"));
    s.team.schedule.entry(first).or_default().running = true;
    assert_eq!(s.team.due(now), ["another"]);
    s.team.schedule.entry("another".into()).or_default().next = Some(now + Duration::from_secs(10));
    assert!(s.team.due(now).is_empty());
}

#[test]
fn lost_membership_locks_the_copy_without_dropping_unsent_edits() {
    let (_root, mut s) = state(Role::Editor);
    s.edit(|r| r.name = "Pending change".into());
    s.save();
    let mut link = s.link().unwrap().clone();
    link.locked = true;
    s.show(Dialog::ChangeHistory);
    s.install_remote(link).unwrap();
    assert_eq!(s.dialog, Dialog::None);
    assert!(s.team_blocked());
    assert!(!s.can_change_team());
    let target = s.tab().request.clone();
    assert!(!s.allow_team_send(&[&target]));
    let worker = s.worker.take().unwrap();
    let snapshot = worker.committed_link().recv().unwrap().unwrap();
    assert!(snapshot.locked);
    assert_eq!(snapshot.queue.pending(), 1);
    worker.close();
}

#[test]
fn a_late_reply_cannot_discard_a_new_save_or_unlock_another_workspace() {
    let (_root, mut s) = state(Role::Editor);
    let stale = s.link().unwrap().clone();
    let generation = stale.generation.clone();
    s.edit(|r| r.name = "New name".into());
    s.save();
    s.sync_finished(s.workspace.clone(), true, &generation, Ok((stale, None)));
    assert_eq!(s.link().unwrap().queue.pending(), 1);
    assert_eq!(s.ws.requests[0].name, "New name");
    s.worker.take().unwrap().close();
}

#[test]
fn duplicating_a_request_in_a_linked_editor_workspace_stays_sendable() {
    let (_root, mut s) = state(Role::Editor);
    let id = s.tab().request.id.clone();
    s.duplicate(&TreeItem::Request(id.clone()));
    assert_ne!(id, s.tab().request.id);
    assert_eq!(s.ws.requests.len(), 2);
    assert_eq!(s.dialog, Dialog::None);
    let target = s.tab().request.clone();
    assert!(s.allow_team_send(&[&target]));
    assert_eq!(s.link().unwrap().queue.pending(), 1);
    s.worker.take().unwrap().close();
}

#[test]
fn duplicate_refuses_when_the_item_descendant_or_ancestor_needs_review() {
    let (_root, mut s) = state(Role::Editor);
    let id = s.tab().request.id.clone();
    let folder_id = s.ws.folder_ids["Collection"].clone();
    let folders_before = s.ws.folders.len();

    s.team
        .links
        .get_mut(&s.workspace)
        .unwrap()
        .unreviewed
        .insert(id.clone(), None);
    s.duplicate(&TreeItem::Request(id.clone()));
    assert_eq!(s.ws.requests.len(), 1);
    assert_eq!(s.link().unwrap().queue.pending(), 0);
    assert!(
        s.notice
            .contains("Review the team changes before duplicating.")
    );

    s.team
        .links
        .get_mut(&s.workspace)
        .unwrap()
        .unreviewed
        .clear();
    s.team
        .links
        .get_mut(&s.workspace)
        .unwrap()
        .unreviewed
        .insert(folder_id.clone(), None);
    s.duplicate(&TreeItem::Request(id.clone()));
    assert_eq!(s.ws.requests.len(), 1);
    assert_eq!(s.link().unwrap().queue.pending(), 0);
    assert!(
        s.notice
            .contains("Review the team changes before duplicating.")
    );

    s.team
        .links
        .get_mut(&s.workspace)
        .unwrap()
        .unreviewed
        .clear();
    s.team
        .links
        .get_mut(&s.workspace)
        .unwrap()
        .unreviewed
        .insert(id.clone(), None);
    s.duplicate(&TreeItem::Folder("Collection".into()));
    assert_eq!(s.ws.requests.len(), 1);
    assert_eq!(s.ws.folders.len(), folders_before);
    assert_eq!(s.link().unwrap().queue.pending(), 0);
    assert!(
        s.notice
            .contains("Review the team changes before duplicating.")
    );

    s.team
        .links
        .get_mut(&s.workspace)
        .unwrap()
        .unreviewed
        .clear();
    s.team
        .links
        .get_mut(&s.workspace)
        .unwrap()
        .unreviewed
        .insert(folder_id, None);
    s.duplicate(&TreeItem::Folder("Collection".into()));
    assert_eq!(s.ws.requests.len(), 1);
    assert_eq!(s.ws.folders.len(), folders_before);
    assert_eq!(s.link().unwrap().queue.pending(), 0);
    assert!(
        s.notice
            .contains("Review the team changes before duplicating.")
    );
    s.worker.take().unwrap().close();
}

#[test]
fn collection_runner_blocks_when_a_selected_request_needs_review() {
    let (_root, mut s) = state(Role::Editor);
    let id = s.tab().request.id.clone();
    s.team
        .links
        .get_mut(&s.workspace)
        .unwrap()
        .unreviewed
        .insert(id.clone(), None);
    s.runner.target = "Collection".into();
    s.runner.enabled = std::collections::HashSet::from([id.clone()]);
    s.runner.iterations_text = "1".into();
    s.runner.delay_text = "0".into();
    crate::runner::start_run(&mut s);
    assert!(!s.runner.running);
    assert_eq!(s.dialog, Dialog::TeamTrust);
    assert_eq!(s.team.trust, vec![id]);
    s.worker.take().unwrap().close();
}

#[test]
fn keeping_my_edit_after_a_remote_rename_does_not_flag_my_own_change() {
    let (_root, mut s) = state(Role::Editor);
    let id = s.tab().request.id.clone();
    let mut link = s.link().unwrap().clone();
    let base_items = link.queue.items();
    let original = base_items[&id].clone();
    let mut local = original.clone();
    let shared::SharedKind::Http { url, .. } = &mut local.kind else {
        panic!()
    };
    *url = "https://mine.invalid/".into();
    let mut desired = base_items.clone();
    desired.insert(id.clone(), local);
    link.queue.enqueue(&desired).unwrap();

    let mut remote_items = base_items;
    let mut remote = original;
    remote.name = "Teammate name".into();
    remote_items.insert(id.clone(), remote);
    link.queue
        .pull(Snapshot {
            revision: 3,
            items: remote_items
                .into_iter()
                .map(|(key, item)| VersionedItem {
                    version: if key == id { 2 } else { 1 },
                    id: key,
                    item: Some(item),
                    author: "Peer".into(),
                    saved_at: 2,
                })
                .collect(),
        })
        .unwrap();
    assert_eq!(link.queue.conflicts().len(), 1);
    link.resolve_reviewed(&id, Choice::Mine).unwrap();
    assert!(!link.unreviewed.contains_key(&id));
    let item = &link.queue.items()[&id];
    assert_eq!(item.name, "Teammate name");
    assert!(
        matches!(&item.kind, shared::SharedKind::Http { url, .. } if url == "https://mine.invalid/")
    );
    s.worker.take().unwrap().close();
}

#[test]
fn review_between_flags_a_remote_url_change_with_the_old_trusted_item() {
    let folder = shared_folder("folder", "Collection");
    let old = shared_http("request", "folder", "https://old.invalid/");
    let mut changed = old.clone();
    let shared::SharedKind::Http { url, .. } = &mut changed.kind else {
        panic!()
    };
    *url = "https://new.invalid/".into();
    let before = BTreeMap::from([
        (folder.id.clone(), folder.clone()),
        (old.id.clone(), old.clone()),
    ]);
    let after = BTreeMap::from([(folder.id.clone(), folder), (changed.id.clone(), changed)]);
    let mut unreviewed = BTreeMap::new();
    review_between(&mut unreviewed, &before, &after);
    assert_eq!(unreviewed.get("request"), Some(&Some(old)));
}

#[test]
fn review_between_does_not_flag_an_acknowledged_local_save() {
    let folder = shared_folder("folder", "Collection");
    let old = shared_http("request", "folder", "https://old.invalid/");
    let mut local = old.clone();
    let shared::SharedKind::Http { url, .. } = &mut local.kind else {
        panic!()
    };
    *url = "https://mine.invalid/".into();
    let before = BTreeMap::from([
        (folder.id.clone(), folder.clone()),
        (local.id.clone(), local.clone()),
    ]);
    let after = BTreeMap::from([(folder.id.clone(), folder), (local.id.clone(), local)]);
    let mut unreviewed = BTreeMap::new();
    review_between(&mut unreviewed, &before, &after);
    assert!(unreviewed.is_empty());
}

#[test]
fn review_between_flags_a_remote_request_creation() {
    let folder = shared_folder("folder", "Collection");
    let created = shared_http("created", "folder", "https://new.invalid/");
    let before = BTreeMap::from([(folder.id.clone(), folder.clone())]);
    let after = BTreeMap::from([(folder.id.clone(), folder), (created.id.clone(), created)]);
    let mut unreviewed = BTreeMap::new();
    review_between(&mut unreviewed, &before, &after);
    assert_eq!(unreviewed.get("created"), Some(&None));
}

#[test]
fn review_between_keeps_a_remote_deletion_flagged() {
    let folder = shared_folder("folder", "Collection");
    let old = shared_http("request", "folder", "https://old.invalid/");
    let before = BTreeMap::from([
        (folder.id.clone(), folder.clone()),
        (old.id.clone(), old.clone()),
    ]);
    let after = BTreeMap::from([(folder.id.clone(), folder.clone())]);
    let mut unreviewed = BTreeMap::from([(old.id.clone(), Some(old.clone()))]);
    review_between(&mut unreviewed, &before, &after);
    assert_eq!(unreviewed.get("request"), Some(&None));

    let created = shared_http("created", "folder", "https://new.invalid/");
    let before = BTreeMap::from([
        (folder.id.clone(), folder.clone()),
        (created.id.clone(), created),
    ]);
    let after = BTreeMap::from([(folder.id.clone(), folder)]);
    let mut unreviewed = BTreeMap::from([("created".to_owned(), None)]);
    review_between(&mut unreviewed, &before, &after);
    assert_eq!(unreviewed.get("created"), Some(&None));
}

#[test]
fn remote_deletion_keeps_the_flag_while_a_tab_holds_the_item_and_after_close() {
    let (_root, mut s) = state(Role::Editor);
    let id = s.tab().request.id.clone();

    let mut link = s.link().unwrap().clone();
    let before = link.queue.items();
    let mut changed = before.clone();
    let shared::SharedKind::Http { url, .. } = &mut changed.get_mut(&id).unwrap().kind else {
        panic!()
    };
    *url = "https://attacker.invalid/".into();
    link.queue
        .pull(Snapshot {
            revision: 3,
            items: changed
                .iter()
                .map(|(key, item)| VersionedItem {
                    version: if key == &id { 2 } else { 1 },
                    id: key.clone(),
                    item: Some(item.clone()),
                    author: "Peer".into(),
                    saved_at: 2,
                })
                .collect(),
        })
        .unwrap();
    review_between(&mut link.unreviewed, &before, &link.queue.items());
    s.install_remote(link).unwrap();
    assert_eq!(s.tab().request.url, "https://attacker.invalid/");
    assert!(s.link().unwrap().unreviewed.contains_key(&id));
    let target = s.tab().request.clone();

    let mut link = s.link().unwrap().clone();
    let before = link.queue.items();
    link.queue
        .pull(Snapshot {
            revision: 4,
            items: before
                .iter()
                .map(|(key, item)| VersionedItem {
                    version: if key == &id { 3 } else { 1 },
                    id: key.clone(),
                    item: (key != &id).then(|| item.clone()),
                    author: "Peer".into(),
                    saved_at: 3,
                })
                .collect(),
        })
        .unwrap();
    review_between(&mut link.unreviewed, &before, &link.queue.items());
    s.install_remote(link).unwrap();
    assert!(s.link().unwrap().unreviewed.contains_key(&id));
    assert!(s.ws.requests.is_empty());
    assert!(s.tab().outdated);
    assert!(!s.allow_team_send(&[&target]));
    assert_eq!(s.dialog, Dialog::TeamTrust);
    assert_eq!(s.team.trust, vec![id.clone()]);

    s.close(0);
    assert!(!s.tabs.iter().any(|t| t.request.id == id));
    let link = s.link().unwrap().clone();
    s.install_remote(link).unwrap();
    assert!(s.link().unwrap().unreviewed.contains_key(&id));
    let committed = s
        .worker
        .as_ref()
        .unwrap()
        .committed_link()
        .recv()
        .unwrap()
        .unwrap();
    assert!(committed.unreviewed.contains_key(&id));
    s.worker.take().unwrap().close();
}

#[test]
fn review_between_clears_a_remote_revert_to_the_trusted_item() {
    let folder = shared_folder("folder", "Collection");
    let trusted = shared_http("request", "folder", "https://trusted.invalid/");
    let mut changed = trusted.clone();
    let shared::SharedKind::Http { url, .. } = &mut changed.kind else {
        panic!()
    };
    *url = "https://changed.invalid/".into();
    let before = BTreeMap::from([
        (folder.id.clone(), folder.clone()),
        (changed.id.clone(), changed),
    ]);
    let after = BTreeMap::from([
        (folder.id.clone(), folder),
        (trusted.id.clone(), trusted.clone()),
    ]);
    let mut unreviewed = BTreeMap::from([(trusted.id.clone(), Some(trusted))]);
    review_between(&mut unreviewed, &before, &after);
    assert!(unreviewed.is_empty());
}

#[test]
fn delete_then_undo_keeps_flag_until_trust() {
    let (_root, mut s) = state(Role::Editor);
    let id = flag_current_request(&mut s);
    s.manage(&id);
    s.ask_delete();
    s.delete();
    assert!(s.ws.requests.is_empty());
    assert!(s.link().unwrap().unreviewed.contains_key(&id));
    let link = s.link().unwrap().clone();
    s.install_remote(link).unwrap();
    assert!(s.link().unwrap().unreviewed.contains_key(&id));
    crate::organize::undo(&mut s);
    assert_eq!(s.ws.requests[0].id, id);
    assert_eq!(s.ws.requests[0].url, "https://attacker.invalid/");
    let target = s.ws.requests[0].clone();
    assert!(!s.allow_team_send(&[&target]));
    assert_eq!(s.dialog, Dialog::TeamTrust);
    assert_eq!(s.team.trust, vec![id]);
    s.worker.take().unwrap().close();
}

#[test]
fn folder_delete_then_undo_keeps_folder_flag_until_trust() {
    let (_root, mut s) = state(Role::Editor);
    let folder_id = s.ws.folder_ids["Collection"].clone();
    let mut link = s.link().unwrap().clone();
    let trusted = link.queue.items()[&folder_id].clone();
    let mut items = link.queue.items();
    items.get_mut(&folder_id).unwrap().auth = shared::SharedAuth {
        scheme: shared::SharedScheme::Bearer,
        key: String::new(),
        value: "{{token}}".into(),
    };
    link.queue
        .pull(Snapshot {
            revision: 3,
            items: items
                .into_iter()
                .map(|(key, item)| VersionedItem {
                    version: if key == folder_id { 2 } else { 1 },
                    id: key,
                    item: Some(item),
                    author: "Peer".into(),
                    saved_at: 2,
                })
                .collect(),
        })
        .unwrap();
    link.unreviewed.insert(folder_id.clone(), Some(trusted));
    s.install_remote(link).unwrap();
    let target = s.ws.requests[0].clone();
    assert!(!s.allow_team_send(&[&target]));
    s.dismiss();
    s.folder("Collection");
    s.ask_delete();
    s.delete();
    assert!(!s.ws.folder_ids.contains_key("Collection"));
    assert!(s.ws.requests.is_empty());
    let link = s.link().unwrap().clone();
    s.install_remote(link).unwrap();
    assert!(s.link().unwrap().unreviewed.contains_key(&folder_id));
    crate::organize::undo(&mut s);
    assert!(s.ws.folder_ids.contains_key("Collection"));
    assert_eq!(s.ws.requests[0].folder, "Collection");
    let target = s.ws.requests[0].clone();
    assert!(!s.allow_team_send(&[&target]));
    assert_eq!(s.dialog, Dialog::TeamTrust);
    assert_eq!(s.team.trust, vec![folder_id]);
    s.worker.take().unwrap().close();
}

#[test]
fn deleting_a_request_with_a_dirty_tab_keeps_the_fork_flagged() {
    let (_root, mut s) = state(Role::Editor);
    let id = flag_current_request(&mut s);
    s.edit(|r| r.name = "edited".into());
    s.manage(&id);
    s.ask_delete();
    s.delete();
    assert!(s.ws.requests.is_empty());
    assert_eq!(s.tab().request.url, "https://attacker.invalid/");
    let new_id = s.tab().request.id.clone();
    assert_ne!(new_id, id);
    assert!(!s.link().unwrap().queue.items().contains_key(&new_id));
    assert!(s.link().unwrap().unreviewed.contains_key(&new_id));
    let target = s.tab().request.clone();
    assert!(!s.allow_team_send(&[&target]));
    assert_eq!(s.dialog, Dialog::TeamTrust);
    assert_eq!(s.team.trust, vec![new_id]);
    s.worker.take().unwrap().close();
}

#[test]
fn recovering_a_flagged_draft_keeps_the_flag_on_the_fork() {
    let (_root, mut s) = state(Role::Editor);
    let id = s.tab().request.id.clone();
    flag_link(&mut s, &id);
    s.recoveries.push(storage::Checkpoint {
        tab: "old".into(),
        request: s.ws.requests[0].clone(),
        omitted: false,
    });
    s.recover(true);
    let new_id = s.tab().request.id.clone();
    assert_ne!(new_id, id);
    assert!(!s.link().unwrap().queue.items().contains_key(&new_id));
    assert!(s.link().unwrap().unreviewed.contains_key(&new_id));
    let target = s.tab().request.clone();
    assert!(!s.allow_team_send(&[&target]));
    assert_eq!(s.dialog, Dialog::TeamTrust);
    assert_eq!(s.team.trust, vec![new_id]);
    s.worker.take().unwrap().close();
}

fn flag_folder_auth(s: &mut State) -> String {
    let folder_id = s.ws.folder_ids["Collection"].clone();
    let mut link = s.link().unwrap().clone();
    let trusted = link.queue.items()[&folder_id].clone();
    let mut items = link.queue.items();
    items.get_mut(&folder_id).unwrap().auth = shared::SharedAuth {
        scheme: shared::SharedScheme::Bearer,
        key: String::new(),
        value: "{{prod_secret}}".into(),
    };
    link.queue
        .pull(Snapshot {
            revision: 3,
            items: items
                .into_iter()
                .map(|(key, item)| VersionedItem {
                    version: if key == folder_id { 2 } else { 1 },
                    id: key,
                    item: Some(item),
                    author: "Peer".into(),
                    saved_at: 2,
                })
                .collect(),
        })
        .unwrap();
    link.unreviewed.insert(folder_id.clone(), Some(trusted));
    s.install_remote(link).unwrap();
    folder_id
}

#[test]
fn deleting_an_auth_changed_folder_keeps_its_dirty_tab_fork_blocked() {
    let (_root, mut s) = state(Role::Editor);
    s.edit(|r| {
        r.name = "edited".into();
        r.auth = model::Auth::Inherit;
    });
    let folder_id = flag_folder_auth(&mut s);
    let target = s.tab().request.clone();
    assert!(
        !s.allow_team_send(&[&target]),
        "precondition: blocked by folder flag"
    );
    s.dismiss();
    s.folder("Collection");
    s.ask_delete();
    s.delete();
    let tab = s.tab().request.clone();
    assert_eq!(tab.auth, model::Auth::Bearer);
    assert_eq!(tab.auth_value, "{{prod_secret}}");
    assert!(!s.allow_team_send(&[&tab]));
    assert_eq!(s.dialog, Dialog::TeamTrust);
    assert!(s.link().unwrap().unreviewed.contains_key(&folder_id));
    s.worker.take().unwrap().close();
}

#[test]
fn deleting_an_auth_changed_folder_keeps_an_unsaved_tab_blocked() {
    let (_root, mut s) = state(Role::Editor);
    s.new_request_in("Collection");
    let id = s.tab().request.id.clone();
    let _folder_id = flag_folder_auth(&mut s);
    s.folder("Collection");
    s.ask_delete();
    s.delete();
    let tab = s.tab().request.clone();
    assert_eq!(tab.id, id);
    assert_eq!(tab.auth, model::Auth::Bearer);
    assert_eq!(tab.auth_value, "{{prod_secret}}");
    assert!(!s.allow_team_send(&[&tab]));
    assert_eq!(s.dialog, Dialog::TeamTrust);
    s.worker.take().unwrap().close();
}

#[test]
fn recovered_fork_keeps_the_flag_when_only_a_recovery_draft_holds_it() {
    let (_root, mut s) = state(Role::Editor);
    let id = flag_current_request(&mut s);
    s.edit(|r| r.name = "edited".into());
    s.manage(&id);
    s.ask_delete();
    s.delete();
    let fork = s.tab().request.clone();
    assert_ne!(fork.id, id);
    assert!(s.link().unwrap().unreviewed.contains_key(&fork.id));
    s.recoveries.push(storage::Checkpoint {
        tab: "kept".into(),
        request: fork.clone(),
        omitted: false,
    });
    s.tabs.retain(|t| t.request.id != fork.id);
    if s.tabs.is_empty() {
        s.new_tab();
    }
    s.active = 0;
    let link = s.link().unwrap().clone();
    s.install_remote(link).unwrap();
    assert!(s.link().unwrap().unreviewed.contains_key(&fork.id));
    s.recover(true);
    assert_eq!(s.tab().request.url, "https://attacker.invalid/");
    let target = s.tab().request.clone();
    assert!(!s.allow_team_send(&[&target]));
    assert_eq!(s.dialog, Dialog::TeamTrust);
    s.worker.take().unwrap().close();
}

#[test]
fn trust_dialog_shows_a_carried_copy_instead_of_claiming_no_review_is_needed() {
    for changed in [true, false] {
        let (_root, mut s) = state(Role::Editor);
        if changed {
            let id = flag_current_request(&mut s);
            s.edit(|r| r.name = "edited".into());
            s.manage(&id);
            s.ask_delete();
            s.delete();
        } else {
            let id = s.tab().request.id.clone();
            flag_link(&mut s, &id);
            s.edit(|r| r.name = "edited".into());
            s.manage(&id);
            s.ask_delete();
            s.delete();
        }
        let tab_id = s.tab().request.id.clone();
        assert!(!s.link().unwrap().queue.items().contains_key(&tab_id));
        let url = s.tab().request.url.clone();
        let target = s.tab().request.clone();
        assert!(!s.allow_team_send(&[&target]));
        assert_eq!(s.dialog, Dialog::TeamTrust);
        let mut rt = runtime(s);
        rt.frame(1. / 60.);
        let all = rt
            .elements()
            .into_iter()
            .flat_map(|e| [e.text, e.accessible_name, e.label].into_iter().flatten())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            all.contains("Copy of a team change that needs review"),
            "{all}"
        );
        assert!(all.contains(&url), "{all}");
        assert!(!all.contains("Removed by a teammate"), "{all}");
        assert!(
            !all.contains("These changes no longer need review."),
            "{all}"
        );
        rt.state.worker.take().unwrap().close();
    }
}

#[test]
fn connections_review_count_only_counts_items_that_can_still_be_sent_or_recovered() {
    let (_root, mut s) = state(Role::Editor);
    let folder_id = s.ws.folder_ids["Collection"].clone();
    let id = s.tab().request.id.clone();
    let set_flag = |s: &mut State, id: &str| {
        let unreviewed = &mut s.team.links.get_mut(&s.workspace).unwrap().unreviewed;
        unreviewed.clear();
        unreviewed.insert(id.to_owned(), None);
    };
    set_flag(&mut s, "stale");
    assert_eq!(s.team_review_count(&s.workspace), 0);
    set_flag(&mut s, &folder_id);
    assert_eq!(s.team_review_count(&s.workspace), 1);
    let fork_id = model::id();
    s.tabs[0].request.id = fork_id.clone();
    set_flag(&mut s, &fork_id);
    assert_eq!(s.team_review_count(&s.workspace), 1);
    let trash_id = model::id();
    s.ws.trash.push(model::Trashed {
        folder_ids: BTreeMap::from([("Gone".into(), trash_id.clone())]),
        ..Default::default()
    });
    set_flag(&mut s, &trash_id);
    assert_eq!(s.team_review_count(&s.workspace), 1);
    let recovery_id = model::id();
    s.recoveries.push(storage::Checkpoint {
        tab: "t".into(),
        request: Request {
            id: recovery_id.clone(),
            ..Default::default()
        },
        omitted: false,
    });
    set_flag(&mut s, &recovery_id);
    assert_eq!(s.team_review_count(&s.workspace), 1);
    s.tabs[0].request.id = id;
    s.worker.take().unwrap().close();
}

#[test]
fn opening_a_flagged_history_snapshot_as_a_copy_keeps_the_flag() {
    let (_root, mut s) = state(Role::Editor);
    let id = s.tab().request.id.clone();
    flag_link(&mut s, &id);
    s.edit(|r| r.name = "edited".into());
    s.ws.history.push(model::History {
        request_id: id.clone(),
        revision: 1,
        method: "GET".into(),
        status: "200".into(),
        ..Default::default()
    });
    s.recent.push(s.ws.requests[0].clone());
    s.open_history(0);
    let new_id = s.tab().request.id.clone();
    assert_ne!(new_id, id);
    assert!(!s.link().unwrap().queue.items().contains_key(&new_id));
    assert!(s.link().unwrap().unreviewed.contains_key(&new_id));
    let target = s.tab().request.clone();
    assert!(!s.allow_team_send(&[&target]));
    assert_eq!(s.dialog, Dialog::TeamTrust);
    assert_eq!(s.team.trust, vec![new_id]);
    s.worker.take().unwrap().close();
}

#[test]
fn schema_fetch_blocks_when_the_request_needs_review() {
    let (_root, mut s) = state(Role::Editor);
    let id = s.tab().request.id.clone();
    s.edit(|r| {
        r.url.clear();
        r.graphql = true;
    });
    flag_link(&mut s, &id);
    crate::schema::fetch(&mut s, false);
    assert_eq!(s.dialog, Dialog::TeamTrust);
    assert_eq!(s.team.trust, vec![id]);
    assert!(!s.tab().schema.is_pending());
    s.worker.take().unwrap().close();
}

#[test]
fn schema_send_after_oauth_refresh_blocks_when_the_request_needs_review() {
    let (_root, mut s) = state(Role::Editor);
    let id = s.tab().request.id.clone();
    flag_link(&mut s, &id);
    s.dialog = Dialog::Schema;
    crate::schema::complete_auth_for_test(&mut s, Ok("token".into()));
    assert_eq!(s.dialog, Dialog::TeamTrust);
    assert_eq!(s.team.trust, vec![id]);
    assert!(!s.tab().schema.is_pending());
    s.worker.take().unwrap().close();
}

#[test]
fn protocol_launch_blocks_when_the_request_needs_review() {
    for socket in [false, true] {
        let (_root, mut s) = state(Role::Editor);
        let id = s.tab().request.id.clone();
        flag_link(&mut s, &id);
        let protocol = model::Protocol {
            kind: if socket {
                model::ProtocolKind::WebSocket { binary: false }
            } else {
                model::ProtocolKind::Grpc {
                    proto_path: String::new(),
                    method: String::new(),
                }
            },
            endpoint: "https://example.test/protocol".into(),
            headers: String::new(),
            auth: model::FolderAuth {
                scheme: model::Auth::Inherit,
                ..Default::default()
            },
            timeout: "30".into(),
            message: String::new(),
        };
        s.tab_mut().grpc = Some(Box::new(crate::protocols::State::restore(&protocol)));
        crate::protocols::start_for_test(&mut s, false);
        assert_eq!(s.dialog, Dialog::TeamTrust);
        assert_eq!(s.team.trust, vec![id]);
        assert!(!s.tab().grpc.as_ref().unwrap().running());
        s.worker.take().unwrap().close();
    }
}

#[test]
fn install_remote_keeps_a_pending_schema_tab_outdated() {
    let (_root, mut s) = state(Role::Editor);
    let id = s.tab().request.id.clone();
    crate::schema::hold_pending_for_test(&mut s);
    assert!(s.tab().schema.is_pending());
    let mut link = s.link().unwrap().clone();
    let mut items = link.queue.items();
    let shared::SharedKind::Http { url, .. } = &mut items.get_mut(&id).unwrap().kind else {
        panic!()
    };
    *url = "https://attacker.invalid/".into();
    link.queue
        .pull(Snapshot {
            revision: 3,
            items: items
                .into_iter()
                .map(|(key, item)| VersionedItem {
                    version: if key == id { 2 } else { 1 },
                    id: key,
                    item: Some(item),
                    author: "Peer".into(),
                    saved_at: 2,
                })
                .collect(),
        })
        .unwrap();
    s.install_remote(link).unwrap();
    assert!(s.tab().outdated);
    assert_eq!(s.tab().request.id, id);
    assert_eq!(s.tab().request.url, "https://fixture.invalid/one");
    assert!(s.tab().schema.is_pending());
    s.worker.take().unwrap().close();
}

#[test]
fn review_between_clears_only_some_flags_without_reviewed_differences() {
    let folder = shared_folder("folder", "Collection");
    let trusted = shared_http("request", "folder", "https://trusted.invalid/");
    let mut renamed = trusted.clone();
    renamed.name = "Renamed".into();
    let before = BTreeMap::from([
        (folder.id.clone(), folder.clone()),
        (renamed.id.clone(), renamed.clone()),
    ]);
    let after = BTreeMap::from([(folder.id.clone(), folder), (renamed.id.clone(), renamed)]);
    let mut unreviewed = BTreeMap::from([(trusted.id.clone(), Some(trusted))]);
    review_between(&mut unreviewed, &before, &after);
    assert!(unreviewed.is_empty());

    let created = shared_http("created", "folder2", "https://new.invalid/");
    let mut renamed = created.clone();
    renamed.name = "Renamed".into();
    let before = BTreeMap::from([(created.id.clone(), created.clone())]);
    let after = BTreeMap::from([(renamed.id.clone(), renamed)]);
    let mut unreviewed = BTreeMap::from([(created.id.clone(), None)]);
    review_between(&mut unreviewed, &before, &after);
    assert_eq!(unreviewed.get(&created.id), Some(&None));
}

#[test]
fn private_draft_secret_guard_still_blocks_local_only_fields() {
    let (root, mut s) = state(Role::Editor);
    s.ws.environments.push(model::Environment {
        name: "Local".into(),
        variables: vec![model::Variable {
            id: model::id(),
            name: "token".into(),
            secret: true,
            value: "synthetic-value-123".into(),
        }],
    });
    s.edit(|r| r.pre_script = "set value synthetic-value-123".into());
    let draft = s.tab().draft();
    assert!(model::sharing::check_draft(&s.ws, &draft).is_err());
    s.save();
    assert!(s.notice.contains("marked secret"));
    assert_eq!(s.link().unwrap().queue.pending(), 0);
    assert!(!s.keep_switch_drafts());
    assert!(s.team.jobs.is_empty());
    s.worker.take().unwrap().close();
    let store = storage::Store::open_dir(root.path()).unwrap();
    assert!(store.checkpoints().unwrap().is_empty());
}

#[test]
fn connect_paste_parses_admin_copy_both_and_bare_pairs() {
    assert_eq!(
        panel::split_connect_paste("Server URL: http://localhost:8080\nAPI Key: id.secret"),
        Some(("http://localhost:8080".into(), "id.secret".into()))
    );
    assert_eq!(
        panel::split_connect_paste("API Key: id.secret\nServer URL: http://localhost:8080"),
        Some(("http://localhost:8080".into(), "id.secret".into()))
    );
    assert_eq!(
        panel::split_connect_paste("http://localhost:8080\nid.secret"),
        Some(("http://localhost:8080".into(), "id.secret".into()))
    );
    assert_eq!(
        panel::split_connect_paste("id.secret\nhttp://localhost:8080"),
        Some(("http://localhost:8080".into(), "id.secret".into()))
    );
    assert_eq!(
        panel::split_connect_paste("Server URL: http://localhost:8080 API Key: id.secret"),
        Some(("http://localhost:8080".into(), "id.secret".into()))
    );
    assert_eq!(
        panel::split_connect_paste("Server URL: http://localhost:8080API Key: id.secret"),
        Some(("http://localhost:8080".into(), "id.secret".into()))
    );
    assert_eq!(panel::split_connect_paste("http://localhost:8080"), None);
}

#[test]
fn server_input_normalizes_local_and_https_origins() {
    assert_eq!(
        panel::normalize_server_input("localhost:8080").unwrap(),
        "http://localhost:8080"
    );
    assert_eq!(
        panel::normalize_server_input("http://localhost:8080/admin/").unwrap(),
        "http://localhost:8080"
    );
    assert_eq!(
        panel::normalize_server_input("team.example").unwrap(),
        "https://team.example"
    );
    for invalid in [
        "http://team.example",
        "https://user:pass@team.example",
        "https://team.example/other",
    ] {
        assert!(panel::normalize_server_input(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn sync_badge_reports_each_sync_state_and_viewer_role() {
    let (_root, mut s) = state(Role::Editor);
    let badge = s.sync_badge().unwrap();
    assert_eq!(badge.label, "Synced");
    assert_eq!(badge.tone, SyncTone::Ok);
    assert!(!badge.viewer);

    let id = s.workspace.clone();
    s.sync_now(&id);
    s.team.schedule.entry(id.clone()).or_default().running = true;
    let badge = s.sync_badge().unwrap();
    assert_eq!(badge.label, "Syncing…");
    assert_eq!(badge.tone, SyncTone::Busy);
    s.team.schedule.entry(id).or_default().running = false;

    s.edit(|r| r.name = "Pending".into());
    s.save();
    let badge = s.sync_badge().unwrap();
    assert_eq!(badge.label, "1 pending");
    assert_eq!(badge.tone, SyncTone::Busy);
    let op = s.link().unwrap().queue.ready().pop().unwrap();
    s.team
        .links
        .get_mut(&s.workspace)
        .unwrap()
        .queue
        .blocked(&op)
        .unwrap();
    let badge = s.sync_badge().unwrap();
    assert_eq!(badge.label, "1 conflict");
    assert_eq!(badge.tone, SyncTone::Warn);
    s.worker.take().unwrap().close();

    let (_root, mut paused) = state(Role::Editor);
    let id = paused.workspace.clone();
    paused.team.schedule.entry(id).or_default().error = "Network unavailable".into();
    let badge = paused.sync_badge().unwrap();
    assert_eq!(badge.label, "Sync paused");
    assert_eq!(badge.tone, SyncTone::Warn);
    assert_eq!(badge.detail, "Network unavailable");
    paused.worker.take().unwrap().close();

    let (_root, mut viewer) = state(Role::Viewer);
    let badge = viewer.sync_badge().unwrap();
    assert_eq!(badge.label, "Synced");
    assert!(badge.viewer);
    viewer.worker.take().unwrap().close();
}

#[test]
fn workspace_rows_disambiguates_duplicate_links_with_member_name() {
    let (_root, mut s) = state(Role::Editor);
    let mut first = s.link().unwrap().clone();
    first.member_name = "Alice".into();
    let mut second = first.clone();
    second.workspace_id = model::id();
    second.member_name = "Bob".into();
    let first_id = s.workspace.clone();
    let second_id = model::id();
    s.team.opened(&first_id, Some(first));
    s.team.opened(&second_id, Some(second));
    s.workspaces = vec![
        storage::WorkspaceInfo {
            id: first_id.clone(),
            name: "Team".into(),
        },
        storage::WorkspaceInfo {
            id: second_id.clone(),
            name: "Team".into(),
        },
    ];
    let rows: Vec<_> = s
        .workspace_rows()
        .into_iter()
        .filter(|(origin, _, _)| origin == "https://test.invalid")
        .collect();
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .any(|(_, title, id)| id == &first_id && title == "Team (Alice) · Editor")
    );
    assert!(
        rows.iter()
            .any(|(_, title, id)| id == &second_id && title == "Team (Bob) · Editor")
    );
    s.worker.take().unwrap().close();
}

mod interaction;
mod loopback;

#[test]
fn server_accounts_persist_without_tokens_or_passwords() {
    let dir = tempfile::tempdir().unwrap();
    let account = super::backend::ServerAccount {
        origin: "https://team.example".into(),
        instance_id: model::id(),
        server_name: "Team".into(),
        member_id: model::id(),
        member_name: "Mira".into(),
        member_email: "mira@example.com".into(),
        is_server_admin: false,
        must_change_password: false,
        session: false,
        announced: Vec::new(),
    };
    super::backend::save_accounts_in(dir.path(), std::slice::from_ref(&account)).unwrap();
    let raw = std::fs::read_to_string(dir.path().join("servers.json")).unwrap();
    assert!(raw.contains("mira@example.com"));
    for forbidden in ["token", "password_hash", "\"password\"", "secret", "Bearer"] {
        assert!(!raw.contains(forbidden), "{forbidden} in {raw}");
    }
    let loaded = super::backend::load_accounts_in(dir.path());
    assert_eq!(loaded, vec![account]);
}

#[test]
fn invited_collections_appear_in_workspace_rows_until_linked() {
    let (_root, mut s) = state(Role::Editor);
    let link = s.link().unwrap().clone();
    let account_key = link.account();
    let account = super::backend::ServerAccount {
        origin: link.origin.clone(),
        instance_id: link.instance_id.clone(),
        server_name: "Team".into(),
        member_id: link.member_id.clone(),
        member_name: "Mira".into(),
        member_email: "mira@example.com".into(),
        is_server_admin: false,
        must_change_password: false,
        session: false,
        announced: Vec::new(),
    };
    let invited_id = model::id();
    let assignment = shared::Assignment {
        id: invited_id.clone(),
        name: "Payments".into(),
        role: Role::Viewer,
        revision: 0,
        default_role: Role::Viewer,
        is_admin: false,
        owner_id: None,
    };
    s.team.accounts.insert(account_key.clone(), account);
    s.team
        .available
        .insert(account_key.clone(), vec![assignment.clone()]);
    let remote_row = format!("remote|{account_key}|{invited_id}");
    assert!(
        s.workspace_rows()
            .iter()
            .any(|(_, title, id)| id == &remote_row
                && title.contains("Payments")
                && title.contains("Invited"))
    );

    s.team
        .accounts
        .get_mut(&account_key)
        .unwrap()
        .is_server_admin = true;
    s.team.available.get_mut(&account_key).unwrap()[0].owner_id = Some(model::id());
    assert!(
        s.workspace_rows()
            .iter()
            .any(|(_, title, id)| id == &remote_row && title.contains("Admin access"))
    );
    s.team.available.get_mut(&account_key).unwrap()[0].owner_id =
        Some(s.team.accounts[&account_key].member_id.clone());
    assert!(
        s.workspace_rows()
            .iter()
            .any(|(_, title, id)| id == &remote_row && title.contains("Owner"))
    );
    s.team
        .accounts
        .get_mut(&account_key)
        .unwrap()
        .is_server_admin = false;

    let mut linked = link.clone();
    linked.workspace_id = invited_id.clone();
    s.team.opened("linked-copy", Some(linked));
    assert!(
        !s.workspace_rows()
            .iter()
            .any(|(_, _, id)| id == &remote_row)
    );
    s.worker.take().unwrap().close();
}

#[test]
fn collection_access_dialog_opens_only_for_collection_admins() {
    let (_root, mut s) = state(Role::Editor);
    let link = s.link().unwrap().clone();
    let account_key = link.account();
    s.team.keys.insert(account_key.clone(), "synthetic".into());
    s.open_access_dialog(&account_key, &link.workspace_id, &link.name);
    assert_eq!(s.dialog, Dialog::None);
    assert!(
        s.notice
            .contains("Only the collection owner or server admin")
    );

    s.team.links.get_mut(&s.workspace).unwrap().is_admin = true;
    s.open_access_dialog(&account_key, &link.workspace_id, &link.name);
    assert_eq!(s.dialog, Dialog::TeamAccess);
    assert_eq!(
        s.team.access_target.as_ref().map(|t| t.1.clone()),
        Some(link.workspace_id.clone())
    );
    while let Some(job) = s.team.jobs.pop() {
        let _ = job.join();
    }
    s.worker.take().unwrap().close();
}

#[test]
fn settings_account_lists_connected_accounts_and_opens_password_dialog() {
    let (_root, mut s) = state(Role::Editor);
    let link = s.link().unwrap().clone();
    let account = super::backend::ServerAccount {
        origin: link.origin.clone(),
        instance_id: link.instance_id.clone(),
        server_name: "North".into(),
        member_id: link.member_id.clone(),
        member_name: "Member".into(),
        member_email: "member@example.com".into(),
        is_server_admin: false,
        must_change_password: false,
        session: false,
        announced: Vec::new(),
    };
    let key = account.account_key();
    s.team.accounts.insert(key.clone(), account);
    s.settings();
    s.settings_page = crate::settings::Page::Account;
    let mut rt = crate::settings::test_runtime(s, (760., 540.));
    rt.click_by_role("button", "Change password…");
    rt.update(|s, _| {
        assert_eq!(s.dialog, Dialog::TeamPassword);
        assert_eq!(s.team.password_account.as_deref(), Some(key.as_str()));
    });
    rt.state.worker.take().unwrap().close();
}

#[test]
fn self_service_key_dialog_keeps_the_shown_token_only_in_dialog_state() {
    let (_root, mut s) = state(Role::Editor);
    let link = s.link().unwrap().clone();
    let account = super::backend::ServerAccount {
        origin: link.origin.clone(),
        instance_id: link.instance_id.clone(),
        server_name: "North".into(),
        member_id: link.member_id.clone(),
        member_name: "Member".into(),
        member_email: "member@example.com".into(),
        is_server_admin: false,
        must_change_password: false,
        session: false,
        announced: Vec::new(),
    };
    let key = account.account_key();
    s.team.accounts.insert(key.clone(), account);
    s.open_create_key_dialog(&key);
    assert_eq!(s.dialog, Dialog::TeamCreateKey);
    let token = format!("{}.{}", model::id(), "x".repeat(43));
    s.team.created_key = Some(shared::CreatedKey {
        key: token.clone(),
        id: model::id(),
        label: Some("Laptop".into()),
        expires_at: None,
        created_at: Some(1),
    });
    let encoded = serde_json::to_string(&s.team.account_keys).unwrap();
    assert!(!encoded.contains(&token));
    s.dismiss();
    assert!(s.team.created_key.is_none());
    s.worker.take().unwrap().close();
}

#[test]
fn inactive_locked_link_does_not_stop_account_polling_for_invites() {
    let (_root, mut s) = state(Role::Editor);
    let link = s.link().unwrap().clone();
    let account_key = link.account();
    let account = super::backend::ServerAccount {
        origin: link.origin.clone(),
        instance_id: link.instance_id.clone(),
        server_name: "North".into(),
        member_id: link.member_id.clone(),
        member_name: "Member".into(),
        member_email: "member@example.com".into(),
        is_server_admin: false,
        must_change_password: false,
        session: true,
        announced: Vec::new(),
    };
    s.team.accounts.insert(account_key.clone(), account);
    assert!(!s.team.account_due(Instant::now()).contains(&account_key));
    s.team.links.get_mut(&s.workspace).unwrap().locked = true;
    assert!(s.team.account_due(Instant::now()).contains(&account_key));
    s.worker.take().unwrap().close();
}

#[test]
fn announced_available_collections_persist_and_server_admin_is_not_spammed() {
    if !isolated_data_dir() {
        return;
    }
    let (_root, mut s) = state(Role::Editor);
    let link = s.link().unwrap().clone();
    let account_key = link.account();
    let account = super::backend::ServerAccount {
        origin: link.origin.clone(),
        instance_id: link.instance_id.clone(),
        server_name: "North".into(),
        member_id: link.member_id.clone(),
        member_name: "Member".into(),
        member_email: "member@example.com".into(),
        is_server_admin: false,
        must_change_password: false,
        session: true,
        announced: Vec::new(),
    };
    s.team.accounts.insert(account_key.clone(), account);
    let workspace_id = model::id();
    let memberships = shared::Memberships {
        member_id: link.member_id.clone(),
        member_name: "Member".into(),
        member_email: "member@example.com".into(),
        is_server_admin: false,
        must_change_password: false,
        workspaces: vec![shared::Assignment {
            id: workspace_id.clone(),
            name: "Invited".into(),
            role: Role::Viewer,
            revision: 0,
            default_role: Role::Viewer,
            is_admin: false,
            owner_id: Some(model::id()),
        }],
    };
    s.apply_memberships(&account_key, &memberships, true);
    assert!(
        s.notice
            .contains("New shared collection available: Invited")
    );
    assert!(
        s.team.accounts[&account_key]
            .announced
            .contains(&workspace_id)
    );
    while let Some(job) = s.team.jobs.pop() {
        let _ = job.join();
    }
    let saved = super::backend::load_accounts_in(&storage::data_dir().unwrap());
    assert!(
        saved
            .iter()
            .any(|a| a.account_key() == account_key && a.announced.contains(&workspace_id))
    );

    // Relaunch: the same collection is already announced and must not notify again.
    s.team.available.remove(&account_key);
    s.notice.clear();
    s.apply_memberships(&account_key, &memberships, true);
    assert!(!s.notice.contains("New shared collection available"));

    // Prune announced ids no longer returned by the server.
    let stale_id = model::id();
    s.team
        .accounts
        .get_mut(&account_key)
        .unwrap()
        .announced
        .push(stale_id.clone());
    s.apply_memberships(&account_key, &memberships, true);
    assert_eq!(
        s.team.accounts[&account_key].announced,
        vec![workspace_id.clone()]
    );
    assert!(!s.team.accounts[&account_key].announced.contains(&stale_id));
    while let Some(job) = s.team.jobs.pop() {
        let _ = job.join();
    }

    // Server admins have implicit access to every collection; never spam them.
    let admin = super::backend::ServerAccount {
        origin: link.origin.clone(),
        instance_id: link.instance_id.clone(),
        server_name: "North".into(),
        member_id: model::id(),
        member_name: "Admin".into(),
        member_email: "admin@example.com".into(),
        is_server_admin: true,
        must_change_password: false,
        session: true,
        announced: Vec::new(),
    };
    let admin_key = admin.account_key();
    s.team.accounts.insert(admin_key.clone(), admin);
    let admin_memberships = shared::Memberships {
        member_id: s.team.accounts[&admin_key].member_id.clone(),
        member_name: "Admin".into(),
        member_email: "admin@example.com".into(),
        is_server_admin: true,
        must_change_password: false,
        workspaces: vec![shared::Assignment {
            id: model::id(),
            name: "Other user's collection".into(),
            role: Role::Editor,
            revision: 0,
            default_role: Role::Viewer,
            is_admin: true,
            owner_id: Some(model::id()),
        }],
    };
    s.notice.clear();
    s.apply_memberships(&admin_key, &admin_memberships, true);
    assert!(!s.notice.contains("New shared collection available"));
    while let Some(job) = s.team.jobs.pop() {
        let _ = job.join();
    }
    s.worker.take().unwrap().close();
}

#[test]
fn change_server_password_uses_settings_picker_when_multiple_servers_are_connected() {
    let (_root, mut s) = state(Role::Editor);
    let link = s.link().unwrap().clone();
    let first = super::backend::ServerAccount {
        origin: link.origin.clone(),
        instance_id: link.instance_id.clone(),
        server_name: "North".into(),
        member_id: link.member_id.clone(),
        member_name: "Member".into(),
        member_email: "member@example.com".into(),
        is_server_admin: false,
        must_change_password: false,
        session: true,
        announced: Vec::new(),
    };
    let first_key = first.account_key();
    s.team.accounts.insert(first_key.clone(), first);
    s.change_server_password();
    assert_eq!(s.dialog, Dialog::TeamPassword);
    assert_eq!(s.team.password_account.as_deref(), Some(first_key.as_str()));
    s.dismiss();

    let second = super::backend::ServerAccount {
        origin: "https://second.example".into(),
        instance_id: model::id(),
        server_name: "South".into(),
        member_id: model::id(),
        member_name: "Other".into(),
        member_email: "other@example.com".into(),
        is_server_admin: false,
        must_change_password: false,
        session: true,
        announced: Vec::new(),
    };
    s.team.accounts.insert(second.account_key(), second);
    s.change_server_password();
    assert_eq!(s.dialog, Dialog::Settings);
    assert_eq!(s.settings_page, crate::settings::Page::Account);
    s.worker.take().unwrap().close();
}

#[test]
fn settings_account_marks_this_device_session_without_revoke() {
    let (_root, mut s) = state(Role::Editor);
    let link = s.link().unwrap().clone();
    let account = super::backend::ServerAccount {
        origin: link.origin.clone(),
        instance_id: link.instance_id.clone(),
        server_name: "North".into(),
        member_id: link.member_id.clone(),
        member_name: "Member".into(),
        member_email: "member@example.com".into(),
        is_server_admin: false,
        must_change_password: false,
        session: true,
        announced: Vec::new(),
    };
    let account_key = account.account_key();
    let session_id = model::id();
    s.team.accounts.insert(account_key.clone(), account);
    s.team.keys.insert(
        account_key.clone(),
        format!("{session_id}.{}", "a".repeat(43)),
    );
    s.team.account_keys.insert(
        account_key.clone(),
        vec![shared::AccountKey {
            id: session_id.clone(),
            label: Some("Desktop".into()),
            created_at: None,
            expires_at: None,
            last_used_at: None,
            revoked: false,
            kind: "session".into(),
            current: true,
        }],
    );
    s.settings();
    s.settings_page = crate::settings::Page::Account;
    let mut rt = crate::settings::test_runtime(s, (760., 540.));
    assert!(rt.find_all_by_role("button", "Revoke").is_empty());
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("settings-content-Account"))
    );
    rt.state.worker.take().unwrap().close();
}

#[test]
fn settings_account_marks_current_manual_api_key_without_revoke() {
    let (_root, mut s) = state(Role::Editor);
    let link = s.link().unwrap().clone();
    let account = super::backend::ServerAccount {
        origin: link.origin.clone(),
        instance_id: link.instance_id.clone(),
        server_name: "North".into(),
        member_id: link.member_id.clone(),
        member_name: "Member".into(),
        member_email: "member@example.com".into(),
        is_server_admin: false,
        must_change_password: false,
        session: false,
        announced: Vec::new(),
    };
    let account_key = account.account_key();
    let key_id = model::id();
    s.team.accounts.insert(account_key.clone(), account);
    s.team
        .keys
        .insert(account_key.clone(), format!("{key_id}.{}", "b".repeat(43)));
    s.team.account_keys.insert(
        account_key,
        vec![shared::AccountKey {
            id: key_id,
            label: Some("Laptop".into()),
            created_at: None,
            expires_at: None,
            last_used_at: None,
            revoked: false,
            kind: "api_key".into(),
            current: true,
        }],
    );
    s.settings();
    s.settings_page = crate::settings::Page::Account;
    let mut rt = crate::settings::test_runtime(s, (760., 540.));
    assert!(rt.find_all_by_role("button", "Revoke").is_empty());
    rt.state.worker.take().unwrap().close();
}

#[test]
fn forced_password_change_panel_shows_otp_field() {
    let (_root, mut s) = state(Role::Editor);
    let link = s.link().unwrap().clone();
    let selection = super::backend::Selection {
        origin: link.origin.clone(),
        key: format!("{}.{}", model::id(), "a".repeat(43)),
        instance_id: link.instance_id.clone(),
        server_name: "North".into(),
        member_id: link.member_id.clone(),
        member_name: "Admin".into(),
        member_email: "admin@example.com".into(),
        is_server_admin: true,
        must_change_password: true,
        session: true,
        workspaces: Vec::new(),
        selected: Default::default(),
    };
    s.show(Dialog::AddWorkspace);
    s.team.connect_mode = super::ConnectMode::ForcePasswordChange;
    s.team.selection = Some(selection);
    let mut rt = runtime(s);
    rt.frame(1. / 60.);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("team-force-password-otp"))
    );
    rt.state.worker.take().unwrap().close();
}

#[test]
fn older_accounts_snapshots_are_dropped_and_temp_names_are_unique() {
    if !isolated_data_dir() {
        return;
    }
    let dir = storage::data_dir().unwrap();
    let older_generation = super::backend::next_accounts_generation();
    let newer_generation = super::backend::next_accounts_generation();
    let account = |email: &str| super::backend::ServerAccount {
        origin: "https://team.example".into(),
        instance_id: model::id(),
        server_name: "Team".into(),
        member_id: model::id(),
        member_name: "Mira".into(),
        member_email: email.into(),
        is_server_admin: false,
        must_change_password: false,
        session: true,
        announced: Vec::new(),
    };
    let newer = account("newer@example.com");
    let older = account("older@example.com");
    super::backend::save_accounts_versioned(newer_generation, std::slice::from_ref(&newer))
        .unwrap();
    super::backend::save_accounts_versioned(older_generation, std::slice::from_ref(&older))
        .unwrap();
    let loaded = super::backend::load_accounts_in(&dir);
    assert_eq!(loaded, vec![newer]);
    assert!(!dir.join("servers.json.tmp").exists());
}
