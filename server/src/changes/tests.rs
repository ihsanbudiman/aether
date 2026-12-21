use super::*;
use shared::{SharedAuth, SharedKind, SharedScheme};

const ITEM: &str = "d9820748-6c04-4e1e-a856-5bf6b9ef9aca";
const OP: &str = "85601985-4441-4d2b-a0df-f8f905fab0ee";

fn folder(name: &str) -> SharedItem {
    SharedItem {
        id: ITEM.into(),
        parent_id: None,
        name: name.into(),
        description: String::new(),
        auth: SharedAuth::default(),
        kind: SharedKind::Folder {},
    }
}

fn mutation(action: Action) -> Mutation {
    Mutation {
        operation_id: OP.into(),
        action,
        item: (action != Action::Delete).then(|| folder("Catalog")),
    }
}

fn change(body: Mutation, version: i64) -> Result<Change> {
    let mut headers = HeaderMap::new();
    let method = match body.action {
        Action::Create => Method::PUT,
        Action::Delete => Method::DELETE,
        _ => Method::PATCH,
    };
    if method == Method::PUT {
        headers.insert(header::IF_NONE_MATCH, "*".parse().unwrap());
    } else {
        headers.insert(header::IF_MATCH, format!("\"{version}\"").parse().unwrap());
    }
    Change::new(&method, &headers, ITEM.into(), body)
}

#[test]
fn creation_never_reuses_a_tombstone_and_restore_is_explicit() {
    let create = change(mutation(Action::Create), 0).unwrap();
    assert_eq!(create.changed(None), Ok(true));
    let mut row = Existing {
        version: 8,
        kind: "folder".into(),
        item: None,
        has_children: false,
    };
    assert_eq!(create.changed(Some(&row)), Err(Error::STALE));
    for action in [Action::Update, Action::Delete] {
        assert_eq!(
            change(mutation(action), 8).unwrap().changed(Some(&row)),
            Err(Error::CONFLICT)
        );
    }
    let restore = change(mutation(Action::Restore), 8).unwrap();
    assert_eq!(restore.changed(Some(&row)), Ok(true));
    row.version = 9;
    assert_eq!(restore.changed(Some(&row)), Err(Error::STALE));
    row.item = Some(Json(folder("Catalog")));
    assert_eq!(
        change(mutation(Action::Restore), 9)
            .unwrap()
            .changed(Some(&row)),
        Err(Error::CONFLICT)
    );
}

#[test]
fn unchanged_items_do_not_add_revisions_and_deletes_cannot_orphan_children() {
    let mut row = Existing {
        version: 2,
        kind: "folder".into(),
        item: Some(Json(folder("Catalog"))),
        has_children: true,
    };
    let edit = change(mutation(Action::Update), 2).unwrap();
    let delete = change(mutation(Action::Delete), 2).unwrap();
    assert_eq!(edit.changed(Some(&row)), Ok(false));
    row.item.as_mut().unwrap().name = "Other".into();
    assert_eq!(edit.changed(Some(&row)), Ok(true));
    assert_eq!(delete.changed(Some(&row)), Err(Error::CONFLICT));
    row.has_children = false;
    assert_eq!(delete.changed(Some(&row)), Ok(true));
}

fn node(id: &str, parent: Option<&str>, name: &str) -> Folder {
    Folder {
        id: id.into(),
        parent_id: parent.map(String::from),
        name: name.into(),
    }
}

#[test]
fn moving_a_folder_needs_a_live_chain_to_a_different_root() {
    let mut item = folder("Moving");
    item.parent_id = Some("child".into());
    assert_eq!(check_tree(&item, &[]), Err(Error::CONFLICT));
    let child = node("child", Some(ITEM), "Child");
    assert_eq!(check_tree(&item, &[child]), Err(Error::CONFLICT));
    assert!(check_tree(&item, &[node("child", None, "Child")]).is_ok());
}

#[test]
fn folder_names_are_unique_only_among_live_siblings_including_roots() {
    let mut item = folder("Catalog");
    let folders = [
        node("root", None, "Catalog"),
        node("child", Some("root"), "Catalog"),
        node(ITEM, None, "Old name"),
    ];
    assert_eq!(check_tree(&item, &folders), Err(Error::CONFLICT));
    item.parent_id = Some("root".into());
    assert_eq!(check_tree(&item, &folders), Err(Error::CONFLICT));
    item.parent_id = Some("child".into());
    assert!(check_tree(&item, &folders).is_ok());
    assert!(check_tree(&folder("Old name"), &folders).is_ok());
}

#[test]
fn level_32_is_valid_but_a_move_must_keep_each_descendant_within_it() {
    let mut folders: Vec<_> = (1..=32)
        .map(|n| Folder {
            id: n.to_string(),
            name: format!("Level {n}"),
            parent_id: (n > 1).then(|| (n - 1).to_string()),
        })
        .collect();
    let mut moving = folder("Moving");
    moving.parent_id = Some("32".into());
    assert_eq!(check_tree(&moving, &folders), Err(Error::CONFLICT));
    moving.parent_id = Some("31".into());
    assert!(check_tree(&moving, &folders).is_ok());
    folders.push(node("child", Some(ITEM), "Descendant"));
    assert_eq!(check_tree(&moving, &folders), Err(Error::CONFLICT));
    moving.parent_id = Some("30".into());
    assert!(check_tree(&moving, &folders).is_ok());
}

#[test]
fn updates_and_restores_preserve_the_original_protocol_under_the_same_id() {
    let mut grpc = folder("Request");
    grpc.parent_id = Some(OP.into());
    grpc.kind = SharedKind::Grpc {
        endpoint: "https://example.org".into(),
        method: "Service/Call".into(),
        metadata: String::new(),
        timeout: 10,
        message: String::new(),
    };
    let mut socket = grpc.clone();
    socket.kind = SharedKind::WebSocket {
        endpoint: "wss://example.org".into(),
        headers: String::new(),
        timeout: 10,
        binary: false,
        message: String::new(),
    };
    for action in [Action::Update, Action::Restore] {
        let row = Existing {
            version: 7,
            kind: kind(&grpc).into(),
            has_children: false,
            item: (action == Action::Update).then(|| Json(grpc.clone())),
        };
        let mut body = mutation(action);
        body.item = Some(socket.clone());
        assert_eq!(
            change(body.clone(), 7).unwrap().changed(Some(&row)),
            Err(Error::CONFLICT)
        );
        body.item = Some(grpc.clone());
        assert!(change(body, 7).unwrap().changed(Some(&row)).is_ok());
    }
}

#[test]
fn lost_replies_retain_the_original_receipt_for_each_action_only() {
    for action in [
        Action::Create,
        Action::Update,
        Action::Delete,
        Action::Restore,
    ] {
        let input = mutation(action);
        let bytes = serde_json::to_vec_pretty(&serde_json::to_value(&input).unwrap()).unwrap();
        let first = change(input, 3).unwrap();
        let recorded = || Recorded {
            fingerprint: first.fingerprint.as_ref().to_vec(),
            status: 200,
            revision: Some(41),
            version: Some(4),
        };
        let retry = change(serde_json::from_slice(&bytes).unwrap(), 3).unwrap();
        let receipt = recorded().retry(retry.fingerprint.as_ref()).unwrap();
        assert_eq!((receipt.revision, receipt.version), (41, 4));
        let different = if action == Action::Delete {
            Action::Update
        } else {
            Action::Delete
        };
        let other = change(mutation(different), 3).unwrap();
        assert_eq!(
            recorded().retry(other.fingerprint.as_ref()).err(),
            Some(Error::CONFLICT)
        );
        if action != Action::Create {
            let changed_base = change(mutation(action), 4).unwrap();
            assert_eq!(
                recorded().retry(changed_base.fingerprint.as_ref()).err(),
                Some(Error::CONFLICT)
            );
        }
        if action != Action::Delete {
            let mut edited = mutation(action);
            edited.item = Some(folder("Revised"));
            let edited = change(edited, 3).unwrap();
            assert_eq!(
                recorded().retry(edited.fingerprint.as_ref()).err(),
                Some(Error::CONFLICT)
            );
        }
        assert_eq!(
            Recorded {
                status: 412,
                version: None,
                revision: None,
                ..recorded()
            }
            .retry(retry.fingerprint.as_ref())
            .err(),
            Some(Error::STALE)
        );
    }
}

#[test]
fn one_strong_item_tag_is_required_and_workspace_tags_never_authorize_a_save() {
    let mut headers = HeaderMap::new();
    assert_eq!(
        condition(&headers, false),
        Err(Error::new(StatusCode::PRECONDITION_REQUIRED))
    );
    for tag in [
        "*",
        "\"workspace-4\"",
        "4",
        "W/\"4\"",
        "\"4\", \"3\"",
        "\"0\"",
        "\"04\"",
        "\"+4\"",
    ] {
        headers.insert(header::IF_MATCH, tag.parse().unwrap());
        assert_eq!(condition(&headers, false), Err(Error::BAD_INPUT));
    }
    headers.insert(header::IF_MATCH, "\"4\"".parse().unwrap());
    assert_eq!(condition(&headers, false), Ok(Some(4)));
    headers.append(header::IF_MATCH, "\"4\"".parse().unwrap());
    assert_eq!(condition(&headers, false), Err(Error::BAD_INPUT));
    headers.insert(header::IF_NONE_MATCH, "*".parse().unwrap());
    assert_eq!(condition(&headers, true), Err(Error::BAD_INPUT));
}

#[test]
fn snapshot_limit_includes_escaped_author_names_even_on_deletion_markers() {
    let plain = "a".repeat(128);
    let escaped = "\"".repeat(128);
    let marker = shared::VersionedItem {
        id: ITEM.into(),
        version: 2,
        author: escaped.clone(),
        saved_at: 1_710_000_002,
        item: None,
    };
    let encoded = serde_json::to_vec(&marker).unwrap().len() as i64;
    let count = 100;
    let others = SNAPSHOT_LIMIT - count * ATTRIBUTION - ENVELOPE - (encoded - 1);
    assert!(snapshot_entry_bytes(None, &plain, others, count).is_ok());
    assert_eq!(
        snapshot_entry_bytes(None, &escaped, others, count),
        Err(Error::new(StatusCode::PAYLOAD_TOO_LARGE))
    );
}

#[test]
fn clients_cannot_choose_the_author_or_server_time_of_a_save() {
    for (field, value) in [
        ("author", serde_json::json!("Other")),
        ("saved_at", serde_json::json!(42)),
    ] {
        let mut data = serde_json::to_value(mutation(Action::Create)).unwrap();
        data[field] = value.clone();
        assert!(serde_json::from_value::<Mutation>(data).is_err());
        let mut data = serde_json::to_value(mutation(Action::Create)).unwrap();
        data["item"][field] = value;
        assert!(serde_json::from_value::<Mutation>(data).is_err());
    }
}

#[test]
fn server_rejects_local_fields_and_literal_credentials_before_they_can_enter_history() {
    let mut data = serde_json::to_value(mutation(Action::Create)).unwrap();
    data["item"]["script"] = "not shared".into();
    assert!(serde_json::from_value::<Mutation>(data).is_err());
    let mut body = mutation(Action::Create);
    let auth = &mut body.item.as_mut().unwrap().auth;
    auth.scheme = SharedScheme::Bearer;
    auth.value = "synthetic literal".into();
    assert_eq!(
        change(body, 0).err(),
        Some(Error::new(StatusCode::UNPROCESSABLE_ENTITY))
    );
    let mut deletion = mutation(Action::Delete);
    deletion.item = Some(folder("not a tombstone"));
    assert_eq!(change(deletion, 9).err(), Some(Error::BAD_INPUT));
}
