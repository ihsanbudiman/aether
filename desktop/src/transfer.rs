use crate::{State, state::Dialog};
use model::{
    Workspace,
    interchange::{self, Preview},
};
use std::{
    collections::{BTreeMap, HashSet},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
};

fn remap<T>(map: &mut BTreeMap<String, T>, rename: &impl Fn(&str) -> String) {
    *map = std::mem::take(map)
        .into_iter()
        .map(|(k, v)| (rename(&k), v))
        .collect();
}

pub fn prepare(ws: &Workspace, p: &mut Preview) -> Result<(), &'static str> {
    if let Some(env) = &mut p.environment {
        let used: HashSet<_> = ws
            .environments
            .iter()
            .map(|e| e.name.to_lowercase())
            .collect();
        let base = env.name.clone();
        let mut n = 1;
        while used.contains(&env.name.to_lowercase()) {
            n += 1;
            env.name = format!("{base} ({n})");
        }
        if n > 1 {
            p.warnings.push(format!(
                "Environment already exists. Importing as {}.",
                env.name
            ));
        }
        return Ok(());
    }
    if p.folders.is_empty() {
        return Ok(());
    }
    let mut used: HashSet<_> = ws
        .folders
        .iter()
        .chain(ws.requests.iter().map(|r| &r.folder))
        .map(|path| path.split('/').next().unwrap_or_default().to_string())
        .collect();
    let mut roots = BTreeMap::new();
    for path in &p.folders {
        if path.split('/').count() > 32
            || path.split('/').any(|part| {
                matches!(part.trim(), "" | "." | "..") || part.contains(char::is_control)
            })
        {
            return Err("Invalid folder path or more than 32 nested levels.");
        }
        let old = path.split('/').next().unwrap();
        if roots.contains_key(old) {
            continue;
        }
        let mut new = old.to_owned();
        let mut n = 1;
        while !used.insert(new.clone()) {
            n += 1;
            new = format!("{old} ({n})");
        }
        if n > 1 {
            p.warnings
                .push(format!("Collection already exists. Importing as {new}."));
        }
        roots.insert(old.to_owned(), new);
    }
    let rename = |path: &str| {
        let root = path.split('/').next().unwrap();
        format!(
            "{}{}",
            roots.get(root).map_or(root, String::as_str),
            &path[root.len()..]
        )
    };
    for f in &mut p.folders {
        *f = rename(f);
    }
    remap(&mut p.folder_ids, &rename);
    remap(&mut p.folder_auth, &rename);
    remap(&mut p.folder_details, &rename);
    if p.folder_auth.values().any(|a| !a.valid()) {
        return Err("Replace collection credentials with variable references.");
    }
    let mut ids: HashSet<_> = ws
        .folder_ids
        .values()
        .chain(ws.requests.iter().map(|r| &r.id))
        .chain(ws.trash.iter().flat_map(|entry| {
            entry
                .folder_ids
                .values()
                .chain(entry.requests.iter().map(|r| &r.id))
        }))
        .chain(&ws.pending_purge)
        .cloned()
        .collect();
    let mut unique = |id: &mut String| {
        while id.is_empty() || !ids.insert(id.clone()) {
            *id = model::id();
        }
    };
    for id in p.folder_ids.values_mut() {
        unique(id);
    }
    let mut examples = std::mem::take(&mut p.examples);
    for r in &mut p.requests {
        r.folder = rename(&r.folder);
        let linked = examples.remove(&r.id);
        unique(&mut r.id);
        if let Some(rows) = linked {
            p.examples.insert(r.id.clone(), rows);
        }
    }
    Ok(())
}

impl State {
    pub fn export_environment(&mut self) {
        let Some(env) = self.ws.environments.get(self.ws.selected) else {
            return self.notify("Select an environment first.");
        };
        let json = interchange::postman_environment(env);
        self.show(Dialog::ExportEnvironment);
        self.detail = json;
        self.check = true;
    }
    pub fn export_postman_request(&mut self) {
        self.export();
        if self.dialog == Dialog::Export {
            self.check = true;
        }
    }
    pub fn export(&mut self) {
        if self.tab().grpc.is_some() {
            self.dismiss();
            return self.notify("Request export supports HTTP only.");
        }
        if !crate::editor::valid_graphql(self.tab()) {
            return self.notify("Fix GraphQL variables before exporting.");
        }
        self.show(Dialog::Export);
        self.input = interchange::curl_for_workspace(&self.ws, &self.tab().request);
        self.refresh_export();
    }
    pub fn export_collection(&mut self, path: &str) {
        if self.ws.requests.iter().any(|r| {
            r.protocol.is_some()
                && (path.is_empty()
                    || r.folder == path
                    || r.folder
                        .strip_prefix(path)
                        .is_some_and(|tail| tail.starts_with('/')))
        }) {
            self.dismiss();
            return self.notify("This subtree contains gRPC or WebSocket requests. Select an HTTP-only folder to export.");
        }
        self.show(Dialog::Export);
        self.target = path.to_owned();
        self.check = true;
        self.refresh_export();
    }
    pub fn refresh_export(&mut self) {
        use interchange::ExportScope;
        let draft = &self.tab().request;
        let (scope, path) = if self.target.is_empty() {
            (
                ExportScope::Draft(draft),
                draft.folder.split('/').next().filter(|f| !f.is_empty()),
            )
        } else {
            (
                ExportScope::Folder(&self.target),
                Some(self.target.as_str()),
            )
        };
        if self.include_examples {
            let ws = scope.snapshot(&self.ws);
            let path = path.map(str::to_owned);
            crate::responses::prepare_export(self, ws, path);
        } else {
            self.detail = if self.target.is_empty() {
                interchange::postman_workspace(&scope.snapshot(&self.ws), path)
            } else {
                interchange::postman_workspace(&self.ws, path)
            };
            self.responses.cancel_export();
        }
    }
}
pub fn pick(s: &mut State, save: Option<&str>) -> Option<PathBuf> {
    choose_path(save).unwrap_or_else(|e| {
        s.notify(e);
        None
    })
}
#[cfg(target_os = "macos")]
const PICKER: &str = r#"on run argv
    try
        if (count of argv) is 0 then
            set picked to choose file
        else
            set picked to choose file name default name (item 1 of argv)
        end if
        return POSIX path of picked
    on error number -128
        return ""
    end try
end run"#;

#[cfg(target_os = "macos")]
pub(crate) fn choose_path(save: Option<&str>) -> Result<Option<PathBuf>, &'static str> {
    const ERROR: &str = "Could not open the macOS file dialog.";
    let out = Command::new("/usr/bin/osascript")
        .args(["-e", PICKER])
        .args(save)
        .output()
        .map_err(|_| ERROR)?;
    if !out.status.success() {
        return Err(ERROR);
    }
    let output = std::str::from_utf8(&out.stdout).map_err(|_| ERROR)?;
    let path = output.strip_suffix('\n').ok_or(ERROR)?;
    if path.is_empty() {
        return Ok(None);
    }
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return Err(ERROR);
    }
    Ok(Some(path))
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn choose_path(save: Option<&str>) -> Result<Option<PathBuf>, &'static str> {
    let mut cmd = Command::new("zenity");
    cmd.arg("--file-selection");
    if let Some(filename) = save {
        cmd.arg("--save").arg(format!("--filename={filename}"));
    }
    match cmd.output() {
        Ok(out) if out.status.success() => Ok(String::from_utf8(out.stdout)
            .ok()
            .map(|v| PathBuf::from(v.trim_end_matches('\n')))),
        Ok(out) if out.status.code() == Some(1) => Ok(None),
        _ => Err("File picker unavailable. Use copy and paste, or install Zenity."),
    }
}
pub fn choose_import(s: &mut State) {
    let Some(path) = pick(s, None) else {
        return;
    };
    let mut input = String::new();
    if !path.is_file()
        || std::fs::File::open(path)
            .and_then(|f| f.take(8 * 1024 * 1024 + 1).read_to_string(&mut input))
            .is_err()
    {
        return s.notify("Select a readable UTF-8 text file.");
    }
    if input.len() > 8 * 1024 * 1024 {
        return s.notify("Select a file of 8 MiB or less.");
    }
    s.input = input;
    s.fields.clear();
    s.parse_import();
}
pub(crate) fn create_export(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.create_new(true).write(true).open(path)
}

pub fn save_file(s: &mut State) {
    if s.check && s.responses.exporting() {
        return;
    }
    let Some(path) = pick(
        s,
        Some(if s.dialog == Dialog::ExportEnvironment {
            "environment.postman_environment.json"
        } else if s.check {
            "collection.postman_collection.json"
        } else {
            "request.curl"
        }),
    ) else {
        return;
    };
    let text = if s.check { &s.detail } else { &s.input };
    let Ok(mut file) = create_export(&path) else {
        return s.notify("Choose an unused filename in a writable directory.");
    };
    if file
        .write_all(text.as_bytes())
        .and_then(|_| file.sync_all())
        .is_err()
    {
        let _ = std::fs::remove_file(path);
        return s.notify("Unable to write the export.");
    }
    s.notify("Export saved.");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn openapi_import_previews_a_separate_collection_without_saving_or_sending() {
        let mut s = State::default();
        s.ws.folders.push("Pets".into());
        let input = serde_json::json!({
            "openapi":"3.1.0", "info":{"title":"Pets"},
            "paths":{"/pets":{
                "get":{"summary":"Pets"},
                "post":{"summary":"Pets"}
            }}
        });
        s.import_text(input.to_string());
        assert_eq!(s.dialog, Dialog::Preview);
        let p = s.preview.as_ref().unwrap();
        assert_eq!(p.folders, ["Pets (2)"]);
        assert!(p.folder_ids.contains_key("Pets (2)"));
        assert_eq!(p.requests.len(), 2);
        assert!(p.requests.iter().all(|r| r.folder == "Pets (2)"));
        assert_ne!(p.requests[0].name, p.requests[1].name);
        assert!(p.warnings.iter().any(|w| w.contains("base_url")));
        s.dismiss();
        assert!(s.preview.is_none());
        assert!(s.ws.requests.is_empty() && s.ws.history.is_empty());
        assert!(!s.ws.folders.contains(&"Pets (2)".to_string()));
    }

    #[test]
    fn environment_export_and_preview_are_isolated_from_existing_data() {
        let mut s = State::default();
        s.ws.environments[0].variables.push(model::Variable {
            name: "unrelated".into(),
            value: "other-env".into(),
            ..Default::default()
        });
        s.ws.environments[1].variables.push(model::Variable {
            name: "host".into(),
            value: "api.test".into(),
            ..Default::default()
        });
        s.export_environment();
        assert_eq!(s.dialog, Dialog::ExportEnvironment);
        assert!(!s.detail.contains("other-env"));
        s.import_text(s.detail.clone());
        assert_eq!(s.dialog, Dialog::Preview);
        let env = s.preview.as_ref().unwrap().environment.as_ref().unwrap();
        assert_eq!(env.name, "Local (2)");
        assert_eq!(env.variables[0].value, "api.test");
        s.dismiss();
        assert_eq!(s.ws.environments.len(), 2);
        assert_eq!(s.ws.selected, 1);
    }
    #[test]
    fn sidebar_export_opens_postman_for_the_selected_scope() {
        let mut s = State::default();
        s.new_tab();
        s.tab_mut().request.name = "Draft".into();
        s.ws.requests.push(model::Request {
            folder: "API/Sub".into(),
            name: "Saved".into(),
            ..Default::default()
        });
        s.show(Dialog::ExportPicker);
        s.export_collection("API");
        assert_eq!(s.dialog, Dialog::Export);
        assert!(s.check && s.detail.contains("Saved") && !s.detail.contains("Draft"));
        s.show(Dialog::ExportPicker);
        s.export_postman_request();
        assert_eq!(s.dialog, Dialog::Export);
        assert!(s.check && s.detail.contains("Draft") && !s.detail.contains("Saved"));
        assert!(s.input.starts_with("curl"));
    }
    #[test]
    fn request_export_excludes_siblings_and_other_collections() {
        let mut s = State::default();
        s.new_tab();
        s.tab_mut().request.name = "only this".into();
        for path in ["Other", "My collection"] {
            s.ws.requests.push(model::Request {
                folder: path.into(),
                name: "private sibling".into(),
                ..Default::default()
            });
        }
        s.export();
        assert!(!s.detail.contains("private sibling"));
        assert!(s.detail.contains("only this"));
    }
    #[test]
    fn exporting_one_draft_omits_variables_used_by_sibling_credentials() {
        let mut s = State::default();
        s.new_tab();
        s.tab_mut().request.folder = "API/Users".into();
        s.tab_mut().request.name = "Active draft".into();
        s.ws.folders = ["API", "API/Users", "API/Admin"].map(str::to_owned).into();
        s.ws.folder_details
            .entry("API".into())
            .or_default()
            .variables = vec![
            ("pin".into(), "private-marker".into()),
            ("host".into(), "loopback.test".into()),
        ];
        s.ws.requests.push(model::Request {
            name: "Private sibling".into(),
            folder: "API/Admin".into(),
            auth: model::Auth::Bearer,
            auth_value: "{{pin}}".into(),
            ..Default::default()
        });
        s.export_postman_request();
        assert!(s.detail.contains("Active draft"));
        assert!(s.detail.contains("loopback.test"));
        assert!(!s.detail.contains("Private sibling"));
        assert!(!s.detail.contains("private-marker"));
    }

    #[test]
    fn import_does_not_merge_credentials_or_example_links() {
        let mut ws = Workspace::default();
        ws.folders.push("API".into());
        let mut p=interchange::parse(r#"{"info":{"name":"API"},"item":[{"name":"sub","item":[{"name":"get","request":{"url":"https://localhost"}}]}]}"#).unwrap();
        let r = &p.requests[0];
        p.examples
            .insert(r.id.clone(), vec![serde_json::json!({"code":200})]);
        ws.requests.push(r.clone());
        ws.folder_ids = p.folder_ids.clone();
        prepare(&ws, &mut p).unwrap();
        assert_eq!(p.requests[0].folder, "API (2)/sub");
        assert!(p.examples.contains_key(&p.requests[0].id));
        assert_ne!(ws.requests[0].id, p.requests[0].id);
        assert_ne!(ws.folder_ids["API"], p.folder_ids["API (2)"]);
    }
}
