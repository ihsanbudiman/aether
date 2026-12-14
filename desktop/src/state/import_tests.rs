use super::{Dialog, State, tests::workspace};
use serde_json::json;

fn runtime(s: State) -> rune::Runtime<State> {
    let mut rt = rune::Runtime::new(s, crate::view, (760., 540.), rune::Env::new(true, 2.));
    for &font in rune_theme_opencode::FONTS {
        rt.add_font(font);
    }
    let (sans, mono) = rune_theme_opencode::FAMILIES;
    rt.set_font_families(sans, mono);
    rt.set_system_reduced_motion(true);
    rt.frame(1. / 60.);
    rt
}

fn fits(rt: &rune::Runtime<State>, key: &str) {
    let [x, y, w, h] = rt
        .elements()
        .iter()
        .find(|e| e.key.as_deref() == Some(key))
        .unwrap()
        .rect;
    assert!(
        x >= 0. && y >= 0. && x + w <= 760. && y + h <= 540. && w > 0. && h > 0.,
        "{key} {x} {y} {w} {h}"
    );
}

#[test]
fn large_review_bounds_rows_and_commits_every_page() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = workspace();
    s.start_worker(storage::Store::open_dir(dir.path()).unwrap());
    let mut items = vec![json!({"name":"Ping","request":{"url":"https://example.test"}}); 2000];
    items.extend((0..2000).map(|i| json!({"name":format!("Folder {i}"),"item":[]})));
    s.import_text(json!({"info":{"name":"API"},"item":items}).to_string());
    assert_eq!(s.dialog, Dialog::Preview);
    let p = s.preview.as_ref().unwrap();
    assert_eq!(p.warnings.len(), 1999);
    assert_eq!(p.requests[1999].name, "Ping (2000)");
    let ids = p.folder_ids.clone();
    let mut requests = p.requests.clone();
    for r in &mut requests {
        r.revision = 1;
    }
    let mut rt = runtime(s);
    for key in [
        "dialog-cancel",
        "dialog-confirm",
        "import-next",
        "warning-0",
    ] {
        fits(&rt, key);
    }
    let rows = rt
        .elements()
        .iter()
        .filter(|e| {
            e.key.as_deref().is_some_and(|key| {
                key.starts_with("warning-")
                    || key.starts_with("import-item-")
                    || key.starts_with("preview-folder-")
            })
        })
        .count();
    assert_eq!(rows, 50);
    rt.click("import-next");
    fits(&rt, "warning-50");
    rt.click("import-previous");
    fits(&rt, "warning-0");
    rt.update(|s, _| assert!(s.ws.requests.is_empty()));
    rt.click("import-requests");
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("import-item-0"))
    );
    rt.click("import-next");
    fits(&rt, "import-item-1");
    rt.click("import-last");
    fits(&rt, "preview-folder-1951");
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("preview-folder-2000"))
    );
    assert!(rt.duplicate_keys().is_empty());
    rt.click("dialog-confirm");
    let mut worker = None;
    rt.update(|s, _| {
        assert_eq!(s.dialog, Dialog::None);
        assert_eq!(s.tab().request.id, requests[0].id);
        worker = s.worker.take();
    });
    let worker = worker.unwrap();
    worker.flush().unwrap();
    worker.close();
    let saved = storage::Store::open_dir(dir.path())
        .unwrap()
        .load()
        .unwrap();
    assert_eq!(saved.requests.len(), requests.len());
    assert!(saved.requests == requests);
    assert_eq!(saved.folders.len(), 2002);
    assert!(
        ids.iter()
            .all(|(path, id)| saved.folder_ids.get(path) == Some(id))
    );
}

#[test]
fn loose_workspace_requests_never_merge_with_existing_or_imported_roots() {
    let mut s = workspace();
    s.add_folder("Imported");
    s.ws.requests.push(model::Request {
        id: "existing".into(),
        ..Default::default()
    });
    let request = json!({"url":"https://example.test"});
    s.import_text(json!({"info":{"_rune_workspace":true},"event":[{"listen":"test","script":{"exec":["synthetic()"]}}],"item":[
        {"name":"Imported","item":[]},
        {"name":"Imported","item":[]},
        {"name":"A","id":"existing","request":request},
        {"name":"A (2)","request":request},
        {"name":"A","request":request},
        {"name":"A (2)","request":request},
        {"name":"A","request":request}
    ]}).to_string());
    let p = s.preview.as_ref().unwrap();
    assert_eq!(
        p.folders,
        ["Imported (2)", "Imported (2) (2)", "Imported (3)"]
    );
    assert!(p.requests.iter().all(|r| r.folder == "Imported (3)"
        && r.id != "existing"
        && r.pre_script.is_empty()
        && r.post_script.is_empty()));
    assert!(p.warnings.iter().any(|w| w.contains("scripts")));
    assert_eq!(
        p.requests
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>(),
        ["A", "A (2)", "A (3)", "A (2) (2)", "A (4)"]
    );
}

#[test]
fn environment_review_clears_secrets_and_cancel_resets_paging_for_curl() {
    let mut s = workspace();
    let mut values = (0..2000)
        .map(|i| json!({"key":format!("var{i}"),"value":i}))
        .collect::<Vec<_>>();
    values.push(json!({"key":"token","type":"secret","value":"synthetic"}));
    s.import_text(json!({"name":"Demo","values":values}).to_string());
    let mut rt = runtime(s);
    rt.click("import-next");
    fits(&rt, "import-var-49");
    rt.update(|s, _| {
        let vars = &s
            .preview
            .as_ref()
            .unwrap()
            .environment
            .as_ref()
            .unwrap()
            .variables;
        assert_eq!(vars.len(), 2001);
        assert!(vars[2000].secret && vars[2000].value.is_empty());
    });
    rt.click("dialog-cancel");
    rt.update(|s, _| {
        assert_eq!(s.ws.environments.len(), 2);
        s.import();
    });
    rt.frame(1. / 60.);
    fits(&rt, "import-text");
    rt.click("import-text");
    rt.paste("curl https://example.test/a https://example.test/b");
    rt.frame(1. / 60.);
    rt.click("dialog-confirm");
    rt.update(|s, _| {
        assert_eq!(s.import_page, 0);
        assert_eq!(s.dialog, Dialog::Preview);
    });
    rt.click("dialog-confirm");
    rt.update(|s, _| {
        assert_eq!(s.tabs.len(), 3);
        assert!(s.tabs[1..].iter().all(|t| t.dirty));
        assert!(s.ws.requests.is_empty() && s.network.is_none());
    });
}

#[test]
fn openapi_limit_keeps_all_operations_available_before_confirmation() {
    let mut s = workspace();
    let mut paths = serde_json::Map::new();
    for i in 0..2000 {
        paths.insert(format!("/pets/{i}"), json!({"get":{"summary":"Get pet"}}));
    }
    let document = json!({"openapi":"3.1.0","info":{"title":"Pets"},"paths":paths});
    s.import_text(document.to_string());
    let p = s.preview.as_ref().unwrap();
    assert_eq!(p.requests.len(), 2000);
    assert_eq!(p.requests[1999].name, "Get pet (2000)");
    let mut rt = runtime(s);
    rt.click("import-last");
    fits(&rt, "dialog-confirm");
    rt.click("import-first");
    rt.click("dialog-cancel");
    rt.update(|s, _| {
        assert!(s.ws.requests.is_empty() && s.preview.is_none() && s.network.is_none());
    });
}

#[test]
fn folder_only_import_persists_without_opening_a_request() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = workspace();
    s.start_worker(storage::Store::open_dir(dir.path()).unwrap());
    s.import_text(
        json!({"info":{"name":"Empty"},"item":[{"name":"Nested","item":[]}]}).to_string(),
    );
    s.finish_import();
    assert_eq!(s.config().unwrap().path, "Empty");
    assert!(s.flush());
    s.worker.take().unwrap().close();
    let saved = storage::Store::open_dir(dir.path())
        .unwrap()
        .load()
        .unwrap();
    assert!(saved.requests.is_empty());
    assert_eq!(saved.folders, ["My collection", "Empty", "Empty/Nested"]);
    assert!(saved.folder_ids.contains_key("Empty/Nested"));
}
