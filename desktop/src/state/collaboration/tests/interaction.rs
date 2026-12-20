use super::*;

#[test]
fn deleting_another_request_does_not_copy_a_folder_review_onto_open_tabs() {
    let (_root, mut s) = state(Role::Editor);
    let folder_id = flag_folder_auth(&mut s);
    let other = Request {
        id: model::id(),
        name: "Other".into(),
        ..s.ws.requests[0].clone()
    };
    let other_id = other.id.clone();
    s.ws.requests.push(other);
    s.persist();
    s.new_request_in("Collection");
    s.manage(&other_id);
    s.ask_delete();
    s.delete();
    assert_eq!(s.link().unwrap().unreviewed.len(), 1);
    let target = s.tab().draft();
    assert!(!s.allow_team_send(&[&target]));
    assert_eq!(s.team.trust, [folder_id]);
    s.trust_team_changes();
    for tab in &s.tabs {
        assert!(!s.team_flags().request_flagged(&s.ws, &tab.request));
    }
    s.worker.take().unwrap().close();
}

#[test]
fn unrelated_download_keeps_folder_tab_selection_and_local_fields() {
    for edited in [false, true] {
        let (_root, mut s) = state(Role::Editor);
        s.open_config("Collection");
        s.config_mut().section = crate::config::Section::Variables;
        if edited {
            s.config_mut()
                .details
                .variables
                .push(("host".into(), "local".into()));
        }
        let id = s.tab().request.id.clone();
        s.selection.active = true;
        s.selection.ids.insert(id.clone());
        install_remote_change(&mut s, "Renamed", "https://fixture.invalid/one");
        assert!(s.selection.active && s.selection.ids.contains(&id));
        let tab = s.config().expect("sync should keep the active folder tab");
        assert_eq!(tab.section, crate::config::Section::Variables);
        assert_eq!(tab.dirty(&s.ws), edited);
        assert_eq!(s.tab().request.name, "Renamed");
        assert!(!s.tab().outdated);
        s.worker.take().unwrap().close();
    }
}

#[test]
fn changing_the_open_folder_does_not_overwrite_unsaved_settings() {
    let (_root, mut s) = state(Role::Editor);
    s.open_config("Collection");
    s.config_mut().details.description = "Local draft".into();
    let folder_id = s.ws.folder_ids["Collection"].clone();
    let mut link = s.link().unwrap().clone();
    let mut items = link.queue.items();
    items.get_mut(&folder_id).unwrap().description = "Peer".into();
    link.queue.enqueue(&items).unwrap();
    assert!(s.install_remote(link).is_err());
    assert_eq!(s.config().unwrap().details.description, "Local draft");
    assert!(s.config().unwrap().dirty(&s.ws));
    s.worker.take().unwrap().close();
}

#[test]
fn compact_review_keeps_actions_accessible_for_many_changes() {
    let (_root, mut s) = state(Role::Editor);
    for n in 0..10 {
        s.ws.requests.push(Request {
            id: model::id(),
            name: format!("Request {n}"),
            ..s.ws.requests[0].clone()
        });
    }
    s.persist();
    let requests = s.ws.requests.clone();
    for r in &requests {
        flag_link(&mut s, &r.id);
    }
    assert!(!s.allow_team_send(&requests.iter().collect::<Vec<_>>()));
    let mut rt = runtime(s);
    rt.set_viewport((760., 540.), 1.);
    rt.frame(1. / 60.);
    let elements = rt.elements();
    let rect = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("dialog-confirm"))
        .unwrap()
        .rect;
    assert!(
        rect[1] > 0. && rect[1] + rect[3] <= 540.,
        "Trust is offscreen at {rect:?}"
    );
    rt.update(|_, tx| tx.scroll_to_bottom_instant("team-trust-changes"));
    rt.frame(1. / 60.);
    assert!(rt.scroll_offset_f64("team-trust-changes").unwrap().1 > 0.);
    rt.click("dialog-confirm");
    assert_eq!(rt.state.dialog, Dialog::None);
    assert!(rt.state.link().unwrap().unreviewed.is_empty());
    rt.state.worker.take().unwrap().close();
}

#[test]
fn peer_edit_while_save_is_open_keeps_the_form_and_requires_confirmation() {
    let (_root, mut s) = state(Role::Editor);
    s.edit(|r| {
        r.auth = model::Auth::Bearer;
        r.auth_value = "synthetic-credential".into();
    });
    s.save();
    assert_eq!(s.dialog, Dialog::Save);
    s.input = "Typed name".into();
    s.detail = "Collection/New folder".into();
    s.check = true;
    install_remote_change(&mut s, "Peer edit", "https://fixture.invalid/one");
    assert_eq!(s.dialog, Dialog::Save);
    let mut rt = runtime(s);
    rt.update(|s, tx| s.confirm(tx));
    assert_eq!(rt.state.dialog, Dialog::OutdatedSave(false));
    assert_eq!(rt.state.link().unwrap().queue.pending(), 0);
    assert_eq!(rt.state.ws.requests[0].name, "Peer edit");
    rt.update(|s, tx| s.overwrite_outdated(tx));
    let s = &mut rt.state;
    assert_eq!(s.dialog, Dialog::None);
    assert_eq!(s.ws.requests[0].name, "Typed name");
    assert_eq!(s.ws.requests[0].folder, "Collection/New folder");
    assert!(s.ws.requests[0].auth_value.is_empty());
    assert_eq!(s.link().unwrap().queue.pending(), 2);
    assert_eq!(
        sharing::project(&s.ws).unwrap(),
        s.link().unwrap().queue.items()
    );
    s.worker.take().unwrap().close();
}

#[test]
fn cancelled_review_leaves_a_draft_intact_and_runner_reviews_its_saved_target() {
    let (_root, mut s) = state(Role::Editor);
    let id = flag_current_request(&mut s);
    s.edit(|r| r.url = "https://fixture.invalid/mine".into());
    s.send();
    let mut rt = runtime(s);
    rt.frame(1. / 60.);
    rt.click_by_role("button", "Cancel");
    let s = &mut rt.state;
    assert_eq!(s.dialog, Dialog::None);
    assert_eq!(s.tab().request.url, "https://fixture.invalid/mine");
    assert!(s.tab().edited());
    assert!(s.link().unwrap().unreviewed.contains_key(&id));
    s.runner.target = "Collection".into();
    s.runner.enabled = std::collections::HashSet::from([id]);
    s.runner.iterations_text = "1".into();
    s.runner.delay_text = "0".into();
    crate::runner::start_run(s);
    assert_eq!(s.dialog, Dialog::TeamTrust);
    assert_eq!(s.team.trust_cards.len(), 1);
    assert!(!s.runner.running);
    s.worker.take().unwrap().close();
}

#[test]
fn folder_rename_keeps_the_active_clean_tab_and_its_section() {
    let (_root, mut s) = state(Role::Editor);
    let folder = s.ws.folder_ids["Collection"].clone();
    s.open_config("Collection");
    s.config_mut().section = crate::config::Section::Authorization;
    let mut link = s.link().unwrap().clone();
    let mut items = link.queue.items();
    items.get_mut(&folder).unwrap().name = "Renamed".into();
    link.queue.enqueue(&items).unwrap();
    s.install_remote(link).unwrap();
    let tab = s.config().unwrap();
    assert_eq!(tab.path, "Renamed");
    assert_eq!(tab.name, "Renamed");
    assert_eq!(tab.section, crate::config::Section::Authorization);
    assert!(!tab.dirty(&s.ws));
    assert_eq!(s.tab().request.folder, "Renamed");
    s.worker.take().unwrap().close();
}

#[test]
fn rejected_linked_save_keeps_the_draft_and_leaves_the_saved_tree_unchanged() {
    let (_root, mut s) = state(Role::Editor);
    let previous = s.ws.clone();
    s.edit(|r| {
        r.folder = "Other folder".into();
        r.body_kind = model::Body::Binary;
        r.file_path = "fixture.bin".into();
    });
    s.save();
    assert!(s.tab().dirty);
    assert!(s.notice.contains("binary"));
    assert!(s.ws == previous);
    assert_eq!(s.link().unwrap().queue.pending(), 0);
    assert_eq!(
        sharing::project(&s.ws).unwrap(),
        s.link().unwrap().queue.items()
    );
    s.worker.take().unwrap().close();
}

#[test]
fn peer_revert_only_clears_review_if_the_old_destination_is_gone() {
    for dirty in [true, false] {
        let (_root, mut s) = state(Role::Editor);
        let id = flag_current_request(&mut s);
        if dirty {
            s.edit(|r| r.name = "Unsaved local title".into());
        }
        let mut link = s.link().unwrap().clone();
        let before = link.queue.items();
        let mut after = before.clone();
        let trusted = link.unreviewed[&id].clone().unwrap();
        after.insert(id.clone(), trusted);
        link.queue
            .pull(Snapshot {
                revision: 4,
                items: after
                    .iter()
                    .map(|(key, item)| VersionedItem {
                        id: key.clone(),
                        version: if *key == id { 3 } else { 1 },
                        author: "Peer".into(),
                        saved_at: 3,
                        item: Some(item.clone()),
                    })
                    .collect(),
            })
            .unwrap();
        review_between(&mut link.unreviewed, &before, &after);
        s.install_remote(link).unwrap();
        let outgoing = s.tab().draft();
        assert_eq!(s.ws.requests[0].url, "https://fixture.invalid/one");
        assert_eq!(s.tab().outdated, dirty);
        assert_eq!(s.allow_team_send(&[&outgoing]), !dirty);
        if dirty {
            assert_eq!(outgoing.url, "https://attacker.invalid/");
            assert_eq!(s.dialog, Dialog::TeamTrust);
            s.dismiss();
            assert_eq!(s.team_review_count(&s.workspace), 1);
            let saved = s.ws.requests[0].clone();
            assert!(s.allow_team_send(&[&saved]));
            s.reload_latest();
            assert_eq!(s.team_review_count(&s.workspace), 0);
            assert!(s.allow_team_send(&[&s.tab().draft()]));
            s.edit(|r| r.url = "https://fixture.invalid/my-own-url".into());
            assert!(s.allow_team_send(&[&s.tab().draft()]));
        }
        s.worker.take().unwrap().close();
    }
}
