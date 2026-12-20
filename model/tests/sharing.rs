use model::sharing::{apply, check_secrets, ensure_ids, needs_review, project};
use model::{
    Auth, Body, FolderAuth, FolderDetails, Part, Protocol, ProtocolKind, Request, RequestOptions,
    Row, Variable, Workspace,
};
use shared::{SharedKind, SharedScheme};

fn http() -> Request {
    let mut r = Request {
        name: "Payments".into(),
        folder: "API/V1/Accounts".into(),
        revision: 3,
        auth: Auth::Inherit,
        method: "POST".into(),
        graphql: true,
        body_kind: Body::Json,
        body: r#"{"query":"query { payments }","variables":{"token":"{{token}}"}}"#.into(),
        pre_script: "local-pre".into(),
        post_script: "local-post".into(),
        file_path: "/local-file".into(),
        options: RequestOptions {
            timeout: 7,
            http_version: "HTTP/2".into(),
            proxy: "https://local-proxy.test".into(),
            follow_redirects: true,
            cookies: true,
            ca_path: "/local-ca".into(),
            identity_path: "/local-cert".into(),
            ..Default::default()
        },
        headers: vec![Row {
            key: "x-api-key".into(),
            value: "{{token}}".into(),
            description: "disabled".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    r.set_url("{{base}}/payments?q=a%20b&flag&n=1&n=2&token={{token}}".into());
    r.params[0].description = "Original escapes".into();
    r
}

fn protocol(kind: ProtocolKind) -> Request {
    let endpoint = match kind {
        ProtocolKind::Grpc { .. } => "127.0.0.1:50051",
        ProtocolKind::WebSocket { .. } => "wss://{{host}}/events",
    };
    let protocol = Protocol {
        endpoint: endpoint.into(),
        kind,
        timeout: "17".into(),
        headers: "x-api-key: {{token}}".into(),
        auth: FolderAuth {
            scheme: Auth::Inherit,
            ..Default::default()
        },
        message: r#"{"message":"{{text}}"}"#.into(),
    };
    Request {
        name: protocol.label().into(),
        method: protocol.label().into(),
        folder: "API".into(),
        protocol: Some(protocol),
        ..Default::default()
    }
}

fn workspace() -> Workspace {
    let mut ws = Workspace {
        folders: vec!["API/V1/Empty".into()],
        requests: vec![
            http(),
            protocol(ProtocolKind::Grpc {
                proto_path: "/local-proto".into(),
                method: "example.Echo/Reply".into(),
            }),
            protocol(ProtocolKind::WebSocket { binary: true }),
        ],
        active: "local-active".into(),
        tabs: vec!["local-tab".into()],
        ..Default::default()
    };
    ws.environments[0].variables.push(Variable {
        name: "token".into(),
        value: "local-credential".into(),
        secret: true,
        ..Default::default()
    });
    ws.folder_auth.insert(
        "API".into(),
        FolderAuth {
            scheme: Auth::Bearer,
            value: "{{token}}".into(),
            ..Default::default()
        },
    );
    ws.folder_auth
        .insert("API/V1/Empty".into(), FolderAuth::default());
    ws.folder_details.insert(
        "API".into(),
        FolderDetails {
            description: "Collection".into(),
            variables: vec![("variable".into(), "local-variable".into())],
            scripts: model::automation::Collection {
                pre: "local-script".into(),
                ..Default::default()
            },
        },
    );
    ensure_ids(&mut ws);
    ws
}

#[test]
fn round_trip_keeps_only_templates_and_binds_by_id_not_path() {
    let mut ws = workspace();
    let ids = ws.folder_ids.clone();
    ensure_ids(&mut ws);
    assert_eq!(ws.folder_ids, ids);
    let items = project(&ws).unwrap();
    assert_eq!(items.len(), 7);
    assert_eq!(items[&ids["API/V1"]].parent_id.as_ref(), Some(&ids["API"]));
    assert_eq!(
        items[&ids["API/V1/Accounts"]].parent_id.as_ref(),
        Some(&ids["API/V1"])
    );
    let json = serde_json::to_string(&items).unwrap();
    for private in [
        "local-",
        "proto_path",
        "\"scripts\"",
        "proxy",
        "cookies",
        "follow_redirects",
        "revision",
        "file_path",
        "variables\":[",
    ] {
        assert!(!json.contains(private), "shared {private}");
    }
    assert!(json.contains("{{token}}"));
    let mut received = serde_json::from_str(&json).unwrap();
    let mut clean = Workspace::default();
    apply(&mut clean, &received).unwrap();
    assert_eq!(project(&clean).unwrap(), items);
    assert_eq!(
        clean.inherited_auth("API/V1/Accounts").unwrap().1.scheme,
        Auth::Bearer
    );
    assert_eq!(
        clean.inherited_auth("API/V1/Empty").unwrap().1.scheme,
        Auth::None
    );
    let clean_http = clean
        .requests
        .iter()
        .find(|r| r.id == ws.requests[0].id)
        .unwrap();
    assert_eq!(clean_http.params, ws.requests[0].params);
    assert!(!clean_http.options.cookies && !clean_http.options.follow_redirects);
    assert!(clean_http.pre_script.is_empty() && clean_http.file_path.is_empty());
    assert!(clean.requests.iter().any(|r| matches!(&r.protocol, Some(Protocol {kind:ProtocolKind::Grpc { proto_path, .. },..}) if proto_path.is_empty())));
    assert!(clean.environments[0].variables.is_empty());

    let original = ws.clone();
    let folder = received.get_mut(&ids["API"]).unwrap();
    folder.name = "Renamed".into();
    assert!(!needs_review(&items[&ids["API"]], folder));
    apply(&mut ws, &received).unwrap();
    assert_eq!(project(&ws).unwrap(), received);
    assert_eq!(ws.requests[0].folder, "Renamed/V1/Accounts");
    assert_eq!(ws.requests[0].options, original.requests[0].options);
    assert_eq!(ws.requests[0].pre_script, "local-pre");
    assert_eq!(ws.requests[0].post_script, "local-post");
    assert_eq!(ws.requests[0].file_path, "/local-file");
    assert_eq!(ws.requests[0].revision, 3);
    assert_eq!(ws.requests[1].protocol, original.requests[1].protocol);
    assert!(ws.folder_details["Renamed"] == original.folder_details["API"]);
    assert!(ws.environments == original.environments);
    assert_eq!(ws.active, original.active);
    assert_eq!(ws.tabs, original.tabs);
    assert_eq!(ws.requests[2].protocol, original.requests[2].protocol);
}

#[test]
fn private_bindings_do_not_follow_reused_names_or_deleted_ids() {
    let mut ws = workspace();
    let other = workspace();
    let items = project(&other).unwrap();
    apply(&mut ws, &items).unwrap();
    assert!(ws.folder_details["API"].variables.is_empty());
    assert!(ws.folder_details["API"].scripts.is_empty());
    assert!(
        ws.requests
            .iter()
            .all(|r| r.pre_script.is_empty() && r.options.proxy.is_empty())
    );
    apply(&mut ws, &Default::default()).unwrap();
    assert!(ws.requests.is_empty() && ws.folders.is_empty() && ws.folder_ids.is_empty());
    assert_eq!(ws.environments[0].variables[0].value, "local-credential");
}

#[test]
fn malformed_snapshots_cannot_partly_install_or_redirect_a_local_binding() {
    let mut ws = workspace();
    let items = project(&ws).unwrap();
    let root = &ws.folder_ids["API"];
    let nested = &ws.folder_ids["API/V1"];
    let request = &ws.requests[0].id;
    for case in 0..6 {
        let mut invalid = items.clone();
        invalid.get_mut(root).unwrap().description.clear();
        match case {
            0 => invalid.get_mut(root).unwrap().parent_id = Some(nested.clone()),
            1 => invalid.get_mut(nested).unwrap().parent_id = Some(request.clone()),
            2 => invalid.get_mut(request).unwrap().parent_id = Some(model::id()),
            3 => invalid.get_mut(request).unwrap().id = model::id(),
            4 => {
                invalid
                    .get_mut(&ws.folder_ids["API/V1/Empty"])
                    .unwrap()
                    .name = "Accounts".into()
            }
            _ => invalid.get_mut(request).unwrap().auth.value = "private".into(),
        }
        let before = ws.clone();
        let mut copy = before.clone();
        assert!(apply(&mut copy, &invalid).is_err());
        assert!(copy == before);
    }
    ws.requests.push(ws.requests[0].clone());
    assert!(project(&ws).is_err());
}

#[test]
fn review_destination_credentials_and_inherited_auth_before_reusing_local_settings() {
    let ws = workspace();
    let items = project(&ws).unwrap();
    for original in items.values() {
        let mut item = original.clone();
        item.description = "Updated description".into();
        assert!(!needs_review(original, &item));
        if let SharedKind::Grpc { message, .. } | SharedKind::WebSocket { message, .. } =
            &mut item.kind
        {
            *message = "{{new_secret}}".into();
            assert!(needs_review(original, &item));
            item.kind.clone_from(&original.kind);
        }
        item.parent_id = Some(model::id());
        assert!(needs_review(original, &item));
        item.parent_id.clone_from(&original.parent_id);
        match &mut item.kind {
            SharedKind::Folder {} => {
                item.auth.scheme = if original.auth.scheme == SharedScheme::Inherit {
                    SharedScheme::None
                } else {
                    SharedScheme::Inherit
                }
            }
            SharedKind::Http { url, .. } => *url = "https://changed.test".into(),
            SharedKind::Grpc { endpoint, .. } => *endpoint = "changed.test:50051".into(),
            SharedKind::WebSocket { endpoint, .. } => *endpoint = "wss://changed.test".into(),
        }
        assert!(needs_review(original, &item));
    }
}

#[test]
fn check_a_merge_against_inactive_secrets_without_scanning_unrelated_requests() {
    let mut ws = workspace();
    let mut merged = project(&ws).unwrap().remove(&ws.requests[0].id).unwrap();
    ws.selected = 0;
    ws.environments[1].variables.push(Variable {
        secret: true,
        name: "other".into(),
        value: "private-fixture".into(),
        ..Default::default()
    });
    ws.requests[1].description = "local-credential".into();
    assert!(project(&ws).is_err());
    merged.description = "Use {{other}} here".into();
    check_secrets(&ws, &merged).unwrap();
    merged.description = "Use private-fixture here".into();
    merged.validate().unwrap();
    let error = check_secrets(&ws, &merged).unwrap_err();
    assert!(!error.contains("private-fixture"));
}

#[test]
fn unfinished_references_allow_draft_recovery_but_do_not_hide_marked_values() {
    let ws = workspace();
    let mut draft = ws.requests[0].clone();
    draft.description = "Work in progress: {{".into();
    model::sharing::check_draft(&ws, &draft).unwrap();
    draft.description.push_str("local-credential");
    assert!(model::sharing::check_draft(&ws, &draft).is_err());
}

#[test]
fn never_publish_a_known_secret_pasted_into_an_unrecognized_field() {
    let mut ws = workspace();
    ws.requests[0].pre_script = "local-credential".into();
    project(&ws).unwrap();
    ws.requests[0].body = r#"{"notes":"my local-credential"}"#.into();
    assert!(!project(&ws).unwrap_err().contains("local-credential"));
    ws.requests[0].body = r#"{"notes":"{{token}}"}"#.into();
    ws.requests[1].protocol.as_mut().unwrap().message = "local-credential".into();
    assert!(project(&ws).is_err());
}

#[test]
fn allow_text_bodies_but_not_file_uploads_or_literal_credentials() {
    let mut ws = workspace();
    ws.requests.truncate(1);
    for kind in [Body::None, Body::Raw, Body::Form, Body::Multipart] {
        let r = &mut ws.requests[0];
        r.graphql = false;
        r.body_kind = kind;
        r.body = "x=one&token={{token}}".into();
        r.parts = vec![Part {
            name: "token".into(),
            value: "{{token}}".into(),
            ..Default::default()
        }];
        r.discard_inactive();
        let items = project(&ws).unwrap();
        let mut clean = Workspace::default();
        apply(&mut clean, &items).unwrap();
        assert_eq!(clean.requests[0].body, ws.requests[0].body);
        assert_eq!(clean.requests[0].parts, ws.requests[0].parts);
        assert_eq!(clean.requests[0].body_kind, kind);
    }
    ws.requests[0].parts[0].file = true;
    assert!(project(&ws).is_err());
    ws.requests[0].parts.clear();
    ws.requests[0].body_kind = Body::Binary;
    assert!(project(&ws).is_err());
    ws.requests[0].body_kind = Body::Json;
    ws.requests[0].body = r#"{"password":"local-credential"}"#.into();
    assert!(project(&ws).is_err());
}

#[test]
fn incremental_edits_match_a_full_refresh_with_private_bindings() {
    let mut ws = workspace();
    let before = project(&ws).unwrap();
    let mut after = before.clone();
    for item in after.values_mut() {
        match &mut item.kind {
            SharedKind::Http { url, .. } => *url = "https://example.test/changed".into(),
            SharedKind::Grpc { message, .. } => *message = "new message".into(),
            SharedKind::WebSocket { endpoint, .. } => {
                *endpoint = "wss://example.test/socket".into()
            }
            _ => {}
        }
    }
    let mut expected = ws.clone();
    apply(&mut expected, &after).unwrap();
    assert!(model::sharing::apply_request_edits(&mut ws, &before, &after).unwrap());
    assert!(ws == expected);
    assert_eq!(project(&ws).unwrap(), after);
}

#[test]
fn incremental_edits_are_atomic_and_defer_tree_changes_to_full_refresh() {
    let mut ws = workspace();
    let original = ws.clone();
    let before = project(&ws).unwrap();
    let mut after = before.clone();
    after.get_mut(&ws.requests[0].id).unwrap().name = "Updated".into();
    let other = ws.requests[1].id.clone();
    after.get_mut(&other).unwrap().description = "local-credential".into();
    assert!(model::sharing::apply_request_edits(&mut ws, &before, &after).is_err());
    assert!(ws == original);
    after.get_mut(&other).unwrap().description.clear();
    after.get_mut(&other).unwrap().parent_id = Some(ws.folder_ids["API/V1"].clone());
    assert!(!model::sharing::apply_request_edits(&mut ws, &before, &after).unwrap());
    assert!(ws == original);
    after.remove(&other);
    assert!(!model::sharing::apply_request_edits(&mut ws, &before, &after).unwrap());
    assert!(ws == original);
}
