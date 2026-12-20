//! The shared projection is an allowlist, not a serialization of local state.
use crate::{Auth, Body, FolderAuth, Part, Protocol, ProtocolKind, Request, Row, Workspace};
use shared::{
    SharedAuth, SharedBody, SharedHeader, SharedItem, SharedKind, SharedParam, SharedPart,
    SharedScheme,
};
use std::collections::{BTreeMap, BTreeSet};

/// Materialize missing ancestors once, before taking a snapshot or starting a save.
pub fn ensure_ids(ws: &mut Workspace) {
    let mut paths: BTreeSet<_> = ws.folders.iter().cloned().collect();
    let mut missing = Vec::new();
    for path in ws
        .folders
        .iter()
        .chain(ws.requests.iter().map(|r| &r.folder))
    {
        for end in path.match_indices('/').map(|(i, _)| i).chain([path.len()]) {
            let prefix = &path[..end];
            if !prefix.is_empty() && paths.insert(prefix.to_owned()) {
                missing.push(prefix.to_owned());
            }
        }
    }
    ws.folders.extend(missing);
    for path in paths {
        let id = ws.folder_ids.entry(path).or_default();
        if id.is_empty() {
            *id = crate::id();
        }
    }
}

fn share_auth(auth: Auth, key: &str, value: &str) -> SharedAuth {
    SharedAuth {
        scheme: match auth {
            Auth::None => SharedScheme::None,
            Auth::Inherit => SharedScheme::Inherit,
            Auth::Bearer => SharedScheme::Bearer,
            Auth::Basic => SharedScheme::Basic,
            Auth::Header => SharedScheme::Header,
            Auth::Query => SharedScheme::Query,
        },
        key: key.into(),
        value: value.into(),
    }
}

fn local_auth(auth: &SharedAuth) -> FolderAuth {
    FolderAuth {
        scheme: match auth.scheme {
            SharedScheme::None => Auth::None,
            SharedScheme::Inherit => Auth::Inherit,
            SharedScheme::Bearer => Auth::Bearer,
            SharedScheme::Basic => Auth::Basic,
            SharedScheme::Header => Auth::Header,
            SharedScheme::Query => Auth::Query,
        },
        key: auth.key.clone(),
        value: auth.value.clone(),
    }
}

fn share_request(request: &Request) -> Result<(SharedAuth, SharedKind), String> {
    if request.body_kind == Body::Binary || request.parts.iter().any(|p| p.file) {
        return Err(
            "Cannot share a binary body or file part. Keep this request as a local draft.".into(),
        );
    }
    if let Some(p) = &request.protocol {
        let auth = share_auth(p.auth.scheme, &p.auth.key, &p.auth.value);
        let timeout = p
            .timeout
            .trim()
            .parse()
            .map_err(|_| "Invalid protocol timeout.")?;
        let kind = match &p.kind {
            ProtocolKind::Grpc { method, .. } => SharedKind::Grpc {
                endpoint: p.endpoint.clone(),
                method: method.clone(),
                metadata: p.headers.clone(),
                timeout,
                message: p.message.clone(),
            },
            ProtocolKind::WebSocket { binary } => SharedKind::WebSocket {
                endpoint: p.endpoint.clone(),
                headers: p.headers.clone(),
                timeout,
                binary: *binary,
                message: p.message.clone(),
            },
        };
        return Ok((auth, kind));
    }
    let parts = || {
        request
            .parts
            .iter()
            .map(|p| SharedPart {
                name: p.name.clone(),
                value: p.value.clone(),
                enabled: p.enabled,
                content_type: p.content_type.clone(),
            })
            .collect()
    };
    let body = match request.body_kind {
        Body::None => SharedBody::Empty {},
        Body::Json => SharedBody::Json {
            text: request.body.clone(),
        },
        Body::Raw => SharedBody::Raw {
            text: request.body.clone(),
        },
        Body::Form => SharedBody::Form {
            text: request.body.clone(),
            parts: parts(),
        },
        Body::Multipart => SharedBody::Multipart { parts: parts() },
        Body::Binary => unreachable!(),
    };
    let auth = share_auth(request.auth, &request.auth_key, &request.auth_value);
    let kind = SharedKind::Http {
        method: request.method.clone(),
        url: request.url.clone(),
        params: request
            .params
            .iter()
            .map(|r| SharedParam {
                key: r.key.clone(),
                value: r.value.clone(),
                description: r.description.clone(),
                enabled: r.enabled,
                raw: r.raw.clone(),
            })
            .collect(),
        headers: request
            .headers
            .iter()
            .map(|r| SharedHeader {
                key: r.key.clone(),
                value: r.value.clone(),
                description: r.description.clone(),
                enabled: r.enabled,
            })
            .collect(),
        graphql: request.graphql,
        timeout: request.options.timeout,
        http_version: request.options.http_version.clone(),
        body,
    };
    Ok((auth, kind))
}

// A marked value can also have been pasted into an innocently named field. Check only
// the allowlisted content, not private scripts, paths or the original workspace snapshot.
fn contains_secret(value: &serde_json::Value, secrets: &[&str]) -> bool {
    match value {
        serde_json::Value::Array(rows) => rows.iter().any(|row| contains_secret(row, secrets)),
        serde_json::Value::Object(map) => map.values().any(|v| contains_secret(v, secrets)),
        serde_json::Value::String(text) => {
            let found = |s: &str| {
                secrets.iter().any(|secret| {
                    // Short values such as PINs need boundaries to avoid matching every UUID.
                    if secret.len() >= 8 {
                        s.contains(secret)
                    } else {
                        s.split(['"', '\'', ' ', '\n', '=', '&', ':', '/', ','])
                            .any(|part| part == *secret)
                    }
                })
            };
            crate::visit_variables(text, |prefix, _| {
                if found(prefix) {
                    Err(String::new())
                } else {
                    Ok(())
                }
            })
            // A private checkpoint can end in the middle of typing a reference.
            // Scan unfinished text literally rather than treating every draft as a secret.
            .map_or_else(|_| found(text), found)
        }
        _ => false,
    }
}

fn marked_secrets(ws: &Workspace) -> Vec<&str> {
    ws.environments
        .iter()
        .flat_map(|e| &e.variables)
        .filter(|v| v.secret && !v.value.is_empty())
        .map(|v| v.value.as_str())
        .collect()
}

fn check_marked(item: &impl serde::Serialize, secrets: &[&str]) -> Result<(), String> {
    if !secrets.is_empty()
        && contains_secret(
            &serde_json::to_value(item).map_err(|_| "Cannot check shared item.")?,
            secrets,
        )
    {
        return Err("Replace the marked secret with a variable reference before sharing.".into());
    }
    Ok(())
}

/// A private checkpoint can contain fields such as scripts which never enter a shared item.
pub fn check_draft(ws: &Workspace, request: &Request) -> Result<(), String> {
    let secrets = marked_secrets(ws);
    if secrets.is_empty() {
        return Ok(());
    }
    check_marked(&request.recovery_copy(), &secrets).map_err(|_| {
        "Replace the marked secret with a variable reference before saving this draft.".into()
    })
}

/// Check one proposed merge against all marked workspace values, without resolving references.
/// The caller must also validate the shared item before accepting the merge.
pub fn check_secrets(ws: &Workspace, item: &SharedItem) -> Result<(), String> {
    check_marked(item, &marked_secrets(ws))
}

/// Only saved, live items enter the transfer. Never resolve an auth or variable reference here.
pub fn project(ws: &Workspace) -> Result<BTreeMap<String, SharedItem>, String> {
    let mut items = BTreeMap::new();
    let secrets = marked_secrets(ws);
    let folder_id = |path: &str| {
        ws.folder_ids
            .get(path)
            .cloned()
            .ok_or("Missing shared folder ID.")
    };
    let mut add = |item: SharedItem| -> Result<(), String> {
        item.validate()?;
        check_marked(&item, &secrets)?;
        if items.insert(item.id.clone(), item).is_some() {
            return Err("Duplicate shared item ID.".into());
        }
        Ok(())
    };
    for path in &ws.folders {
        if path.split('/').count() > 32 {
            return Err("Use at most 32 shared folder levels.".into());
        }
        let (parent_id, name) = match path.rsplit_once('/') {
            Some((parent, name)) => (Some(folder_id(parent)?), name),
            None => (None, path.as_str()),
        };
        let auth = match ws.folder_auth.get(path) {
            Some(a) => share_auth(a.scheme, &a.key, &a.value),
            None => share_auth(Auth::Inherit, "", ""),
        };
        add(SharedItem {
            id: folder_id(path)?,
            parent_id,
            name: name.into(),
            description: ws
                .folder_details
                .get(path)
                .map(|d| d.description.clone())
                .unwrap_or_default(),
            auth,
            kind: SharedKind::Folder {},
        })?;
    }
    for request in &ws.requests {
        let (auth, kind) = share_request(request)?;
        add(SharedItem {
            id: request.id.clone(),
            parent_id: Some(folder_id(&request.folder)?),
            name: request.name.clone(),
            description: request.description.clone(),
            auth,
            kind,
        })?;
    }
    if items
        .values()
        .filter_map(|i| i.parent_id.as_ref())
        .any(|id| !items.get(id).is_some_and(SharedItem::is_folder))
    {
        return Err("Missing shared parent folder.".into());
    }
    Ok(items)
}

/// Project one request as a shared item for review display, without saving it.
pub fn project_request(ws: &Workspace, request: &Request) -> Result<SharedItem, String> {
    let (auth, kind) = share_request(request)?;
    Ok(SharedItem {
        id: request.id.clone(),
        parent_id: ws.folder_ids.get(&request.folder).cloned(),
        name: request.name.clone(),
        description: request.description.clone(),
        auth,
        kind,
    })
}

/// Call before installing a remote change. Check folder changes as well as request changes:
/// moving a subtree can change all of its inherited credentials and collection scripts.
pub fn needs_review(old: &SharedItem, new: &SharedItem) -> bool {
    if old.id != new.id || old.parent_id != new.parent_id || old.auth != new.auth {
        return true;
    }
    match (&old.kind, &new.kind) {
        (SharedKind::Folder {}, SharedKind::Folder {}) => false,
        (
            SharedKind::Http {
                method,
                url,
                headers,
                body,
                ..
            },
            SharedKind::Http {
                method: m,
                url: u,
                headers: h,
                body: b,
                ..
            },
        ) => {
            method != m
                || url != u
                || headers != h
                || body != b
                    && match b {
                        SharedBody::Empty {} => false,
                        SharedBody::Raw { text }
                        | SharedBody::Json { text }
                        | SharedBody::Form { text, .. } => text.contains("{{"),
                        SharedBody::Multipart { parts } => parts
                            .iter()
                            .any(|part| part.enabled && part.value.contains("{{")),
                    }
        }
        (
            SharedKind::Grpc {
                endpoint,
                method,
                metadata,
                message,
                ..
            },
            SharedKind::Grpc {
                endpoint: e,
                method: m,
                metadata: h,
                message: next,
                ..
            },
        ) => {
            endpoint != e || method != m || metadata != h || message != next && next.contains("{{")
        }
        (
            SharedKind::WebSocket {
                endpoint,
                headers,
                message,
                ..
            },
            SharedKind::WebSocket {
                endpoint: e,
                headers: h,
                message: next,
                ..
            },
        ) => endpoint != e || headers != h || message != next && next.contains("{{"),
        _ => true,
    }
}

fn local_parts(parts: &[SharedPart]) -> Vec<Part> {
    parts
        .iter()
        .map(|p| Part {
            name: p.name.clone(),
            value: p.value.clone(),
            enabled: p.enabled,
            content_type: p.content_type.clone(),
            file: false,
        })
        .collect()
}

fn local_request(
    item: &SharedItem,
    folder: String,
    old: Option<&Request>,
) -> Result<Request, String> {
    let auth = local_auth(&item.auth);
    let mut r = Request {
        name: item.name.clone(),
        id: item.id.clone(),
        description: item.description.clone(),
        folder,
        revision: old.map_or(1, |r| r.revision.max(1)),
        ..Default::default()
    };
    match &item.kind {
        SharedKind::Folder {} => return Err("A folder cannot replace a request.".into()),
        SharedKind::Http {
            method,
            url,
            params,
            headers,
            graphql,
            timeout,
            http_version,
            body,
        } => {
            if let Some(old) = old {
                r.pre_script.clone_from(&old.pre_script);
                r.post_script.clone_from(&old.post_script);
                r.file_path.clone_from(&old.file_path);
                r.options.clone_from(&old.options);
            }
            r.method.clone_from(method);
            r.url.clone_from(url);
            r.auth = auth.scheme;
            r.auth_key = auth.key;
            r.auth_value = auth.value;
            r.graphql = *graphql;
            r.options.timeout = *timeout;
            r.options.http_version.clone_from(http_version);
            r.params = params
                .iter()
                .map(|p| Row {
                    key: p.key.clone(),
                    value: p.value.clone(),
                    description: p.description.clone(),
                    enabled: p.enabled,
                    raw: p.raw.clone(),
                })
                .collect();
            r.headers = headers
                .iter()
                .map(|h| Row {
                    key: h.key.clone(),
                    value: h.value.clone(),
                    description: h.description.clone(),
                    enabled: h.enabled,
                    raw: None,
                })
                .collect();
            (r.body_kind, r.body, r.parts) = match body {
                SharedBody::Empty {} => (Body::None, String::new(), vec![]),
                SharedBody::Json { text } => (Body::Json, text.clone(), vec![]),
                SharedBody::Raw { text } => (Body::Raw, text.clone(), vec![]),
                SharedBody::Form { text, parts } => (Body::Form, text.clone(), local_parts(parts)),
                SharedBody::Multipart { parts } => {
                    (Body::Multipart, String::new(), local_parts(parts))
                }
            };
        }
        SharedKind::Grpc {
            endpoint,
            method,
            metadata,
            timeout,
            message,
        } => {
            let proto_path = match old.and_then(|r| r.protocol.as_ref()).map(|p| &p.kind) {
                Some(ProtocolKind::Grpc { proto_path, .. }) => proto_path.clone(),
                _ => String::new(),
            };
            r.protocol = Some(Protocol {
                kind: ProtocolKind::Grpc {
                    method: method.clone(),
                    proto_path,
                },
                endpoint: endpoint.clone(),
                headers: metadata.clone(),
                timeout: timeout.to_string(),
                message: message.clone(),
                auth,
            });
        }
        SharedKind::WebSocket {
            endpoint,
            headers,
            timeout,
            binary,
            message,
        } => {
            r.protocol = Some(Protocol {
                kind: ProtocolKind::WebSocket { binary: *binary },
                endpoint: endpoint.clone(),
                headers: headers.clone(),
                timeout: timeout.to_string(),
                message: message.clone(),
                auth,
            });
        }
    }
    if let Some(p) = &r.protocol {
        r.method = p.label().into();
    }
    if old.is_some_and(|old| {
        old.protocol.as_ref().map(Protocol::label) != r.protocol.as_ref().map(Protocol::label)
    }) {
        return Err("A shared request cannot change protocol.".into());
    }
    if !r.unsafe_fields().is_empty() {
        return Err("Cannot safely store this shared request.".into());
    }
    Ok(r)
}

fn folder_path(
    folder: &SharedItem,
    items: &BTreeMap<String, SharedItem>,
) -> Result<String, String> {
    let mut current = folder;
    let mut names = vec![folder.name.as_str()];
    while let Some(id) = &current.parent_id {
        if names.len() == 32 {
            return Err("Shared folder cycle or more than 32 levels.".into());
        }
        current = items
            .get(id)
            .filter(|i| i.is_folder())
            .ok_or("Missing shared parent folder.")?;
        names.push(&current.name);
    }
    names.reverse();
    Ok(names.join("/"))
}

impl Workspace {
    /// A confirmed restore can come from Undo or another device. Never keep a
    /// second copy of a live ID in Trash, even for partially restored subtrees.
    pub fn reconcile_trash(&mut self) {
        let live: BTreeSet<_> = self
            .requests
            .iter()
            .map(|r| &r.id)
            .chain(self.folder_ids.values())
            .collect();
        self.trash.retain_mut(|entry| {
            entry.requests.retain(|r| !live.contains(&r.id));
            entry.folder_ids.retain(|path, id| {
                if !live.contains(id) {
                    return true;
                }
                entry.folders.retain(|p| p != path);
                entry.folder_details.remove(path);
                entry.folder_auth.remove(path);
                false
            });
            if entry
                .root
                .as_ref()
                .is_some_and(|p| !entry.folders.contains(p))
            {
                entry.root = entry.folders.iter().min_by_key(|p| p.len()).cloned();
            }
            !entry.requests.is_empty() || !entry.folders.is_empty()
        });
    }
}

/// Update an already applied snapshot when only existing request fields changed.
/// Return false for structural changes so the caller can rebuild the complete tree.
pub fn apply_request_edits(
    ws: &mut Workspace,
    before: &BTreeMap<String, SharedItem>,
    after: &BTreeMap<String, SharedItem>,
) -> Result<bool, String> {
    if before.len() != after.len() || !ws.pending_purge.is_empty() {
        return Ok(false);
    }
    let mut changed = BTreeMap::new();
    for (id, item) in after {
        let Some(old) = before.get(id) else {
            return Ok(false);
        };
        if old != item {
            if old.is_folder() || item.is_folder() || old.parent_id != item.parent_id {
                return Ok(false);
            }
            changed.insert(id, item);
        }
    }
    let mut updates = Vec::with_capacity(changed.len());
    let secrets = marked_secrets(ws);
    for (index, request) in ws.requests.iter().enumerate() {
        let Some(item) = changed.remove(&request.id) else {
            continue;
        };
        item.validate()?;
        check_marked(item, &secrets)?;
        let next = local_request(item, request.folder.clone(), Some(request))?;
        if next.id != request.id || project_request(ws, &next)? != *item {
            return Err("Cannot represent the downloaded templates safely.".into());
        }
        updates.push((index, next));
    }
    if !changed.is_empty() {
        return Ok(false);
    }
    for (index, request) in updates {
        ws.requests[index] = request;
    }
    Ok(true)
}

/// Install a complete, reviewed live snapshot. Do not mutate local state until all checks pass.
pub fn apply(ws: &mut Workspace, items: &BTreeMap<String, SharedItem>) -> Result<(), String> {
    let old_paths: BTreeMap<_, _> = ws.folder_ids.iter().map(|(path, id)| (id, path)).collect();
    let old_requests: BTreeMap<_, _> = ws
        .requests
        .iter()
        .enumerate()
        .map(|(i, r)| (&r.id, (i, r)))
        .collect();
    if old_paths.len() != ws.folder_ids.len() || old_requests.len() != ws.requests.len() {
        return Err("Duplicate local item ID. Check local bindings before updating.".into());
    }
    let mut paths = BTreeMap::new();
    let mut ids = BTreeMap::new();
    let mut auth = BTreeMap::new();
    let mut details = BTreeMap::new();
    for (id, item) in items {
        if id != &item.id
            || item.is_folder() && old_requests.contains_key(id)
            || !item.is_folder() && old_paths.contains_key(id)
        {
            return Err("Invalid shared item identity.".into());
        }
        item.validate()?;
        if !item.is_folder() {
            continue;
        }
        let path = folder_path(item, items)?;
        if ids.insert(path.clone(), id.clone()).is_some() {
            return Err("Two shared folders have the same path.".into());
        }
        let mut local = old_paths
            .get(id)
            .and_then(|p| ws.folder_details.get(*p))
            .cloned()
            .unwrap_or_default();
        local.description.clone_from(&item.description);
        if local != Default::default() {
            details.insert(path.clone(), local);
        }
        if item.auth.scheme != SharedScheme::Inherit {
            auth.insert(path.clone(), local_auth(&item.auth));
        }
        paths.insert(id, path);
    }
    let mut requests = Vec::new();
    for (id, item) in items.iter().filter(|(_, i)| !i.is_folder()) {
        let folder = item
            .parent_id
            .as_ref()
            .and_then(|p| paths.get(p))
            .ok_or("Missing shared request parent.")?;
        requests.push(local_request(
            item,
            folder.clone(),
            old_requests.get(id).map(|(_, r)| *r),
        )?);
    }
    // Keep local collection run order for existing requests.
    requests.sort_by_key(|r| old_requests.get(&r.id).map_or(usize::MAX, |(i, _)| *i));
    let mut folders = Vec::new();
    for path in &ws.folders {
        if let Some(renamed) = ws.folder_ids.get(path).and_then(|id| paths.remove(id)) {
            folders.push(renamed);
        }
    }
    let mut added: Vec<_> = paths.into_values().collect();
    added.sort();
    folders.extend(added);
    ws.requests = requests;
    ws.folders = folders;
    ws.folder_ids = ids;
    ws.folder_auth = auth;
    ws.folder_details = details;
    ws.reconcile_trash();
    Ok(())
}
