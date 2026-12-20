use super::*;
use model::{Auth, Environment, FolderAuth, History, Request, Row, Variable};
use std::collections::BTreeMap;
use std::fs;
use tempfile::tempdir;

const MARKER: &str = "TEST_ONLY_0c77fa04_SECRET";
const REFERENCE: &str = "a15e5ab7-06e3-4a40-8e39-5536ea63415e";

fn fixture() -> Workspace {
    let request = Request {
        id: "list".into(),
        revision: 2,
        name: "List users".into(),
        folder: "Accounts/Users".into(),
        url: "{{base_url}}/users".into(),
        auth: Auth::Bearer,
        auth_value: "{{api_token}}".into(),
        ..Request::default()
    };
    Workspace {
        preferences: model::Preferences {
            wrap: true,
            restore_tabs: false,
            ..Default::default()
        },
        trash: vec![],
        pending_purge: vec![],
        folders: vec!["Accounts".into(), "Accounts/Users".into(), "Empty".into()],
        folder_auth: BTreeMap::new(),
        folder_details: BTreeMap::new(),
        folder_ids: BTreeMap::from([
            ("Accounts".into(), "accounts".into()),
            ("Accounts/Users".into(), "users".into()),
            ("Empty".into(), "empty".into()),
        ]),
        active: request.id.clone(),
        tabs: vec![request.id.clone()],
        remember: true,
        history: vec![History {
            time: 7,
            request_id: request.id.clone(),
            revision: request.revision,
            status: "200".into(),
            method: request.method.clone(),
            bytes: 23,
            elapsed_ms: 14,
        }],
        requests: vec![request],
        environments: vec![
            Environment {
                name: "Workspace".into(),
                variables: vec![Variable {
                    name: "base_url".into(),
                    value: "https://example.test".into(),
                    ..Variable::default()
                }],
            },
            Environment {
                name: "Local".into(),
                variables: vec![Variable {
                    id: REFERENCE.into(),
                    name: "api_token".into(),
                    secret: true,
                    value: MARKER.into(),
                }],
            },
        ],
        selected: 1,
        timeout: 20,
        sidebar: 212.0,
        split: 0.4,
    }
}

fn assert_no_secret(dir: &Path) {
    for entry in fs::read_dir(dir).unwrap() {
        let bytes = fs::read(entry.unwrap().path()).unwrap();
        assert!(!bytes.windows(MARKER.len()).any(|s| s == MARKER.as_bytes()));
    }
}

#[test]
fn legacy_http_and_protocol_templates_validate_before_sqlite() {
    use model::{Protocol, ProtocolKind};
    let dir = tempdir().unwrap();
    let mut store = Store::open_in(dir.path()).unwrap();
    let mut ws = fixture();
    assert!(
        !serde_json::to_string(&ws.requests[0])
            .unwrap()
            .contains("protocol")
    );
    store.save(&ws).unwrap();
    assert!(store.load().unwrap().requests[0].protocol.is_none());
    for kind in [
        ProtocolKind::WebSocket { binary: true },
        ProtocolKind::Grpc {
            proto_path: "/not-read.proto".into(),
            method: "example.Echo/Call".into(),
        },
    ] {
        let safe = Protocol {
            kind,
            endpoint: "wss://{{host}}/chat?access_token={{api_token}}".into(),
            timeout: "30".into(),
            message: "{{payload}}".into(),
            headers: "Accept: application/json\r\nAuthorization: Bearer {{api_token}}".into(),
            auth: FolderAuth {
                scheme: Auth::Inherit,
                ..Default::default()
            },
        };
        ws.requests = vec![Request {
            method: safe.label().into(),
            protocol: Some(safe.clone()),
            name: "protocol-only".into(),
            ..Default::default()
        }];
        store.save(&ws).unwrap();
        assert_eq!(store.load().unwrap().requests, ws.requests);
        assert!(!model::interchange::postman(&ws.requests).contains("protocol-only"));
        assert!(model::interchange::curl(&ws.requests[0]).starts_with('#'));
        for i in 0..10 {
            let mut bad = ws.clone();
            let p = bad.requests[0].protocol.as_mut().unwrap();
            match i {
                0 => p.endpoint = format!("ws://user:{MARKER}@{{{{host}}}}"),
                1 => p.endpoint = format!("{{{{host}}}}?access%5ftoken={MARKER}"),
                2 => p.endpoint = format!("ws://host?{{{{key}}}}={MARKER}"),
                3 => p.headers = format!("ok: yes\r\ncOoKie: {MARKER}"),
                4 => p.headers = format!("{{{{header}}}}: {MARKER}"),
                5 => p.headers = format!("ok: value\n {MARKER}"),
                6 => {
                    p.auth = FolderAuth {
                        scheme: Auth::Bearer,
                        value: MARKER.into(),
                        ..Default::default()
                    }
                }
                7 => {
                    p.auth = FolderAuth {
                        scheme: Auth::Basic,
                        key: MARKER.into(),
                        value: "{{password}}".into(),
                    }
                }
                8 => {
                    p.auth = FolderAuth {
                        scheme: Auth::Header,
                        key: "{{header}}".into(),
                        value: "{{token}}".into(),
                    }
                }
                _ => bad.requests[0].body = MARKER.into(),
            }
            let err = store.save(&bad).unwrap_err();
            assert!(!err.contains(MARKER));
            assert_eq!(store.load().unwrap().requests, ws.requests);
        }
    }
    assert_no_secret(dir.path());
}

#[cfg(unix)]
#[test]
fn workspace_database_must_not_follow_a_file_link() {
    let root = tempdir().unwrap();
    let target = root.path().join("other.sqlite3");
    std::fs::write(&target, []).unwrap();
    std::os::unix::fs::symlink(&target, root.path().join(DB_NAME)).unwrap();
    assert!(Store::open_in(root.path()).is_err());
    assert_eq!(target.metadata().unwrap().len(), 0);
}

#[test]
fn registered_open_never_creates_an_unknown_workspace() {
    let root = tempdir().unwrap();
    let error = Store::open_registered(root.path(), "missing")
        .err()
        .unwrap();
    assert!(error.contains("no longer exists"));
    assert!(!root.path().join("workspaces").exists());
    let store = Store::open_registered(root.path(), DEFAULT_WORKSPACE).unwrap();
    assert_eq!(store.directory(), root.path());
}

#[test]
fn simultaneous_writers_are_rejected_until_the_owner_exits() {
    let root = tempdir().unwrap();
    let owner = Store::open_in(root.path()).unwrap();
    assert!(Store::open_in(root.path()).is_err());
    drop(owner);
    assert!(Store::open_in(root.path()).is_ok());
}

#[cfg(unix)]
#[test]
fn closing_workspace_releases_lock_even_with_a_duplicated_handle() {
    let root = tempdir().unwrap();
    let owner = Store::open_in(root.path()).unwrap();
    let inherited = owner._writer_lock.0.try_clone().unwrap();
    assert!(Store::open_in(root.path()).is_err());
    drop(owner);
    let reopened = Store::open_in(root.path()).unwrap();
    drop(inherited);
    assert!(Store::open_in(root.path()).is_err());
    drop(reopened);
}

#[test]
fn round_trip_keeps_references_and_metadata_without_secret_bytes() {
    let root = tempdir().unwrap();
    let dir = root.path().join("profile");
    let mut ws = fixture();
    {
        let mut store = Store::open_in(&dir).unwrap();
        store.load().unwrap();
        store.save(&ws).unwrap();
        assert_eq!(ws.environments[1].variables[0].value, MARKER);
    }
    assert_no_secret(&dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for path in [dir.clone(), dir.join(DB_NAME)] {
            assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o077, 0);
        }
    }
    ws.environments[1].variables[0].value.clear();
    let loaded = Store::open_in(&dir).unwrap().load().unwrap();
    assert!(loaded == ws);
}

#[test]
fn marking_a_previous_plaintext_value_secret_scrubs_old_pages() {
    let root = tempdir().unwrap();
    let mut store = Store::open_in(root.path()).unwrap();
    let mut ws = fixture();
    ws.environments[1].variables[0].value = MARKER.repeat(1024);
    ws.environments[1].variables[0].secret = false;
    store.save(&ws).unwrap();
    assert!(store.load().unwrap() == ws);
    ws.environments[1].variables[0].secret = true;
    store.save(&ws).unwrap();
    drop(store);
    assert_no_secret(root.path());
}

#[test]
fn invalid_credentials_block_entire_save_and_preserve_previous_snapshot() {
    let root = tempdir().unwrap();
    let mut store = Store::open_in(root.path()).unwrap();
    let mut ws = fixture();
    store.save(&ws).unwrap();
    let prior = store.load().unwrap();
    ws.timeout = 42;
    ws.requests[0].auth_value = MARKER.into();
    let msg = store.save(&ws).unwrap_err();
    assert!(!msg.contains(MARKER));
    ws.requests[0].auth = Auth::None;
    ws.requests[0].auth_value.clear();
    ws.requests[0].headers.push(Row {
        key: "aUtHoRiZaTiOn".into(),
        value: format!("Bearer {MARKER}"),
        enabled: true,
        ..Row::default()
    });
    assert!(store.save(&ws).is_err());
    assert!(store.load().unwrap() == prior);
    assert_no_secret(root.path());
}

fn legacy_store(dir: &Path, ws: &Workspace, version: i64) -> Connection {
    let db = Connection::open(dir.join(DB_NAME)).unwrap();
    db.execute_batch("CREATE TABLE workspace(id INTEGER PRIMARY KEY, snapshot TEXT NOT NULL);")
        .unwrap();
    if version == 2 {
        db.execute_batch("CREATE TABLE checkpoints(tab TEXT PRIMARY KEY,draft TEXT NOT NULL,omitted INTEGER NOT NULL) STRICT;
            CREATE TABLE revisions(request_id TEXT NOT NULL,revision INTEGER NOT NULL,saved_at INTEGER NOT NULL,
                draft TEXT NOT NULL CHECK(json_valid(draft)),PRIMARY KEY(request_id,revision)) STRICT;").unwrap();
    }
    let mut safe = ws.clone();
    strip_secrets(&mut safe);
    write_snapshot(&db, &safe).unwrap();
    db.pragma_update(None, "user_version", version).unwrap();
    db
}

#[test]
fn v2_history_keeps_original_saves_baselines_and_each_change_after_emptying_trash() {
    let root = tempdir().unwrap();
    let mut ws = fixture();
    ws.folder_ids.clear();
    ws.folders.remove(0);
    ws.requests[0].revision = 49;
    ws.requests[0].url = "https://example.test/49".into();
    let old = legacy_store(root.path(), &ws, 2);
    for n in 30..=49 {
        let r = Request {
            revision: n,
            url: format!("https://example.test/{n}"),
            ..ws.requests[0].clone()
        };
        old.execute(
            "INSERT INTO revisions VALUES('list',?1,?2,?3)",
            rusqlite::params![n as i64, n as i64 + 100, serde_json::to_string(&r).unwrap()],
        )
        .unwrap();
    }
    old.execute(
        "INSERT INTO checkpoints VALUES('private',?1,0)",
        [serde_json::to_string(&ws.requests[0]).unwrap()],
    )
    .unwrap();
    drop(old);
    let mut store = Store::open_in(root.path()).unwrap();
    assert_eq!(schema_version(&store.db).unwrap(), 3);
    assert!(store.sync_state().unwrap().is_none());
    let mut ws = store.load().unwrap();
    let folder = ws.folder_ids["Accounts/Users"].clone();
    assert_eq!(ws.folder_ids.len(), 3);
    assert_eq!(store.changes(None, 100).unwrap().len(), 23);
    assert_eq!(store.checkpoints().unwrap()[0].tab, "private");
    for n in 50..=74 {
        ws.requests[0].revision = n;
        ws.requests[0].url = format!("https://example.test/{n}");
        store.commit_saves(&ws, &[], &["list".into()]).unwrap();
    }
    ws.requests[0].name = "New title".into();
    store.save(&ws).unwrap();
    ws.requests[0].folder = "Empty".into();
    store.save(&ws).unwrap();
    let request = ws.requests.remove(0);
    ws.trash.push(model::Trashed {
        id: "trash".into(),
        requests: vec![request.clone()],
        ..Default::default()
    });
    store.save(&ws).unwrap();
    ws.trash.clear();
    ws.pending_purge.push(request.id.clone());
    store.save(&ws).unwrap();
    ws.pending_purge.clear();
    store.save(&ws).unwrap();
    drop(store);

    let mut store = Store::open_in(root.path()).unwrap();
    assert_eq!(store.revisions("list").unwrap().len(), 45);
    assert!(store.changes(None, 0).unwrap().is_empty());
    let mut all = Vec::<Change>::new();
    loop {
        let page = store.changes(all.last().map(|c| c.seq), 7).unwrap();
        if page.is_empty() {
            break;
        }
        assert!(page.len() <= 7);
        all.extend(page);
    }
    assert_eq!(all.len(), 52);
    assert!(all.windows(2).all(|pair| pair[0].seq > pair[1].seq));
    assert_eq!(
        all[..4]
            .iter()
            .map(|c| c.action.as_str())
            .collect::<Vec<_>>(),
        ["Purged", "Deleted", "Moved", "Renamed"]
    );
    assert!(
        all.iter()
            .any(|c| c.item_id == folder && c.action == "Baseline" && c.request.is_none())
    );
    for (n, c) in (30..=49).zip(all.iter().rev()) {
        let r = c.request.as_ref().unwrap();
        assert_eq!(r.id, "list");
        assert_eq!(r.revision, n);
        assert_eq!(c.saved_at, n as i64 + 100);
        assert_eq!(r.url, format!("https://example.test/{n}"));
    }
    let old = all.last().unwrap().request.clone().unwrap();
    ws.requests.push(old.clone());
    store.commit_saves(&ws, &[], &[old.id]).unwrap();
    assert_eq!(store.changes(None, 1).unwrap()[0].action, "Restored");
    assert_eq!(store.revisions("list").unwrap().len(), 46);
    assert_no_secret(root.path());
}

#[test]
fn v2_import_sanitizes_legacy_credentials_and_baselines_unversioned_and_trashed_requests() {
    let root = tempdir().unwrap();
    let mut ws = fixture();
    let mut deleted = ws.requests[0].clone();
    deleted.id = "trashed".into();
    ws.trash.push(model::Trashed {
        requests: vec![deleted],
        ..Default::default()
    });
    let old = legacy_store(root.path(), &ws, 2);
    let mut unsafe_draft = ws.requests[0].clone();
    unsafe_draft.id = "prior".into();
    unsafe_draft.auth_value = MARKER.into();
    old.execute(
        "INSERT INTO revisions VALUES('prior',2,100,?1)",
        [serde_json::to_string(&unsafe_draft).unwrap()],
    )
    .unwrap();
    drop(old);
    let mut store = Store::open_in(root.path()).unwrap();
    let mut ws = store.load().unwrap();
    let log = store.changes(None, 50).unwrap();
    let prior = log
        .iter()
        .find(|c| c.item_id == "prior")
        .unwrap()
        .request
        .as_ref()
        .unwrap();
    assert_eq!(prior.id, "prior");
    assert!(prior.unsafe_fields().is_empty());
    assert!(!serde_json::to_string(prior).unwrap().contains(MARKER));
    for id in ["list", "trashed"] {
        assert!(
            log.iter()
                .any(|c| c.item_id == id && c.action == "Baseline" && c.request.is_some())
        );
    }
    ws.requests.extend(ws.trash.remove(0).requests);
    store.save(&ws).unwrap();
    assert_eq!(store.changes(None, 1).unwrap()[0].action, "Restored");
}

#[test]
fn interrupted_v2_upgrade_keeps_legacy_rows_and_readable_backup() {
    let root = tempdir().unwrap();
    let ws = fixture();
    let old = legacy_store(root.path(), &ws, 2);
    old.execute(
        "INSERT INTO revisions VALUES('list',2,100,?1)",
        [serde_json::to_string(&ws.requests[0]).unwrap()],
    )
    .unwrap();
    old.execute_batch("CREATE TRIGGER interrupt BEFORE UPDATE ON workspace BEGIN SELECT RAISE(FAIL,'interrupted'); END;").unwrap();
    drop(old);
    assert!(
        Store::open_in(root.path())
            .err()
            .unwrap()
            .contains("interrupted")
    );
    let files: Vec<_> = fs::read_dir(root.path())
        .unwrap()
        .filter_map(|e| {
            let path = e.unwrap().path();
            (path.extension()?.to_str()? == "sqlite3").then_some(path)
        })
        .collect();
    assert_eq!(files.len(), 2);
    for file in files {
        let db = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(schema_version(&db).unwrap(), 2);
        assert_eq!(
            db.query_row("SELECT count(*) FROM revisions", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert!(db.prepare("SELECT * FROM change_history").is_err());
        assert!(db.prepare("SELECT * FROM sync_state").is_err());
        assert_eq!(read_snapshot(&db).unwrap().unwrap().requests, ws.requests);
    }
}

#[test]
fn folder_rename_and_move_do_not_rewrite_child_history_or_log_private_values() {
    let root = tempdir().unwrap();
    let mut store = Store::open_in(root.path()).unwrap();
    let mut ws = fixture();
    store.save(&ws).unwrap();
    let before = store.changes(None, 100).unwrap().len();
    ws.requests[0].revision += 1;
    ws.tabs.clear();
    ws.history.clear();
    store.commit_saves(&ws, &[], &["list".into()]).unwrap();
    assert_eq!(store.changes(None, 100).unwrap().len(), before);
    for (old, new) in [("Accounts", "Renamed"), ("Accounts/Users", "Renamed/Users")] {
        let id = ws.folder_ids.remove(old).unwrap();
        ws.folder_ids.insert(new.into(), id);
        *ws.folders.iter_mut().find(|p| *p == old).unwrap() = new.into();
    }
    ws.requests[0].folder = "Renamed/Users".into();
    store.save(&ws).unwrap();
    assert_eq!(store.changes(None, 1).unwrap()[0].action, "Renamed");
    let folder = ws.folder_ids.remove("Renamed/Users").unwrap();
    ws.folder_ids.insert("Empty/Users".into(), folder);
    ws.folders[1] = "Empty/Users".into();
    ws.requests[0].folder = "Empty/Users".into();
    store.save(&ws).unwrap();
    let changes = store.changes(None, 100).unwrap();
    assert_eq!(changes.len(), before + 2);
    assert_eq!(changes[0].action, "Moved");
    assert_eq!(changes[0].item_id, "users");
    ws.environments[0].variables[0].value = "private-variable".into();
    ws.remember = false;
    ws.folder_details
        .entry("Empty".into())
        .or_default()
        .variables
        .push(("k".into(), "private-variable".into()));
    store.save(&ws).unwrap();
    let private = store.changes(None, 3).unwrap();
    assert_eq!(private.len(), 3);
    assert!(
        private
            .iter()
            .all(|c| c.request.is_none() && !c.name.contains("private-variable"))
    );
    assert_eq!(store.changes(None, 100).unwrap().len(), before + 5);
    assert_no_secret(root.path());
}

#[test]
fn saved_example_actions_stay_local_and_survive_restart_without_send_history() {
    let root = tempdir().unwrap();
    let mut store = Store::open_in(root.path()).unwrap();
    let mut ws = fixture();
    ws.remember = false;
    let original = r#"{"queue":[1]}"#;
    store.commit_sync(&ws, &[], &[], original).unwrap();
    store.record_example("Created").unwrap();
    store.record_example("Deleted").unwrap();
    drop(store);

    let store = Store::open_in(root.path()).unwrap();
    let changes = store.changes(None, 2).unwrap();
    assert_eq!(changes[0].action, "Deleted");
    assert_eq!(changes[1].action, "Created");
    for change in changes {
        assert_eq!(change.item_id, "example");
        assert_eq!(change.name, "Saved example");
        assert!(change.request.is_none());
    }
    assert!(store.revisions("example").unwrap().is_empty());
    assert!(store.load().unwrap().history.is_empty());
    assert_eq!(store.sync_state().unwrap().as_deref(), Some(original));
}

#[test]
fn saved_example_actions_reject_private_text_without_echoing_or_storing_it() {
    let root = tempdir().unwrap();
    let mut store = Store::open_in(root.path()).unwrap();
    let error = store
        .record_example(&format!("Created {MARKER}"))
        .unwrap_err();
    assert!(!error.contains(MARKER));
    assert!(store.record_example("Private").is_err());
    assert!(store.changes(None, 1).unwrap().is_empty());
    assert_no_secret(root.path());
}

#[test]
fn sync_and_history_commit_with_the_snapshot_and_checkpoint_clear_or_not_at_all() {
    let root = tempdir().unwrap();
    let mut store = Store::open_in(root.path()).unwrap();
    let mut ws = fixture();
    let original = r#"{ "queue": [1] }"#;
    store.commit_sync(&ws, &[], &[], original).unwrap();
    store.save(&ws).unwrap();
    assert_eq!(store.sync_state().unwrap().as_deref(), Some(original));
    let before = store.changes(None, 100).unwrap().len();
    ws.requests[0].url = "https://example.test/offline".into();
    store.checkpoint("private", &ws.requests[0]).unwrap();
    assert!(
        store
            .commit_sync(&ws, &["private".into()], &["list".into()], "invalid JSON")
            .is_err()
    );
    assert_eq!(store.changes(None, 100).unwrap().len(), before);
    assert_eq!(store.load().unwrap().requests, fixture().requests);
    assert_eq!(store.checkpoints().unwrap()[0].request, ws.requests[0]);
    assert_eq!(store.sync_state().unwrap().as_deref(), Some(original));
    let next = r#"{"queue":[1,2]}"#;
    store
        .commit_sync(&ws, &["private".into()], &["list".into()], next)
        .unwrap();
    drop(store);
    let store = Store::open_in(root.path()).unwrap();
    assert_eq!(store.sync_state().unwrap().as_deref(), Some(next));
    assert!(store.checkpoints().unwrap().is_empty());
    assert_eq!(store.changes(None, 100).unwrap().len(), before + 1);
    assert_eq!(
        store.changes(None, 1).unwrap()[0].request.as_ref(),
        Some(&ws.requests[0])
    );
    assert_no_secret(root.path());
}

#[test]
fn recovery_migrates_v1_and_clear_is_atomic_and_final() {
    let root = tempdir().unwrap();
    let mut ws = fixture();
    drop(legacy_store(root.path(), &ws, 1));
    let mut store = Store::open_in(root.path()).unwrap();
    assert_eq!(store.load().unwrap().requests, ws.requests);
    let mut draft = ws.requests[0].clone();
    draft.name = "edited".into();
    store.checkpoint("a", &draft).unwrap();
    drop(store);
    let mut store = Store::open_in(root.path()).unwrap();
    assert_eq!(store.checkpoints().unwrap()[0].request, draft);
    store.db.execute_batch("CREATE TRIGGER reject AFTER DELETE ON checkpoints BEGIN SELECT RAISE(FAIL,'interrupted'); END;").unwrap();
    ws.requests[0] = draft.clone();
    assert!(store.commit(&ws, &["a".into()]).is_err());
    assert_eq!(store.load().unwrap().requests[0].name, "List users");
    assert_eq!(store.checkpoints().unwrap()[0].request, draft);
    store.db.execute_batch("DROP TRIGGER reject;").unwrap();
    store.commit(&ws, &["a".into()]).unwrap();
    store.checkpoint("a", &draft).unwrap();
    assert!(store.checkpoints().unwrap().is_empty());
    assert_eq!(store.load().unwrap().requests[0], draft);
}

#[test]
fn recovery_scrubs_unsafe_fields_and_is_workspace_local() {
    let root = tempdir().unwrap();
    let mut store = Store::open_in(root.path()).unwrap();
    let mut http = Request {
        auth: Auth::Bearer,
        auth_value: MARKER.into(),
        body: MARKER.into(),
        headers: vec![Row {
            key: "x-safe".into(),
            value: format!("ok\nAuthorization: {MARKER}"),
            ..Default::default()
        }],
        ..Default::default()
    };
    http.set_url(format!("https://user:{MARKER}@host/?token={MARKER}"));
    store.checkpoint("http", &http).unwrap();
    let ws = Request {
        protocol: Some(model::Protocol {
            kind: model::ProtocolKind::WebSocket { binary: false },
            endpoint: format!("ws://host?{{{{key}}}}={MARKER}"),
            headers: format!("x-test: ok\ncookie: {MARKER}"),
            timeout: "10".into(),
            auth: Default::default(),
            message: "template".into(),
        }),
        method: "WS".into(),
        ..Default::default()
    };
    store.checkpoint("ws", &ws).unwrap();
    drop(store);
    let store = Store::open_in(root.path()).unwrap();
    let rows = store.checkpoints().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|c| c.omitted));
    assert_eq!(
        rows[1].request.protocol.as_ref().unwrap().message,
        "template"
    );
    assert_no_secret(root.path());
    let other = tempdir().unwrap();
    assert!(
        Store::open_in(other.path())
            .unwrap()
            .checkpoints()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn failed_sql_write_rolls_back() {
    let root = tempdir().unwrap();
    let mut store = Store::open_in(root.path()).unwrap();
    let mut ws = fixture();
    store.save(&ws).unwrap();
    store.db.execute_batch(
        "CREATE TRIGGER reject AFTER UPDATE ON workspace BEGIN SELECT RAISE(FAIL,'interrupted'); END;",
    ).unwrap();
    ws.timeout = 42;
    assert!(store.save(&ws).is_err());
    assert_eq!(store.load().unwrap().timeout, 20);
}

#[test]
fn explicit_versions_are_atomic_deduplicated_and_unbounded_per_request() {
    let root = tempdir().unwrap();
    let mut store = Store::open_in(root.path()).unwrap();
    let mut ws = fixture();
    ws.requests.push(Request {
        id: "other".into(),
        revision: 1,
        ..Default::default()
    });
    assert!(store.revisions("list").unwrap().is_empty());
    store
        .commit_saves(&ws, &[], &["list".into(), "other".into()])
        .unwrap();
    ws.requests[0].name = "Metadata".into();
    ws.requests[0].revision += 1;
    store.commit_saves(&ws, &[], &["list".into()]).unwrap();
    assert_eq!(store.revisions("list").unwrap().len(), 1);
    for i in 4..=26 {
        ws.requests[0].revision = i;
        ws.requests[0].url = format!("https://example.test/{i}");
        store.commit_saves(&ws, &[], &["list".into()]).unwrap();
    }
    drop(store);
    let mut store = Store::open_in(root.path()).unwrap();
    let versions = store.revisions("list").unwrap();
    assert_eq!(versions.len(), 24);
    assert_eq!(versions[0].request.revision, 26);
    assert!(versions[0].saved_at > 0);
    assert_eq!(versions[23].request.revision, 2);
    assert_eq!(store.revisions("other").unwrap().len(), 1);
    store.checkpoint("tab", &ws.requests[0]).unwrap();
    store.db.execute_batch("CREATE TRIGGER reject AFTER INSERT ON change_history BEGIN SELECT RAISE(FAIL,'interrupted'); END;").unwrap();
    ws.requests[0].revision += 1;
    ws.requests[0].url = "https://example.test/interrupted".into();
    assert!(
        store
            .commit_saves(&ws, &["tab".into()], &["list".into()])
            .is_err()
    );
    assert_eq!(store.checkpoints().unwrap().len(), 1);
    assert_eq!(store.revisions("list").unwrap()[0].request.revision, 26);
    assert_eq!(store.load().unwrap().requests[0].revision, 26);
    assert_no_secret(root.path());
}

#[test]
fn trash_survives_restart_validates_credentials_and_keeps_versions_after_purge() {
    let root = tempdir().unwrap();
    let mut store = Store::open_in(root.path()).unwrap();
    let mut ws = fixture();
    store.commit_saves(&ws, &[], &["list".into()]).unwrap();
    ws.trash.push(model::Trashed {
        id: "removed".into(),
        requests: std::mem::take(&mut ws.requests),
        ..Default::default()
    });
    store.save(&ws).unwrap();
    drop(store);
    let mut store = Store::open_in(root.path()).unwrap();
    let mut ws = store.load().unwrap();
    assert!(ws.hidden("list"));
    assert_eq!(store.revisions("list").unwrap().len(), 1);
    ws.trash[0].requests[0].auth_value = MARKER.into();
    assert!(store.save(&ws).is_err());
    assert_no_secret(root.path());
    ws.trash.clear();
    ws.pending_purge.push("list".into());
    store.save(&ws).unwrap();
    assert_eq!(store.revisions("list").unwrap().len(), 1);
    assert_eq!(store.load().unwrap().pending_purge, ["list"]);
}

#[test]
fn history_respects_retention_settings() {
    let root = tempdir().unwrap();
    let mut store = Store::open_in(root.path()).unwrap();
    let mut ws = fixture();
    ws.history = (0..507)
        .rev()
        .map(|time| History {
            time,
            ..History::default()
        })
        .collect();
    store.save(&ws).unwrap();
    let saved = store.load().unwrap();
    assert_eq!(saved.history.len(), HISTORY_LIMIT);
    assert_eq!(saved.history[0].time, 506);
    ws.remember = false;
    store.save(&ws).unwrap();
    assert!(store.load().unwrap().history.is_empty());
}

#[test]
fn unsupported_schema_and_invalid_snapshots_never_reset_to_defaults() {
    let root = tempdir().unwrap();
    {
        let store = Store::open_in(root.path()).unwrap();
        store
            .db
            .execute_batch("INSERT INTO workspace VALUES(1, 'false');")
            .unwrap();
        assert!(store.load().is_err());
        store.db.execute_batch("PRAGMA user_version = 20;").unwrap();
    }
    assert!(Store::open_in(root.path()).is_err());
    let db = Connection::open(root.path().join(DB_NAME)).unwrap();
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 20);
}

#[test]
fn folder_auth_round_trips_and_no_auth_blocks_inheritance() {
    let root = tempdir().unwrap();
    let dir = root.path().join("profile");
    let mut ws = fixture();
    ws.folder_auth.insert(
        "Accounts".into(),
        FolderAuth {
            scheme: Auth::Bearer,
            key: String::new(),
            value: "{{api_token}}".into(),
        },
    );
    ws.folder_auth
        .insert("Accounts/Users".into(), FolderAuth::default());
    {
        let mut store = Store::open_in(&dir).unwrap();
        store.save(&ws).unwrap();
    }
    assert_no_secret(&dir);
    ws.environments[1].variables[0].value.clear();
    let loaded = Store::open_in(&dir).unwrap().load().unwrap();
    assert_eq!(loaded.folder_auth, ws.folder_auth);
    assert_eq!(
        loaded.inherited_auth("Accounts/Users").unwrap().1.scheme,
        Auth::None
    );
    assert!(loaded == ws);
}

#[test]
fn folder_auth_literal_credentials_block_save_and_preserve_snapshot() {
    let root = tempdir().unwrap();
    let mut store = Store::open_in(root.path()).unwrap();
    let mut ws = fixture();
    store.save(&ws).unwrap();
    ws.environments[1].variables[0].value.clear();
    let prior = store.load().unwrap();
    assert!(prior == ws);
    let invalid = [
        FolderAuth {
            scheme: Auth::Bearer,
            key: String::new(),
            value: MARKER.into(),
        },
        FolderAuth {
            scheme: Auth::Bearer,
            key: "literal".into(),
            value: "{{api_token}}".into(),
        },
        FolderAuth {
            scheme: Auth::Basic,
            key: "literal-user".into(),
            value: "{{api_token}}".into(),
        },
        FolderAuth {
            scheme: Auth::Basic,
            key: "{{api_token}}".into(),
            value: MARKER.into(),
        },
        FolderAuth {
            scheme: Auth::Header,
            key: "X-Api-Key".into(),
            value: MARKER.into(),
        },
        FolderAuth {
            scheme: Auth::Query,
            key: " ".into(),
            value: "{{api_token}}".into(),
        },
        FolderAuth {
            scheme: Auth::None,
            key: String::new(),
            value: "{{api_token}}".into(),
        },
        FolderAuth {
            scheme: Auth::Inherit,
            key: String::new(),
            value: MARKER.into(),
        },
    ];
    for auth in invalid {
        let mut bad = prior.clone();
        bad.folder_auth.insert("Accounts".into(), auth);
        let msg = store.save(&bad).unwrap_err();
        assert!(!msg.contains(MARKER) && !msg.contains("literal-user"));
        assert!(store.load().unwrap() == prior);
    }
    assert_no_secret(root.path());
}
