use model::{Auth, FolderAuth, Request, Variable, Workspace};

fn folder_auth(scheme: Auth, key: &str, value: &str) -> FolderAuth {
    FolderAuth {
        scheme,
        key: key.into(),
        value: value.into(),
    }
}

fn workspace(entries: &[(&str, FolderAuth)]) -> Workspace {
    Workspace {
        folder_auth: entries
            .iter()
            .map(|(path, auth)| ((*path).into(), auth.clone()))
            .collect(),
        ..Workspace::default()
    }
}

fn request(folder: &str, auth: Auth) -> Request {
    Request {
        folder: folder.into(),
        auth,
        ..Request::default()
    }
}

#[test]
fn nearest_parent_wins_and_inherit_entries_are_skipped() {
    let ws = workspace(&[
        ("Accounts", folder_auth(Auth::Bearer, "", "{{root_token}}")),
        (
            "Accounts/Users",
            folder_auth(Auth::Header, "X-Api-Key", "{{user_key}}"),
        ),
        ("Accounts/Users/Deep", folder_auth(Auth::Inherit, "", "")),
    ]);

    let (source, auth) = ws
        .inherited_auth("Accounts/Users/Deep")
        .expect("nearest non-inherit ancestor");
    assert_eq!(source, "Accounts/Users");
    assert_eq!(auth.scheme, Auth::Header);
    assert_eq!(auth.key, "X-Api-Key");
    assert_eq!(auth.value, "{{user_key}}");
    assert_eq!(ws.inherited_auth("Accounts/Other").unwrap().0, "Accounts");
    assert!(ws.inherited_auth("Elsewhere").is_none());

    let mut req = request("Accounts/Users/Deep", Auth::Inherit);
    ws.resolve_auth(&mut req);
    assert_eq!(
        (req.auth, req.auth_key.as_str(), req.auth_value.as_str()),
        (Auth::Header, "X-Api-Key", "{{user_key}}")
    );
}

#[test]
fn explicit_no_auth_blocks_higher_ancestors() {
    let ws = workspace(&[
        ("Accounts", folder_auth(Auth::Bearer, "", "{{root_token}}")),
        ("Accounts/Users", folder_auth(Auth::None, "", "")),
    ]);

    let (source, auth) = ws.inherited_auth("Accounts/Users").unwrap();
    assert_eq!(source, "Accounts/Users");
    assert_eq!(auth.scheme, Auth::None);

    let mut req = request("Accounts/Users", Auth::Inherit);
    req.auth_value = "{{stale}}".into();
    ws.resolve_auth(&mut req);
    assert_eq!(req.auth, Auth::None);
    assert!(req.auth_key.is_empty() && req.auth_value.is_empty());
}

#[test]
fn explicit_request_auth_is_left_unchanged() {
    let ws = workspace(&[("Accounts", folder_auth(Auth::Bearer, "", "{{root_token}}"))]);

    let mut no_auth = request("Accounts", Auth::None);
    ws.resolve_auth(&mut no_auth);
    assert_eq!(no_auth.auth, Auth::None);
    assert!(no_auth.auth_key.is_empty() && no_auth.auth_value.is_empty());

    let mut basic = request("Accounts", Auth::Basic);
    basic.auth_key = "{{user}}".into();
    basic.auth_value = "{{password}}".into();
    ws.resolve_auth(&mut basic);
    assert_eq!(
        (
            basic.auth,
            basic.auth_key.as_str(),
            basic.auth_value.as_str()
        ),
        (Auth::Basic, "{{user}}", "{{password}}")
    );
}

#[test]
fn legacy_workspace_without_folder_auth_resolves_to_none() {
    let ws: Workspace = serde_json::from_str(r#"{"requests":[]}"#).unwrap();
    assert!(ws.folder_auth.is_empty());
    assert!(ws.inherited_auth("Accounts").is_none());

    let mut inherited = request("Accounts", Auth::Inherit);
    ws.resolve_auth(&mut inherited);
    assert_eq!(inherited.auth, Auth::None);

    // Legacy requests default to No auth and are not rewritten.
    let mut legacy = Request::default();
    assert_eq!(legacy.auth, Auth::None);
    ws.resolve_auth(&mut legacy);
    assert_eq!(legacy.auth, Auth::None);
}

#[test]
fn resolved_auth_variables_are_reported_missing_until_defined() {
    let mut ws = workspace(&[(
        "Accounts",
        folder_auth(Auth::Bearer, "", "{{missing_token}}"),
    )]);
    let mut req = request("Accounts/Users", Auth::Inherit);
    ws.resolve_auth(&mut req);

    assert_eq!(req.auth, Auth::Bearer);
    assert_eq!(req.missing(&ws.vars()), ["missing_token"]);

    ws.environments[1].variables.push(Variable {
        name: "missing_token".into(),
        value: "test-only".into(),
        ..Variable::default()
    });
    assert!(req.missing(&ws.vars()).is_empty());
    assert_eq!(
        model::expand(&req.auth_value, &ws.vars()).unwrap(),
        "test-only"
    );
}
