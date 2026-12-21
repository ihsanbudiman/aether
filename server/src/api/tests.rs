use super::*;

#[test]
fn history_pages_are_bounded_and_cursors_do_not_wrap_to_negative_ids() {
    let bounds = |before, limit| Page { before, limit }.bounds();
    assert_eq!(bounds(None, None), Ok((None, 20)));
    assert_eq!(bounds(Some(12), Some(2)), Ok((Some(12), 2)));
    assert_eq!(bounds(Some(0), None), Ok((Some(0), 20)));
    assert_eq!(bounds(Some(u64::MAX), Some(100)), Ok((None, 100)));
    assert_eq!(bounds(None, Some(101)), Err(Error::BAD_INPUT));
    assert_eq!(bounds(None, Some(0)), Err(Error::BAD_INPUT));
}

#[test]
fn membership_identifies_the_member_even_without_workspace_access() {
    let old = serde_json::json!({"member_id":"m", "member_name":"Mira", "workspaces":[]});
    let member: Memberships = serde_json::from_value(old).unwrap();
    assert_eq!(member.member_name, "Mira");
    assert_eq!(member.member_email, "");
    assert!(!member.is_server_admin);
    assert!(!member.must_change_password);
    let value = serde_json::to_value(member).unwrap();
    assert_eq!(value["member_id"], "m");
    assert_eq!(value["member_name"], "Mira");
    assert_eq!(value["workspaces"], serde_json::json!([]));
    assert_eq!(value["member_email"], "");
}

#[test]
fn old_snapshots_without_attribution_remain_readable() {
    let copy: Snapshot = serde_json::from_value(serde_json::json!({
        "revision":10, "items":[{"id":"item","version":2,"item":null}]
    }))
    .unwrap();
    let entry = &copy.items[0];
    assert!(entry.author.is_empty());
    assert_eq!(entry.saved_at, 0);
    assert!(entry.item.is_none());
}

#[test]
fn current_items_keep_the_author_and_time_of_each_save_in_a_snapshot() {
    let folder = SharedItem {
        id: "folder".into(),
        parent_id: None,
        name: "Catalog".into(),
        description: String::new(),
        auth: shared::SharedAuth::default(),
        kind: shared::SharedKind::Folder {},
    };
    let rows = [
        Entry {
            id: folder.id.clone(),
            version: 2,
            author: "Jo".into(),
            saved_at: 1_710_000_001,
            item: Some(DbJson(folder)),
        },
        Entry {
            id: "removed".into(),
            version: 4,
            author: "Mira".into(),
            saved_at: 1_710_000_002,
            item: None,
        },
    ];
    let snapshot = Snapshot {
        revision: 7,
        items: rows.into_iter().map(VersionedItem::from).collect(),
    };
    let value = serde_json::to_value(snapshot).unwrap();
    assert_eq!(value["items"][0]["author"], "Jo");
    assert_eq!(value["items"][0]["saved_at"], 1_710_000_001);
    assert_eq!(value["items"][0]["item"]["name"], "Catalog");
    assert_eq!(
        value["items"][1],
        serde_json::json!({
            "id":"removed","version":4,"author":"Mira","saved_at":1_710_000_002,"item":null
        })
    );
}

#[test]
fn history_keeps_the_item_version_distinct_from_the_workspace_revision_even_after_deletion() {
    let deletion = History {
        revision: 70,
        action: DbJson(Action::Delete),
        entry: Entry {
            author: "Mira".into(),
            saved_at: 1234,
            id: "item".into(),
            version: 9,
            item: None,
        },
    };
    let value = serde_json::to_value(Revision::from(deletion)).unwrap();
    assert_eq!(
        value,
        serde_json::json!({
            "revision":70,"author":"Mira","saved_at":1234,"action":"delete",
            "entry":{"id":"item","version":9,"author":"Mira","saved_at":1234,"item":null}
        })
    );
}

#[test]
fn workspace_and_item_conditional_reads_use_distinct_etags() {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::IF_NONE_MATCH,
        "W/\"workspace-12\", \"11\"".parse().unwrap(),
    );
    assert!(current(&headers, "\"workspace-12\""));
    assert!(current(&headers, "\"11\""));
    assert!(!current(&headers, "\"12\""));
    assert!(!current(&headers, "\"workspace-13\""));
}

#[test]
fn new_wire_requests_reject_malformed_json_unknown_fields_and_missing_nullable_role() {
    use shared::{
        ChangePasswordRequest, CreateWorkspaceRequest, InviteMemberRequest, LoginRequest,
        SetupRequest, UpdateMemberRoleRequest, UpdateWorkspaceRequest,
    };
    let parse = |input: &str| serde_json::from_str::<serde_json::Value>(input);
    assert!(parse("{").is_err());
    assert!(
        serde_json::from_str::<CreateWorkspaceRequest>(
            r#"{"name":"Team","default_role":"viewer","extra":1}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<CreateWorkspaceRequest>(r#"{"name":"Team","default_role":"admin"}"#)
            .is_err()
    );
    assert!(serde_json::from_str::<UpdateWorkspaceRequest>(r#"{"name":"Team"}"#).is_ok());
    assert!(
        serde_json::from_str::<UpdateWorkspaceRequest>(r#"{"default_role":"editor","extra":true}"#)
            .is_err()
    );
    assert!(
        serde_json::from_str::<InviteMemberRequest>(r#"{"email":"mira@example.com","extra":1}"#)
            .is_err()
    );
    assert!(serde_json::from_str::<UpdateMemberRoleRequest>(r#"{}"#).is_err());
    assert_eq!(
        serde_json::from_str::<UpdateMemberRoleRequest>(r#"{"role":null}"#)
            .unwrap()
            .role,
        None
    );
    assert!(
        serde_json::from_str::<UpdateMemberRoleRequest>(r#"{"role":"viewer","extra":1}"#).is_err()
    );
    assert!(serde_json::from_str::<LoginRequest>(r#"{"email":"a@b.com"}"#).is_err());
    assert!(
        serde_json::from_str::<SetupRequest>(
            r#"{"email":"a@b.com","password":"synthetic-password","unknown":1}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<ChangePasswordRequest>(
            r#"{"current_password":"synthetic","new_password":"synthetic-new","extra":1}"#
        )
        .is_err()
    );
    for bad in ["not-a-uuid", "", "123e4567-e89b-12d3-a456-42661417400"] {
        assert!(!valid_id(bad), "{bad}");
    }
    assert!(valid_id("123e4567-e89b-12d3-a456-426614174001"));
}

#[test]
fn account_key_dto_defaults_current_for_older_servers_and_serializes_it() {
    let old: AccountKey = serde_json::from_value(serde_json::json!({
        "id": "key",
        "expires_at": null,
        "revoked": false,
        "kind": "api_key",
    }))
    .unwrap();
    assert!(!old.current);
    let value = serde_json::to_value(&old).unwrap();
    assert_eq!(value["current"], false);
    let current: AccountKey = serde_json::from_value(serde_json::json!({
        "id": "key",
        "expires_at": null,
        "revoked": false,
        "kind": "session",
        "current": true,
    }))
    .unwrap();
    assert!(current.current);
}
