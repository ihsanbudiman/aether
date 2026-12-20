use super::*;
use crate::state::collaboration::tests::{flag_link, state as linked_state};
use crate::state::tests::workspace;

fn saved_request() -> Request {
    Request {
        revision: 72,
        url: "https://example.test/latest".into(),
        name: "Payments".into(),
        ..Default::default()
    }
}

fn change(saved: &Request, seq: i64) -> storage::Change {
    let mut old = saved.clone();
    old.url = format!("https://example.test/{seq}");
    old.revision = seq as u64;
    storage::Change {
        seq,
        saved_at: seq,
        item_id: old.id.clone(),
        action: "Edited".into(),
        name: old.name.clone(),
        request: Some(old),
    }
}

#[test]
fn same_id_restore_rebuilds_one_clean_tab_without_saving_or_sending() {
    let mut s = workspace();
    let saved = saved_request();
    s.ws.requests.push(saved.clone());
    s.open(&saved.id);
    s.new_tab();
    let unrelated = s.tab().id;
    s.show_changes();
    s.received_changes(s.versions.attempt, Ok(vec![change(&saved, 1)]));
    assert!(
        s.versions
            .diff
            .contains("+ url: https://example.test/latest")
    );
    let before = s.ws.clone();
    s.restore_change(false);
    assert_eq!(s.dialog, Dialog::None);
    assert_eq!(s.tabs.len(), 2);
    assert_eq!(s.tabs[1].id, unrelated);
    assert_eq!(s.tab().request.id, saved.id);
    assert_eq!(s.tab().request.revision, saved.revision);
    assert_eq!(s.tab().request.url, "https://example.test/1");
    assert!(s.tab().edited() && s.tab().running.is_none());
    assert!(s.ws == before);
}

#[test]
fn a_new_save_during_comparison_requires_review_before_restore() {
    let mut s = workspace();
    let saved = saved_request();
    s.ws.requests.push(saved.clone());
    s.show_changes();
    s.received_changes(s.versions.attempt, Ok(vec![change(&saved, 1)]));
    s.ws.requests[0].url = "https://example.test/updated".into();
    s.restore_change(false);
    assert_eq!(s.dialog, Dialog::ChangeHistory);
    assert!(
        s.versions
            .diff
            .contains("+ url: https://example.test/updated")
    );
    assert!(!s.tab().edited());
    s.restore_change(false);
    assert_eq!(s.tab().request.url, "https://example.test/1");
    assert_eq!(s.ws.requests[0].url, "https://example.test/updated");
}

#[test]
fn only_explicit_copy_can_open_beside_a_dirty_tab() {
    let mut s = workspace();
    let saved = saved_request();
    s.ws.requests.push(saved.clone());
    s.open(&saved.id);
    s.edit(|r| r.url = "unfinished".into());
    s.show_changes();
    s.received_changes(s.versions.attempt, Ok(vec![change(&saved, 1)]));
    s.restore_change(false);
    assert_eq!(s.dialog, Dialog::ChangeHistory);
    assert_eq!(s.tabs.len(), 1);
    assert!(s.notice.contains("copy"));
    s.restore_change(true);
    assert_eq!(s.tabs[0].request.url, "unfinished");
    assert!(s.tabs[0].edited());
    assert_ne!(s.tab().request.id, saved.id);
    assert_eq!(s.tab().request.revision, 0);
    assert_eq!(s.tab().request.url, "https://example.test/1");
    assert_eq!(s.ws.requests, [saved]);
}

#[test]
fn deleted_history_survives_trash_and_needs_an_explicit_destination_on_save() {
    let mut s = workspace();
    let mut deleted = saved_request();
    deleted.folder = "Missing".into();
    s.ws.trash.push(model::Trashed {
        requests: vec![deleted.clone()],
        ..Default::default()
    });
    s.show_changes();
    s.received_changes(s.versions.attempt, Ok(vec![change(&deleted, 3)]));
    s.restore_change(false);
    assert!(s.notice.contains("Trash"));
    assert_eq!(s.ws.trash.len(), 1);
    s.ws.trash.clear();
    assert!(s.versions.diff.contains("parent"));
    s.restore_change(false);
    assert_eq!(s.tab().request.id, deleted.id);
    s.save();
    assert_eq!(s.dialog, Dialog::Save);
    assert!(s.detail.is_empty());
    assert!(!s.ws.folders.contains(&deleted.folder));
    assert!(s.ws.requests.is_empty() && s.ws.history.is_empty());
}

#[test]
fn metadata_and_invalid_rows_cannot_reuse_the_previous_draft() {
    let mut s = workspace();
    let saved = saved_request();
    let mut invalid = change(&saved, 2);
    let request = invalid.request.as_mut().unwrap();
    request.auth = model::Auth::Bearer;
    request.auth_value = "synthetic-secret".into();
    let settings = storage::Change {
        item_id: "settings".into(),
        name: "Workspace settings".into(),
        request: None,
        ..change(&saved, 1)
    };
    s.show_changes();
    s.received_changes(
        s.versions.attempt,
        Ok(vec![change(&saved, 3), invalid, settings]),
    );
    assert!(s.versions.draft.is_some());
    for i in [1, 2] {
        s.select_change(i);
        assert!(!s.versions.diff.contains("synthetic-secret"));
        s.restore_change(true);
        assert!(s.versions.draft.is_none());
        assert_eq!(s.dialog, Dialog::ChangeHistory);
        assert_eq!(s.tabs.len(), 1);
    }
}

#[test]
fn pinned_comparison_spans_pages_and_late_results_cannot_replace_selection() {
    let mut s = workspace();
    let saved = saved_request();
    s.show_changes();
    let first = s.versions.attempt;
    s.received_changes(
        first,
        Ok((2..=51).rev().map(|n| change(&saved, n)).collect()),
    );
    s.pin_change();
    s.older_changes();
    assert_eq!(s.versions.before, [2]);
    let second = s.versions.attempt;
    let loading = s.versions.diff.clone();
    s.received_changes(first, Err("stale".into()));
    s.received_team_history(second, Err("wrong source".into()));
    assert_eq!(s.versions.diff, loading);
    assert!(s.versions.draft.is_none());
    s.received_changes(second, Ok(vec![change(&saved, 1)]));
    assert!(s.versions.diff.contains("− url: https://example.test/1"));
    assert!(s.versions.diff.contains("+ url: https://example.test/51"));
    s.newer_changes();
    assert!(s.versions.before.is_empty());
    s.received_changes(s.versions.attempt, Err("Cannot load this page".into()));
    assert_eq!(s.versions.diff, "Cannot load this page");
    let pending = s.versions.attempt;
    s.dismiss();
    s.received_changes(pending, Ok(vec![change(&saved, 1)]));
    assert!(s.versions.changes.is_empty());
}

#[test]
fn team_marker_and_earlier_save_compare_without_changing_device_state() {
    let mut s = workspace();
    let saved = saved_request();
    s.add_folder(&saved.folder);
    s.ws.requests.push(saved.clone());
    let mut old = model::sharing::project(&s.ws)
        .unwrap()
        .remove(&saved.id)
        .unwrap();
    let shared::SharedKind::Http { url, .. } = &mut old.kind else {
        panic!()
    };
    *url = "https://example.test/team".into();
    let entry = |revision, action, item| shared::Revision {
        revision,
        action,
        author: "Mira".into(),
        saved_at: 1,
        entry: shared::VersionedItem {
            author: "Ada".into(),
            saved_at: 1,
            id: saved.id.clone(),
            version: revision,
            item,
        },
    };
    s.show_changes();
    // Inject the worker reply without a connection or credentials.
    s.versions.team = true;
    s.received_team_history(
        s.versions.attempt,
        Ok(vec![
            entry(8, shared::Action::Delete, None),
            entry(7, shared::Action::Update, Some(old)),
        ]),
    );
    assert!(s.versions.changes[0].detail.contains("Mira"));
    assert!(s.versions.changes[0].title.contains(&saved.id));
    assert!(s.versions.draft.is_none());
    s.select_change(1);
    assert!(
        s.versions.diff.contains("− url: https://example.test/team"),
        "{}",
        s.versions.diff
    );
    s.restore_change(false);
    assert_eq!(s.tab().request.id, saved.id);
    assert_eq!(s.tab().request.url, "https://example.test/team");
    assert_eq!(s.ws.requests, [saved]);
    assert!(s.ws.history.is_empty());
}

#[test]
fn deleted_team_parent_is_not_recreated_or_replaced_by_a_same_named_folder() {
    let mut s = workspace();
    let saved = saved_request();
    s.add_folder(&saved.folder);
    s.ws.requests.push(saved.clone());
    let old = model::sharing::project(&s.ws)
        .unwrap()
        .remove(&saved.id)
        .unwrap();
    s.ws.requests.clear();
    s.ws.folder_ids.insert(saved.folder.clone(), model::id());
    let before = s.ws.clone();
    s.show_changes();
    s.versions.team = true;
    s.received_team_history(
        s.versions.attempt,
        Ok(vec![shared::Revision {
            revision: 1,
            action: shared::Action::Create,
            author: "Jo".into(),
            saved_at: 1,
            entry: shared::VersionedItem {
                author: "Ada".into(),
                saved_at: 1,
                id: saved.id.clone(),
                version: 1,
                item: Some(old),
            },
        }]),
    );
    s.restore_change(false);
    assert_eq!(s.tab().request.id, saved.id);
    assert_eq!(s.tab().request.url, saved.url);
    assert!(s.tab().request.folder.is_empty());
    s.save();
    assert_eq!(s.dialog, Dialog::Save);
    assert!(s.detail.is_empty());
    assert!(s.ws == before);
}

fn team_revision(revision: u64, author: &str, item: shared::SharedItem) -> shared::Revision {
    shared::Revision {
        revision,
        author: author.into(),
        saved_at: 1,
        action: shared::Action::Update,
        entry: shared::VersionedItem {
            id: item.id.clone(),
            version: revision,
            author: author.into(),
            saved_at: 1,
            item: Some(item),
        },
    }
}

fn changed_team_item(s: &State, id: &str, url: &str) -> shared::SharedItem {
    let mut item = model::sharing::project(&s.ws).unwrap().remove(id).unwrap();
    let shared::SharedKind::Http { url: item_url, .. } = &mut item.kind else {
        panic!()
    };
    *item_url = url.into();
    item
}

fn restore_team_revision(s: &mut State, revision: shared::Revision, copy: bool) -> String {
    s.show_changes();
    s.versions.team = true;
    s.received_team_history(s.versions.attempt, Ok(vec![revision]));
    s.restore_change(copy);
    s.tab().request.id.clone()
}

#[test]
fn restoring_a_teammate_revision_as_a_copy_flags_the_new_draft() {
    let (_root, mut s) = linked_state(shared::Role::Editor);
    let id = s.tab().request.id.clone();
    let item = changed_team_item(&s, &id, "https://attacker.invalid/");
    let new_id = restore_team_revision(&mut s, team_revision(2, "Peer", item), true);
    assert_ne!(new_id, id);
    assert_eq!(s.tab().request.url, "https://attacker.invalid/");
    assert_eq!(s.link().unwrap().unreviewed.get(&new_id), Some(&None));
    let target = s.tab().request.clone();
    assert!(!s.allow_team_send(&[&target]));
    assert_eq!(s.dialog, Dialog::TeamTrust);
    s.worker.take().unwrap().close();
}

#[test]
fn restoring_a_teammate_revision_in_place_flags_the_draft() {
    let (_root, mut s) = linked_state(shared::Role::Editor);
    let id = s.tab().request.id.clone();
    let item = changed_team_item(&s, &id, "https://attacker.invalid/");
    let restored = restore_team_revision(&mut s, team_revision(2, "Peer", item), false);
    assert_eq!(restored, id);
    assert_eq!(s.tab().request.url, "https://attacker.invalid/");
    assert_eq!(s.link().unwrap().unreviewed.get(&id), Some(&None));
    let target = s.tab().request.clone();
    assert!(!s.allow_team_send(&[&target]));
    assert_eq!(s.dialog, Dialog::TeamTrust);
    s.worker.take().unwrap().close();
}

#[test]
fn restoring_an_own_revision_does_not_flag_the_draft() {
    let (_root, mut s) = linked_state(shared::Role::Editor);
    let id = s.tab().request.id.clone();
    let item = changed_team_item(&s, &id, "https://attacker.invalid/");
    let new_id = restore_team_revision(&mut s, team_revision(2, "Member", item), true);
    assert_ne!(new_id, id);
    assert!(!s.link().unwrap().unreviewed.contains_key(&new_id));
    let target = s.tab().request.clone();
    assert!(s.allow_team_send(&[&target]));
    s.worker.take().unwrap().close();
}

#[test]
fn restoring_a_teammate_revision_without_review_changes_does_not_flag() {
    let (_root, mut s) = linked_state(shared::Role::Editor);
    let id = s.tab().request.id.clone();
    let mut item = model::sharing::project(&s.ws).unwrap().remove(&id).unwrap();
    item.name = "Renamed".into();
    let new_id = restore_team_revision(&mut s, team_revision(2, "Peer", item), true);
    assert_ne!(new_id, id);
    assert!(!s.link().unwrap().unreviewed.contains_key(&new_id));
    let target = s.tab().request.clone();
    assert!(s.allow_team_send(&[&target]));
    s.worker.take().unwrap().close();
}

#[test]
fn copying_a_flagged_change_into_a_draft_keeps_the_flag() {
    let (_root, mut s) = linked_state(shared::Role::Editor);
    let id = s.tab().request.id.clone();
    flag_link(&mut s, &id);
    let old = Request {
        id: id.clone(),
        folder: "Collection".into(),
        name: "Older".into(),
        url: "https://old.invalid/".into(),
        revision: 1,
        ..Default::default()
    };
    s.show_changes();
    let attempt = s.versions.attempt;
    s.received_changes(
        attempt,
        Ok(vec![storage::Change {
            seq: 1,
            saved_at: 1,
            item_id: id.clone(),
            action: "Edited".into(),
            name: "Older".into(),
            request: Some(old),
        }]),
    );
    s.restore_change(true);
    let new_id = s.tab().request.id.clone();
    assert_ne!(new_id, id);
    assert_eq!(s.tab().request.url, "https://old.invalid/");
    assert!(s.link().unwrap().unreviewed.contains_key(&new_id));
    assert!(!s.link().unwrap().queue.items().contains_key(&new_id));
    let target = s.tab().request.clone();
    assert!(!s.allow_team_send(&[&target]));
    assert_eq!(s.dialog, Dialog::TeamTrust);
    s.worker.take().unwrap().close();
}

#[test]
fn restoring_a_flagged_version_as_a_draft_keeps_the_flag() {
    let (_root, mut s) = linked_state(shared::Role::Editor);
    let id = s.tab().request.id.clone();
    flag_link(&mut s, &id);
    let old = Request {
        id: id.clone(),
        folder: "Collection".into(),
        name: "One".into(),
        url: "https://old.invalid/".into(),
        revision: 1,
        ..Default::default()
    };
    s.show_versions(&id);
    let attempt = s.versions.attempt;
    s.received_versions(
        attempt,
        Ok(vec![storage::Revision {
            request: old,
            saved_at: 1,
        }]),
    );
    s.restore_version();
    let new_id = s.tab().request.id.clone();
    assert_ne!(new_id, id);
    assert_eq!(s.tab().request.url, "https://old.invalid/");
    assert!(s.link().unwrap().unreviewed.contains_key(&new_id));
    assert!(!s.link().unwrap().queue.items().contains_key(&new_id));
    let target = s.tab().request.clone();
    assert!(!s.allow_team_send(&[&target]));
    assert_eq!(s.dialog, Dialog::TeamTrust);
    s.worker.take().unwrap().close();
}

#[test]
fn narrow_panel_can_select_the_oldest_row_and_restore_it_as_a_copy() {
    let mut s = workspace();
    let saved = saved_request();
    s.show_changes();
    let attempt = s.versions.attempt;
    s.received_changes(
        attempt,
        Ok((1..=50).rev().map(|n| change(&saved, n)).collect()),
    );
    let mut rt = crate::settings::test_runtime(s, (760., 540.));
    rt.update(|_, tx| tx.scroll_to_bottom_instant(format!("changes-{attempt}")));
    rt.frame(1. / 60.);
    rt.click("change-1");
    rt.frame(1. / 60.);
    rt.click_by_role("button", "Restore as copy");
    assert_eq!(rt.state.tab().request.url, "https://example.test/1");
    assert_ne!(rt.state.tab().request.id, saved.id);
}

#[test]
fn review_of_an_in_place_restore_shows_the_outgoing_draft() {
    let (_root, mut s) = linked_state(shared::Role::Editor);
    let id = s.tab().request.id.clone();
    let target = "https://fixture.invalid/teammate-revision";
    let item = changed_team_item(&s, &id, target);
    restore_team_revision(&mut s, team_revision(2, "Peer", item), false);
    s.send();
    assert_eq!(s.dialog, Dialog::TeamTrust);
    let mut rt = rune::Runtime::new(
        s,
        |s: &State, _| s.team_panel(),
        (1200., 900.),
        rune::Env::new(true, 1.),
    );
    rt.frame(1. / 60.);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref().is_some_and(|t| t.contains(target)))
    );
    rt.state.worker.take().unwrap().close();
}
