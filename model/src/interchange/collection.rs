//! Preserve Postman's collection boundary instead of flattening the folder tree.
use super::{
    BTreeMap, BTreeSet, PostmanWalker, Preview, Value, auth_json, description_to_string, json,
    postman_request_item, rows_from_value, safe_label, sanitize_for_export, scalar_to_string,
    valid_header,
};
use crate::{Auth, FolderAuth, FolderDetails, Request, Workspace};

const SCHEMA: &str = "https://schema.postman.com/collection/json/v2.1.0/draft-07/collection.json";

pub(super) fn note_reference(text: &str, names: &mut BTreeSet<String>) {
    for part in text.split("{{").skip(1) {
        if let Some((name, _)) = part.split_once("}}") {
            names.insert(name.trim().to_owned());
        }
    }
}

fn auth_credentials(scheme: Auth, key: &str, value: &str, names: &mut BTreeSet<String>) {
    if scheme == Auth::Basic {
        note_reference(key, names);
    }
    note_reference(value, names);
}

pub(super) fn record_credentials(
    r: &Request,
    parents: &BTreeMap<String, FolderAuth>,
    names: &mut BTreeSet<String>,
) {
    auth_credentials(r.auth, &r.auth_key, &r.auth_value, names);
    if r.url.contains('@')
        && let (_, Some((user, pass))) = super::strip_url_userinfo(&r.url)
    {
        auth_credentials(Auth::Basic, &user, &pass, names);
    }
    for (scheme, rows) in [(Auth::Header, &r.headers), (Auth::Query, &r.params)] {
        let keys = managed_keys(parents, &r.folder, scheme);
        for row in rows {
            let managed = keys.iter().any(|key| same_key(scheme, &row.key, key))
                || (r.auth == scheme && same_key(scheme, &row.key, &r.auth_key));
            if managed || crate::sensitive(&row.key) || row.key.contains("{{") {
                note_reference(&row.value, names)
            }
        }
    }
    if r.has_form_body() {
        for (name, value) in crate::form_fields(&r.body) {
            if crate::sensitive(&name) || name.contains("{{") {
                note_reference(&value, names);
            }
        }
    }
    for part in r
        .parts
        .iter()
        .filter(|p| !p.file && (crate::sensitive(&p.name) || p.name.contains("{{")))
    {
        note_reference(&part.value, names)
    }
}

pub(super) fn secret_name(name: &str, credentials: &BTreeSet<String>) -> bool {
    credentials.contains(name) || credential_field(name)
}

pub(super) fn credential_field(name: &str) -> bool {
    crate::sensitive(name)
        || matches!(
            name.to_ascii_lowercase().as_str(),
            "passwd"
                | "accesstoken"
                | "refreshtoken"
                | "clientsecret"
                | "privatekey"
                | "private_key"
        )
}

fn same_key(scheme: Auth, name: &str, managed: &str) -> bool {
    if scheme == Auth::Header {
        name.trim().eq_ignore_ascii_case(managed.trim())
    } else {
        name == managed
    }
}

// No auth stops inheritance for sending, but does not make a copied key public.
pub(super) fn managed_keys<'a>(
    parents: &'a BTreeMap<String, FolderAuth>,
    path: &str,
    scheme: Auth,
) -> Vec<&'a str> {
    crate::ancestor_auth(parents, path)
        .filter(|(_, auth)| auth.scheme == scheme && !auth.key.trim().is_empty())
        .map(|(_, auth)| auth.key.as_str())
        .collect()
}

pub(super) fn drop_inherited_duplicate(
    r: &mut Request,
    parents: &BTreeMap<String, FolderAuth>,
) -> bool {
    let mut removed = false;
    for (scheme, rows) in [(Auth::Header, &mut r.headers), (Auth::Query, &mut r.params)] {
        let keys = managed_keys(parents, &r.folder, scheme);
        let count = rows.len();
        rows.retain(|row| !keys.iter().any(|key| same_key(scheme, &row.key, key)));
        removed |= count != rows.len();
    }
    removed
}

impl PostmanWalker {
    pub(super) fn import_id(&mut self, id: Option<&Value>) -> String {
        if let Some(id) = id.and_then(Value::as_str) {
            if !id.is_empty()
                && id.len() <= 160
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
                && self.ids.insert(id.to_owned())
            {
                return id.to_owned();
            }
            self.out
                .warnings
                .push("Duplicate or invalid item ID replaced.".into());
        }
        let id = crate::id();
        self.ids.insert(id.clone());
        id
    }

    pub(super) fn enter_folder(
        &mut self,
        node: &Value,
        parent: &str,
        root: bool,
    ) -> Result<String, String> {
        if parent.matches('/').count() >= 31 {
            return Err("A folder exceeds the 32-level workspace limit.".into());
        }
        let meta = if root { &node["info"] } else { node };
        let name = meta["name"].as_str().unwrap_or_default().trim();
        let segment = match name {
            "" | "." | ".." => {
                if root {
                    "Imported".into()
                } else {
                    "Untitled folder".into()
                }
            }
            _ => name.replace('/', "∕").replace(char::is_control, " "),
        };
        let base = if parent.is_empty() {
            segment
        } else {
            format!("{parent}/{segment}")
        };
        let mut path = base.clone();
        if self.out.folder_ids.contains_key(&path) {
            // Previously assigned paths never become available during an import.
            let n = self.next_folder_suffix.entry(base.clone()).or_insert(2);
            loop {
                path = format!("{base} ({n})");
                *n += 1;
                if !self.out.folder_ids.contains_key(&path) {
                    break;
                }
            }
        }
        if path != base || name != path.rsplit('/').next().unwrap() {
            self.out
                .warnings
                .push("A blank, duplicate or invalid folder name was adjusted.".into());
        }
        let id = self.import_id(meta.get(if root { "_postman_id" } else { "id" }));
        self.out.folders.push(path.clone());
        self.out.folder_ids.insert(path.clone(), id);

        let mut details = FolderDetails {
            description: description_to_string(meta.get("description")),
            ..Default::default()
        };
        if let Some(vars) = node["variable"].as_array().filter(|v| !v.is_empty()) {
            if !parent.is_empty() {
                self.out.warnings.push("Folder-scoped variables were skipped. Only collection variables are supported.".into());
            } else {
                let mut seen = BTreeSet::new();
                for var in vars {
                    let key = var["key"]
                        .as_str()
                        .or_else(|| var["id"].as_str())
                        .unwrap_or("")
                        .trim();
                    if key.is_empty()
                        || key.contains(['{', '}'])
                        || key.contains(char::is_control)
                        || var["disabled"] == true
                        || !seen.insert(key.to_owned())
                        || var["value"].is_object()
                        || var["value"].is_array()
                    {
                        self.out.warnings.push(
                            "A disabled, duplicate or unsupported collection variable was omitted."
                                .into(),
                        );
                    } else if var["type"]
                        .as_str()
                        .is_some_and(|t| t.eq_ignore_ascii_case("secret"))
                    {
                        self.out.warnings.push(
                            "Secret collection variables were omitted. Set them in Environments."
                                .into(),
                        );
                    } else {
                        details
                            .variables
                            .push((key.to_owned(), scalar_to_string(&var["value"])));
                    }
                }
            }
        }
        if details != FolderDetails::default() {
            self.out.folder_details.insert(path.clone(), details);
        }
        if let Some(auth) = node.get("auth").filter(|a| !a.is_null()) {
            let root = path.split('/').next().unwrap_or_default();
            let mut a = self
                .parse_auth(auth, &safe_label(name), root)
                .map(|(scheme, key, value)| FolderAuth { scheme, key, value })
                .unwrap_or_default();
            auth_credentials(
                a.scheme,
                &a.key,
                &a.value,
                self.credential_vars.entry(root.to_string()).or_default(),
            );
            if matches!(a.scheme, Auth::Query | Auth::Header) {
                self.managed.insert(
                    path.clone(),
                    FolderAuth {
                        scheme: a.scheme,
                        key: a.key.clone(),
                        value: String::new(),
                    },
                );
            }
            if !a.valid() {
                self.out.warnings.push("A literal or incomplete folder credential was omitted. Authorization is disabled here until reconfigured.".into());
                a = FolderAuth::default();
            }
            self.out.folder_auth.insert(path.clone(), a);
        }
        Ok(path)
    }

    pub(super) fn walk(&mut self, items: &[Value], folder: &str) -> Result<(), String> {
        for item in items {
            let Some(obj) = item.as_object() else {
                self.out
                    .warnings
                    .push("Skipped a non-object collection item.".into());
                continue;
            };
            self.saw_script |= obj.contains_key("event");
            if obj.contains_key("protocolProfileBehavior") {
                self.out
                    .warnings
                    .push("Postman protocol profile settings are not imported.".into());
            }
            match obj.get("item") {
                Some(Value::Array(children)) => {
                    let path = self.enter_folder(item, folder, false)?;
                    self.walk(children, &path)?;
                }
                Some(_) => self
                    .out
                    .warnings
                    .push("Skipped a folder with an invalid item list.".into()),
                None if !obj.contains_key("request") => self
                    .out
                    .warnings
                    .push("Skipped an item without a request.".into()),
                None => {}
            }
            if obj.contains_key("request") {
                self.parse_request(item, item["name"].as_str().unwrap_or_default(), folder)
            }
        }
        Ok(())
    }

    pub(super) fn finish(mut self) -> Result<Preview, String> {
        // Resolve the set of names only after seeing all child auth references.
        let mut omitted = false;
        let empty = BTreeSet::new();
        for (path, details) in &mut self.out.folder_details {
            let credentials = self.credential_vars.get(path).unwrap_or(&empty);
            details.variables.retain(|(name, _)| {
                let keep = !secret_name(name, credentials);
                omitted |= !keep;
                keep
            });
        }
        if omitted {
            self.out
                .warnings
                .push("Credential variables were omitted. Set them in Environments.".into());
        }
        if self.out.requests.is_empty() && self.out.folders.is_empty() {
            return Err("Collection contains no importable folders or requests.".into());
        }
        self.out.warnings = super::dedup(self.out.warnings);
        Ok(self.out)
    }
}

/// Whitelist the fields a local snapshot can represent. Embedded request bodies,
/// cookie jars and originalRequest auth material never enter the preview.
pub(super) fn clean_examples(input: &[Value], warnings: &mut Vec<String>) -> Vec<Value> {
    let mut out = Vec::new();
    let mut stripped = false;
    for item in input {
        let Some(code) = item["code"].as_u64().filter(|c| (100..=599).contains(c)) else {
            warnings.push("An example without a valid HTTP status code was omitted.".into());
            continue;
        };
        if !item["body"].is_null() && !item["body"].is_string() {
            warnings.push("An example with an unsupported body was omitted.".into());
            continue;
        }
        let name = item["name"].as_str().unwrap_or("Example");
        let status = item["status"]
            .as_str()
            .unwrap_or("")
            .replace(char::is_control, " ");
        let mut headers = Vec::new();
        for h in rows_from_value(item.get("header")) {
            if crate::sensitive(&h.key) || !valid_header(&h.key, &h.value) || !h.enabled {
                stripped = true;
                continue;
            }
            headers.push(json!({"key":h.key,"value":h.value}));
        }
        stripped |= item.get("originalRequest").is_some()
            || item["cookie"].as_array().is_some_and(|v| !v.is_empty());
        out.push(
            json!({"name":name,"code":code,"status":status,"header":headers,
                        "body":item["body"].as_str().unwrap_or("")}),
        );
    }
    if stripped {
        warnings.push("Examples include response snapshots only. Embedded requests, cookies and sensitive or invalid headers were removed.".into())
    }
    out
}

struct Export<'a> {
    ws: &'a Workspace,
    examples: &'a BTreeMap<String, Vec<Value>>,
    folders: BTreeMap<&'a str, BTreeSet<&'a str>>,
    requests: BTreeMap<&'a str, Vec<&'a Request>>,
    credentials: BTreeMap<&'a str, BTreeSet<String>>,
}

impl<'a> Export<'a> {
    fn add(&mut self, mut path: &'a str) {
        while !path.is_empty() {
            let parent = path.rsplit_once('/').map_or("", |(p, _)| p);
            if !self.folders.entry(parent).or_default().insert(path) {
                break;
            }
            path = parent;
        }
    }
    fn level(&self, path: &str) -> Vec<Value> {
        let mut items = Vec::new();
        for child in self.folders.get(path).into_iter().flatten() {
            let mut node = json!({"name":child.rsplit('/').next(),"item":self.level(child)});
            if let Some(id) = self.ws.folder_ids.get(*child) {
                node["id"] = json!(id);
            }
            if let Some(details) = self.ws.folder_details.get(*child)
                && !details.description.is_empty()
            {
                node["description"] = json!(details.description);
            }
            self.settings(&mut node, child, false);
            items.push(node);
        }
        for request in self.requests.get(path).into_iter().flatten() {
            let mut sanitized = sanitize_for_export(request);
            if drop_inherited_duplicate(&mut sanitized, &self.ws.folder_auth) {
                sanitized.sync_url();
            }
            let mut item = postman_request_item(&sanitized);
            if let Some(examples) = self.examples.get(&request.id) {
                item["response"] = Value::Array(clean_examples(examples, &mut Vec::new()));
            }
            items.push(item);
        }
        items
    }
    fn settings(&self, node: &mut Value, path: &str, elevate: bool) {
        let auth = if elevate {
            self.ws.inherited_auth(path).map(|(_, a)| a)
        } else {
            self.ws.folder_auth.get(path)
        };
        if let Some(auth) = auth {
            if !auth.valid() {
                node["auth"] = json!({"type":"noauth"});
            } else if let Some(value) = auth_json(auth.scheme, &auth.key, &auth.value) {
                node["auth"] = value;
            }
        }
        if !path.contains('/') || elevate {
            let root = path.split('/').next().unwrap_or("");
            if let Some(details) = self.ws.folder_details.get(root) {
                let empty = BTreeSet::new();
                let credentials = self.credentials.get(root).unwrap_or(&empty);
                let variables: Vec<_> = details
                    .variables
                    .iter()
                    .filter(|(key, _)| !secret_name(key, credentials))
                    .map(|(key, value)| json!({"key":key,"value":value,"type":"string"}))
                    .collect();
                if !variables.is_empty() {
                    node["variable"] = Value::Array(variables);
                }
            }
        }
    }
}

/// Only copy the selected draft or subtree and the settings needed to
/// reproduce its ancestry. A snapshot can be sent to the example reader
/// without also copying session secrets, Trash, history or unrelated bodies.
pub enum ExportScope<'a> {
    Draft(&'a Request),
    Folder(&'a str),
}

impl ExportScope<'_> {
    pub fn snapshot(self, ws: &Workspace) -> Workspace {
        fn inside(path: &str, root: &str) -> bool {
            path == root
                || path
                    .strip_prefix(root)
                    .is_some_and(|tail| tail.starts_with('/'))
        }
        let (path, requests, draft) = match self {
            Self::Draft(r) => (r.folder.as_str(), vec![r.clone()], true),
            Self::Folder(folder) => (
                folder,
                ws.requests
                    .iter()
                    .filter(|r| inside(&r.folder, folder))
                    .cloned()
                    .collect(),
                false,
            ),
        };
        let keep = |folder: &str| inside(path, folder) || (!draft && inside(folder, path));
        let mut selected = Workspace {
            requests,
            folders: ws.folders.iter().filter(|p| keep(p)).cloned().collect(),
            ..Default::default()
        };
        for (folder, id) in &ws.folder_ids {
            if keep(folder) {
                selected.folder_ids.insert(folder.clone(), id.clone());
            }
        }
        for (folder, auth) in &ws.folder_auth {
            if keep(folder) {
                selected.folder_auth.insert(folder.clone(), auth.clone());
            }
        }
        for (folder, details) in &ws.folder_details {
            if keep(folder) {
                selected
                    .folder_details
                    .insert(folder.clone(), details.clone());
            }
        }
        // The exported subtree may omit the only request that identifies a
        // collection variable as a credential. Classify before pruning it.
        let root = path.split('/').next().unwrap_or_default();
        if let Some(details) = selected.folder_details.get_mut(root)
            && !details.variables.is_empty()
        {
            let mut credentials = BTreeSet::new();
            for (folder, auth) in &ws.folder_auth {
                if inside(folder, root) {
                    auth_credentials(auth.scheme, &auth.key, &auth.value, &mut credentials);
                }
            }
            for r in ws.requests.iter().filter(|r| inside(&r.folder, root)) {
                record_credentials(r, &ws.folder_auth, &mut credentials);
            }
            details
                .variables
                .retain(|(key, _)| !secret_name(key, &credentials));
        }
        selected
    }
}

/// Resolve inherited authentication after removing duplicate managed rows,
/// including when a draft explicitly opts out of the parent scheme.
pub fn curl_for_workspace(ws: &Workspace, draft: &Request) -> String {
    let mut request = draft.clone();
    if drop_inherited_duplicate(&mut request, &ws.folder_auth) {
        request.sync_url();
    }
    ws.resolve_auth(&mut request);
    super::curl(&request)
}

pub fn postman_workspace(ws: &Workspace, root: Option<&str>) -> String {
    postman_with_examples(ws, root, &BTreeMap::new())
}

/// One selected subtree becomes a standalone collection with the same effective
/// parent settings. Multiple roots use a v2.1 envelope, with an extension marker
/// so the envelope never becomes an extra collection on reimport.
pub fn postman_with_examples(
    ws: &Workspace,
    root: Option<&str>,
    examples: &BTreeMap<String, Vec<Value>>,
) -> String {
    let mut export = Export {
        ws,
        examples,
        folders: BTreeMap::new(),
        requests: BTreeMap::new(),
        credentials: BTreeMap::new(),
    };
    for p in ws
        .folders
        .iter()
        .chain(ws.folder_details.keys())
        .chain(ws.folder_auth.keys())
    {
        export.add(p)
    }
    for (path, a) in &ws.folder_auth {
        let root = path.split('/').next().unwrap_or_default();
        auth_credentials(
            a.scheme,
            &a.key,
            &a.value,
            export.credentials.entry(root).or_default(),
        );
    }
    for r in ws.requests.iter().filter(|r| r.protocol.is_none()) {
        export.add(&r.folder);
        export.requests.entry(&r.folder).or_default().push(r);
        let root = r.folder.split('/').next().unwrap_or_default();
        record_credentials(
            r,
            &ws.folder_auth,
            export.credentials.entry(root).or_default(),
        );
    }
    let single = export
        .folders
        .get("")
        .filter(|roots| roots.len() == 1 && !export.requests.contains_key(""))
        .and_then(|roots| roots.first().copied());
    let path = root.or(single).unwrap_or("");
    let mut value = json!({"info":{"schema":SCHEMA},"item":export.level(path)});
    if path.is_empty() {
        value["info"]["name"] = json!("Exported collection");
        value["info"]["_rune_workspace"] = json!(true);
    } else {
        value["info"]["name"] = json!(path.rsplit('/').next());
        if let Some(id) = ws.folder_ids.get(path) {
            value["info"]["_postman_id"] = json!(id);
        }
        if let Some(details) = ws.folder_details.get(path)
            && !details.description.is_empty()
        {
            value["info"]["description"] = json!(details.description);
        }
        export.settings(&mut value, path, true);
    }
    serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".into())
}
