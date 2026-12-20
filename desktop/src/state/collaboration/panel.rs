use super::{Choice, Dialog, Link, Selection, State, vault};
use crate::{
    dialogs::{frame, hint, named_field, primary, primary_disabled, secondary},
    fields,
    ui::*,
};
use std::collections::{BTreeMap, BTreeSet};

fn strip_connect_label(line: &str) -> (Option<bool>, &str) {
    const LABELS: [(&str, bool); 5] = [
        ("server url:", true),
        ("server:", true),
        ("url:", true),
        ("api key:", false),
        ("key:", false),
    ];
    for (prefix, is_url) in LABELS {
        if let Some(head) = line.get(..prefix.len())
            && head.eq_ignore_ascii_case(prefix)
        {
            return (Some(is_url), line[prefix.len()..].trim());
        }
    }
    (None, line)
}

fn is_key_token(value: &str) -> bool {
    !value.is_empty() && !value.chars().any(char::is_whitespace) && !value.contains("://")
}

/// 3: explicit scheme, 2: loopback or host with port/path, 1: bare dotted host.
fn url_strength(value: &str) -> u8 {
    if value.is_empty() || value.chars().any(char::is_whitespace) {
        return 0;
    }
    if value.contains("://") {
        return 3;
    }
    let lower = value.to_ascii_lowercase();
    if ["localhost", "127.0.0.1", "[::1]"].iter().any(|host| {
        lower
            .strip_prefix(host)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(':') || rest.starts_with('/'))
    }) {
        return 2;
    }
    if let Some((left, _)) = value.split_once('.')
        && left.len() == 36
        && left.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
    {
        return 0;
    }
    if let Some((host, port)) = value.split_once(':')
        && !host.is_empty()
        && !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
    {
        return 2;
    }
    if let Some((host, _)) = value.split_once('/')
        && !host.is_empty()
        && host.contains('.')
    {
        return 2;
    }
    if let Some((host, tld)) = value.rsplit_once('.')
        && !host.is_empty()
        && !tld.is_empty()
        && tld.chars().all(|c| c.is_ascii_alphabetic())
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.'))
    {
        return 1;
    }
    0
}

pub(super) fn split_connect_paste(text: &str) -> Option<(String, String)> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.len() == 1 {
        // Single-line inputs collapse newlines from "Copy both" pastes.
        let one = lines[0];
        let lower = one.to_ascii_lowercase();
        for marker in ["api key:", "key:"] {
            if let Some(pos) = lower.find(marker)
                && pos > 0
            {
                let (left, right) = one.split_at(pos);
                let (a_hint, a) = strip_connect_label(left.trim());
                let (_, b) = strip_connect_label(right.trim());
                if (a_hint == Some(true) || url_strength(a) > 0) && is_key_token(b) {
                    return Some((a.to_owned(), b.to_owned()));
                }
            }
        }
        return None;
    }
    if lines.len() != 2 {
        return None;
    }
    let (a_hint, a) = strip_connect_label(lines[0]);
    let (b_hint, b) = strip_connect_label(lines[1]);
    if a.is_empty() || b.is_empty() {
        return None;
    }
    if a_hint.is_some() || b_hint.is_some() {
        let a_url = a_hint == Some(true);
        let b_url = b_hint == Some(true);
        let a_key = a_hint == Some(false);
        let b_key = b_hint == Some(false);
        return if a_url && !b_url {
            (b_key || (b_hint.is_none() && is_key_token(b))).then(|| (a.to_owned(), b.to_owned()))
        } else if b_url && !a_url {
            (a_key || (a_hint.is_none() && is_key_token(a))).then(|| (b.to_owned(), a.to_owned()))
        } else if a_key && b_hint.is_none() && url_strength(b) > 0 {
            Some((b.to_owned(), a.to_owned()))
        } else if b_key && a_hint.is_none() && url_strength(a) > 0 {
            Some((a.to_owned(), b.to_owned()))
        } else {
            None
        };
    }
    let a_strength = url_strength(a);
    let b_strength = url_strength(b);
    if a_strength > b_strength && b_strength < 2 && is_key_token(b) {
        Some((a.to_owned(), b.to_owned()))
    } else if b_strength > a_strength && a_strength < 2 && is_key_token(a) {
        Some((b.to_owned(), a.to_owned()))
    } else {
        None
    }
}

pub(super) fn normalize_server_input(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter a server URL.".into());
    }
    let mut candidate = if trimmed.contains("://") {
        trimmed.to_owned()
    } else {
        let lower = trimmed.to_ascii_lowercase();
        let loopback = ["localhost", "127.0.0.1", "[::1]"].iter().any(|host| {
            lower.strip_prefix(host).is_some_and(|rest| {
                rest.is_empty() || rest.starts_with(':') || rest.starts_with('/')
            })
        });
        if loopback {
            format!("http://{trimmed}")
        } else {
            format!("https://{trimmed}")
        }
    };
    let lower = candidate.to_ascii_lowercase();
    for suffix in ["/admin/", "/admin"] {
        if lower.ends_with(suffix) {
            candidate.truncate(candidate.len() - suffix.len());
            break;
        }
    }
    sync_client::origin(&candidate)
}

fn snippet(text: &str) -> String {
    text.trim().chars().take(200).collect()
}

fn body_summary(body: &shared::SharedBody) -> String {
    fn with_snippet(name: &str, text: &str) -> String {
        let short = snippet(text);
        if short.is_empty() {
            name.to_owned()
        } else {
            format!("{name}: {short}")
        }
    }
    match body {
        shared::SharedBody::Empty {} => "Empty".into(),
        shared::SharedBody::Json { text } => with_snippet("JSON", text),
        shared::SharedBody::Raw { text } => with_snippet("Raw", text),
        shared::SharedBody::Form { text, parts } => {
            let summary = with_snippet("Form", text);
            if summary == "Form" && !parts.is_empty() {
                format!("Form ({} parts)", parts.len())
            } else {
                summary
            }
        }
        shared::SharedBody::Multipart { parts } => {
            format!("Multipart ({} parts)", parts.len())
        }
    }
}

fn folder_path_text(
    item: &shared::SharedItem,
    items: &BTreeMap<String, shared::SharedItem>,
) -> String {
    let mut names = Vec::new();
    let mut parent = item.parent_id.as_deref();
    if item.is_folder() {
        names.push(item.name.clone());
    }
    let mut seen = BTreeSet::new();
    while let Some(id) = parent {
        if !seen.insert(id) {
            break;
        }
        let Some(folder) = items.get(id) else {
            break;
        };
        names.push(folder.name.clone());
        parent = folder.parent_id.as_deref();
    }
    names.reverse();
    if names.is_empty() {
        "(no folder)".into()
    } else {
        names.join("/")
    }
}

fn shared_header_rows(headers: &[shared::SharedHeader]) -> String {
    headers
        .iter()
        .map(|header| {
            let disabled = if header.enabled { "" } else { " (disabled)" };
            let note = if header.description.is_empty() {
                String::new()
            } else {
                format!(" - {}", header.description)
            };
            format!("{}: {}{disabled}{note}", header.key, header.value)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn shared_part_rows(parts: &[shared::SharedPart]) -> String {
    parts
        .iter()
        .map(|part| {
            let disabled = if part.enabled { "" } else { " (disabled)" };
            let kind = if part.content_type.is_empty() {
                String::new()
            } else {
                format!(" [{}]", part.content_type)
            };
            format!("{}{kind}: {}{disabled}", part.name, part.value)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn shared_body_text(body: &shared::SharedBody) -> String {
    match body {
        shared::SharedBody::Empty {} => "Empty".into(),
        shared::SharedBody::Json { text } => format!("JSON\n{text}"),
        shared::SharedBody::Raw { text } => format!("Raw\n{text}"),
        shared::SharedBody::Form { text, parts } => {
            let mut result = format!("Form\n{text}");
            if !parts.is_empty() {
                result.push('\n');
                result.push_str(&shared_part_rows(parts));
            }
            result
        }
        shared::SharedBody::Multipart { parts } => {
            format!("Multipart\n{}", shared_part_rows(parts))
        }
    }
}

fn shared_item_kind(item: &shared::SharedItem) -> &'static str {
    match &item.kind {
        shared::SharedKind::Folder {} => "Folder",
        shared::SharedKind::Http { .. } => "HTTP request",
        shared::SharedKind::Grpc { .. } => "gRPC request",
        shared::SharedKind::WebSocket { .. } => "WebSocket request",
    }
}

fn shared_item_fields(
    item: &shared::SharedItem,
    items: &BTreeMap<String, shared::SharedItem>,
) -> Vec<(&'static str, String)> {
    let mut fields = vec![
        ("Folder", folder_path_text(item, items)),
        ("Auth scheme", format!("{:?}", item.auth.scheme)),
        ("Auth key", item.auth.key.clone()),
        ("Auth value", item.auth.value.clone()),
    ];
    match &item.kind {
        shared::SharedKind::Folder {} => (),
        shared::SharedKind::Http {
            method,
            url,
            headers,
            body,
            ..
        } => {
            fields.push(("HTTP method", method.clone()));
            fields.push(("URL", url.clone()));
            fields.push(("Headers", shared_header_rows(headers)));
            fields.push(("Body", shared_body_text(body)));
        }
        shared::SharedKind::Grpc {
            endpoint,
            method,
            metadata,
            message,
            ..
        } => {
            fields.push(("gRPC endpoint", endpoint.clone()));
            fields.push(("gRPC method", method.clone()));
            fields.push(("Metadata", metadata.clone()));
            fields.push(("Message", message.clone()));
        }
        shared::SharedKind::WebSocket {
            endpoint,
            headers,
            message,
            ..
        } => {
            fields.push(("WebSocket endpoint", endpoint.clone()));
            fields.push(("Headers", headers.clone()));
            fields.push(("Message", message.clone()));
        }
    }
    fields
}

pub(super) struct TrustCard {
    title: String,
    note: &'static str,
    fields: Vec<(&'static str, Option<String>, String)>,
}

impl TrustCard {
    fn new(
        item: &shared::SharedItem,
        before: Option<&shared::SharedItem>,
        items: &BTreeMap<String, shared::SharedItem>,
        note: &'static str,
    ) -> Self {
        let mut old: BTreeMap<_, _> = before
            .into_iter()
            .flat_map(|item| shared_item_fields(item, items))
            .collect();
        let fields = shared_item_fields(item, items)
            .into_iter()
            .filter_map(|(field, current)| {
                let previous = old.remove(field);
                (previous.as_ref() != Some(&current) && (previous.is_some() || !current.is_empty()))
                    .then_some((field, previous, current))
            })
            .collect();
        Self {
            title: format!("{} · {}", shared_item_kind(item), item.name),
            note,
            fields,
        }
    }

    fn view(&self) -> El {
        let mut card = col()
            .gap(4.)
            .padding(10.)
            .radius(6.)
            .fill(rgb(WELL))
            .border(1., rgb(EDGE))
            .child(bold(&self.title, 12., INK).wrap_anywhere());
        if !self.note.is_empty() {
            card = card.child(hint(self.note));
        }
        for (field, old, value) in &self.fields {
            card = card.child(match old {
                Some(old) => diff_field(field, old, value),
                None => trust_field(field, value),
            });
        }
        card
    }
}

fn trust_field(name: &str, value: &str) -> El {
    col()
        .gap(2.)
        .child(caption(name, 11., 510., SOFT))
        .child(label(value, 12., SOFT).wrap_anywhere())
}

fn diff_field(name: &str, old: &str, new: &str) -> El {
    col()
        .gap(2.)
        .child(caption(name, 11., 510., SOFT))
        .child(label(&format!("Before: {old}"), 12., SOFT).wrap_anywhere())
        .child(label(&format!("Now: {new}"), 12., INK).wrap_anywhere())
}

fn summarize_item(item: Option<&shared::SharedItem>) -> String {
    let Some(item) = item else {
        return "Deleted".into();
    };
    let auth = format!("{:?}", item.auth.scheme);
    match &item.kind {
        shared::SharedKind::Folder {} => {
            let mut summary = format!("Folder: {}\nAuth: {auth}", item.name);
            let description = item.description.trim();
            if !description.is_empty() {
                summary.push('\n');
                summary.push_str(description);
            }
            summary
        }
        shared::SharedKind::Http {
            method,
            url,
            params,
            headers,
            body,
            ..
        } => format!(
            "{method} {url}\nName: {} · Auth: {auth}\nParams: {} · Headers: {} · Body: {}",
            item.name,
            params.len(),
            headers.len(),
            body_summary(body),
        ),
        shared::SharedKind::Grpc {
            endpoint, method, ..
        } => {
            format!(
                "gRPC {endpoint} ({method})\nName: {} · Auth: {auth}",
                item.name
            )
        }
        shared::SharedKind::WebSocket { endpoint, .. } => {
            format!("WebSocket {endpoint}\nName: {} · Auth: {auth}", item.name)
        }
    }
}

impl State {
    pub(crate) fn add_workspace(&mut self) {
        self.show(Dialog::AddWorkspace);
    }
    pub(crate) fn connect_with_origin(&mut self, origin: &str) {
        self.show(Dialog::AddWorkspace);
        self.input = origin.to_owned();
    }
    pub(crate) fn show_connections(&mut self) {
        self.show(Dialog::Connections);
    }
    pub(crate) fn confirm_add(&mut self) {
        if self.dialog != Dialog::AddWorkspace || self.team.busy {
            return;
        }
        if self.team.selection.is_some() {
            return self.link_selected();
        }
        let origin = match normalize_server_input(&self.input) {
            Ok(url) => url,
            Err(e) => return self.notify(&e),
        };
        if self.detail.trim().is_empty() {
            return self.notify("Enter your personal API key.");
        }
        let key = self.detail.trim().to_owned();
        self.detail.clear();
        let expected = self
            .team
            .links
            .values()
            .find(|l| l.origin == origin && !l.forgotten)
            .map(|l| l.instance_id.clone());
        self.team.busy = true;
        let attempt = self.team.attempt;
        self.team.spawn(move || {
            let result = Selection::discover(origin, key, expected);
            Box::new(move |s| {
                s.team.busy = false;
                if s.team.attempt != attempt || s.dialog != Dialog::AddWorkspace {
                    return;
                }
                match result {
                    Ok(mut sel) => {
                        let account = sel.account();
                        let active: BTreeSet<_> = s
                            .team
                            .links
                            .values()
                            .filter(|l| !l.detached && !l.locked && l.account() == account)
                            .map(|l| l.workspace_id.clone())
                            .collect();
                        sel.selected.retain(|id| !active.contains(id));
                        s.team.selection = Some(sel);
                    }
                    Err(e) => s.notify(&e),
                }
            })
        });
    }

    fn link_selected(&mut self) {
        let Some(selection) = self.team.selection.take() else {
            return;
        };
        let account = selection.account();
        let previous: BTreeMap<_, _> = self
            .team
            .links
            .iter()
            .filter(|(_, l)| l.account() == account)
            .map(|(id, l)| (l.workspace_id.clone(), id.clone()))
            .collect();
        if selection.selected.is_empty() && previous.is_empty() {
            self.team.selection = Some(selection);
            return self.notify("Choose at least one workspace.");
        }
        self.team.busy = true;
        let attempt = self.team.attempt;
        self.team.spawn(move || {
            let mut added = Vec::new();
            let mut failed = Vec::new();
            for assignment in &selection.workspaces {
                if !selection.selected.contains(&assignment.id) {
                    continue;
                }
                match selection.add(assignment, previous.get(&assignment.id).map(String::as_str)) {
                    Ok(data) => added.push(data),
                    Err(e) => {
                        failed.push((assignment.id.clone(), format!("{}: {e}", assignment.name)))
                    }
                }
            }
            let use_key = !added.is_empty() || !previous.is_empty();
            let stored = use_key && !cfg!(windows) && vault::set(&account, &selection.key).is_ok();
            Box::new(move |s| {
                s.team.busy = false;
                let first = added.first().map(|(info, _)| info.id.clone());
                for (info, link) in added {
                    s.team.opened(&info.id, Some(link));
                    if !s.workspaces.iter().any(|w| w.id == info.id) {
                        s.workspaces.push(info);
                    }
                }
                if use_key {
                    for (id, l) in &s.team.links {
                        if l.account() == account {
                            s.team.schedule.entry(id.clone()).or_default().next = None;
                        }
                    }
                    s.team.keys.insert(account, selection.key.clone());
                }
                let current = s.team.attempt == attempt && s.dialog == Dialog::AddWorkspace;
                if !failed.is_empty() {
                    if current {
                        let mut retry = selection;
                        retry.selected = failed.iter().map(|(id, _)| id.clone()).collect();
                        s.team.selection = Some(retry);
                    }
                    let errors = failed
                        .into_iter()
                        .map(|(_, e)| e)
                        .collect::<Vec<_>>()
                        .join(" · ");
                    return s.notify(&format!("{errors} Retry the selected workspaces."));
                }
                if current {
                    s.dismiss();
                    if let Some(id) = first {
                        s.switch_workspace(&id);
                        if !stored {
                            s.notify("Connected. API key is kept in memory for this session.");
                        }
                        return;
                    }
                }
                if !stored {
                    s.notify("Connected. API key is kept in memory for this session.");
                } else if first.is_none() {
                    s.notify("API key updated.");
                }
            })
        });
    }

    fn add_panel(&self) -> El {
        let mut content = col().gap(10.);
        let mut buttons = line(8.)
            .child(secondary("Cancel", State::dismiss))
            .child(spacer());
        if self.team.busy {
            content = content.child(hint("Checking the server and workspace access…"));
        } else if let Some(sel) = &self.team.selection {
            content = content
                .child(bold(
                    &format!("{} · {}", sel.origin, sel.member_name),
                    13.,
                    INK,
                ))
                .child(hint(
                    "Choose one or more workspaces. Existing links keep their drafts and history.",
                ));
            let account = sel.account();
            let mut rows = col().max_h(224.).gap(6.).scroll(Default::default());
            let mut existing = false;
            for w in &sel.workspaces {
                let added = self.team.links.values().any(|l| {
                    l.account() == account && l.workspace_id == w.id && !l.detached && !l.locked
                });
                existing |= added;
                let id = w.id.clone();
                let selected = sel.selected.contains(&id);
                let toggle = if added {
                    hint("Connected")
                } else {
                    secondary(if selected { "✓ Selected" } else { "Select" }, move |s| {
                        if let Some(sel) = &mut s.team.selection
                            && !sel.selected.remove(&id)
                        {
                            sel.selected.insert(id.clone());
                        }
                    })
                };
                rows = rows.child(line(10.).h(32.).children([
                    bold(&w.name, 13., INK).min_w(0.).grow(1.).truncate(),
                    hint(&format!("{:?}", w.role)),
                    toggle,
                ]));
            }
            content = content.child(rows);
            buttons = buttons.child(if sel.selected.is_empty() && !existing {
                primary_disabled("Add workspace", "Choose at least one workspace.")
            } else if sel.selected.is_empty() {
                primary("Update API key", |s, _| s.confirm_add())
            } else if sel.selected.len() == 1 {
                primary("Add workspace", |s, _| s.confirm_add())
            } else {
                primary(&format!("Add {} workspaces", sel.selected.len()), |s, _| {
                    s.confirm_add()
                })
            });
            if sel.workspaces.is_empty() {
                content = content.child(hint(
                    "No assignments. Ask the server admin to grant access.",
                ));
            }
        } else {
            content = content.children([
                named_field(
                    "Server URL",
                    fields::input(
                        self,
                        "server-origin",
                        &self.input,
                        "https://team.example or http://localhost:8080",
                        |s, v| {
                            if let Some((url, key)) = split_connect_paste(&v) {
                                s.input = url;
                                s.detail = key;
                            } else {
                                s.input = v;
                            }
                        },
                    )
                    .autofocus(),
                ),
                named_field(
                    "API key",
                    fields::secret(
                        self,
                        "server-key",
                        &self.detail,
                        "Personal API key",
                        |s, v| {
                            if let Some((url, key)) = split_connect_paste(&v) {
                                s.input = url;
                                s.detail = key;
                            } else {
                                s.detail = v;
                            }
                        },
                    ),
                ),
                hint("Enter the Server URL and API key from your admin (or paste 'Copy both' into either field)."),
            ]);
            buttons = buttons.child(primary("Connect", |s, _| s.confirm_add()));
        }
        frame("Connect server", 520., content, Some(buttons))
    }

    fn ask_disconnect(&mut self, id: &str, all_for_account: bool) {
        self.show(Dialog::TeamDisconnect(all_for_account));
        self.target = id.to_owned();
    }

    fn disconnect(&mut self, all_for_account: bool) {
        if self.team.busy {
            return;
        }
        let Some(link) = self.team.links.get(&self.target) else {
            return;
        };
        let account = link.account();
        let ids: Vec<_> = if all_for_account {
            self.team
                .links
                .iter()
                .filter(|(_, l)| l.account() == account)
                .map(|(id, _)| id.clone())
                .collect()
        } else {
            vec![self.target.clone()]
        };
        let forget_key = !self
            .team
            .links
            .iter()
            .any(|(id, l)| !ids.contains(id) && !l.forgotten && l.account() == account);
        if ids
            .iter()
            .any(|id| self.team.schedule.get(id).is_some_and(|s| s.running))
        {
            return self.notify("Sync in progress. Try again in a moment.");
        }
        let job = super::PendingDisconnect {
            ids,
            account,
            forget_key,
            reopen_connections: true,
        };
        if job.ids.iter().any(|id| id == self.workspace_id()) {
            self.team.pending_disconnect = Some(job);
            if !self.switch_workspace(storage::DEFAULT_WORKSPACE) {
                self.team.pending_disconnect = None;
            }
            return;
        }
        self.execute_disconnect(job);
    }

    pub(crate) fn run_pending_disconnect(&mut self) {
        if let Some(job) = self.team.pending_disconnect.take() {
            self.execute_disconnect(job);
        }
    }

    fn execute_disconnect(&mut self, job: super::PendingDisconnect) {
        self.team.busy = true;
        let super::PendingDisconnect {
            ids,
            account,
            forget_key,
            reopen_connections,
        } = job;
        self.team.spawn(move || {
            let mut removed = Vec::new();
            let mut error = None;
            for id in ids {
                let result = (|| -> Result<(), String> {
                    let mut store = storage::Store::open(&id)?;
                    let mut link = Link::load(&store)?.ok_or("Missing workspace link.")?;
                    link.detached = true;
                    link.forgotten = true;
                    link.changed();
                    let ws = store.load()?;
                    store.commit_sync(&ws, &[], &[], &link.encode()?)?;
                    drop(store);
                    storage::remove_workspace(&id)?;
                    Ok(())
                })();
                match result {
                    Ok(()) => removed.push(id),
                    Err(e) => {
                        error = Some(e);
                        break;
                    }
                }
            }
            if error.is_none() && forget_key && !cfg!(windows) {
                let _ = vault::remove(&account);
            }
            Box::new(move |s| {
                s.team.busy = false;
                for id in &removed {
                    s.team.links.remove(id);
                    s.team.schedule.remove(id);
                    s.workspaces.retain(|w| w.id != *id);
                }
                if forget_key && error.is_none() {
                    s.team.keys.remove(&account);
                }
                if reopen_connections
                    && matches!(
                        s.dialog,
                        Dialog::TeamDisconnect(_) | Dialog::Connections | Dialog::None
                    )
                {
                    if !s.team.links.is_empty() {
                        s.show_connections();
                    } else {
                        s.dismiss();
                    }
                }
                if let Some(error) = error {
                    s.notify(&error);
                } else if removed.len() > 1 {
                    s.notify("Disconnected server.");
                } else {
                    s.notify("Disconnected workspace.");
                }
            })
        });
    }

    fn connections_panel(&self) -> El {
        let mut rows = col().gap(10.).h(288.).scroll(Default::default());
        let has_links = self
            .team
            .links
            .values()
            .any(|link| !link.forgotten && !link.detached);
        if !has_links {
            rows = rows.child(hint(
                "No connected servers yet. Connect a server to sync team workspaces.",
            ));
        }
        for (id, l) in &self.team.links {
            if l.forgotten || l.detached {
                continue;
            }
            let status = self.team.schedule.get(id);
            let name = l.label();
            let stamp = chrono::DateTime::from_timestamp(l.last_sync, 0)
                .map(|v| {
                    let local = v.with_timezone(&chrono::Local);
                    if local.date_naive() == chrono::Local::now().date_naive() {
                        local.format("%H:%M").to_string()
                    } else {
                        local.format("%d %b %H:%M").to_string()
                    }
                })
                .unwrap_or_default();
            let state = if l.locked {
                "Access removed"
            } else if status.is_some_and(|s| s.show_progress(l)) {
                "Syncing…"
            } else if status.is_some_and(|s| !s.error.is_empty()) {
                "Sync paused"
            } else {
                "Synced"
            };
            let mut parts = Vec::new();
            if !l.member_name.is_empty() {
                parts.push(l.member_name.clone());
            }
            parts.push(state.to_owned());
            if !stamp.is_empty() {
                parts.push(stamp);
            }
            let pending = l.queue.pending();
            if pending > 0 {
                parts.push(format!("{pending} pending"));
            }
            let conflicts = l.queue.conflict_count();
            if conflicts > 0 {
                parts.push(format!(
                    "{conflicts} conflict{}",
                    if conflicts == 1 { "" } else { "s" }
                ));
            }
            let review = self.team_review_count(id);
            if review > 0 {
                parts.push(format!("{review} to review"));
            }
            let role = row()
                .center()
                .h(17.)
                .px(5.)
                .radius(4.)
                .border(1., rgb(EDGE))
                .child(caption(&format!("{:?}", l.role), 11., 500., MUT));
            let header = line(8.)
                .child(
                    bold(&name, 13., INK)
                        .truncate_middle()
                        .help(&name)
                        .grow(1.)
                        .min_w(0.),
                )
                .children((id == self.workspace_id()).then(|| badge("Active")))
                .child(role);
            let mut card = col()
                .gap(8.)
                .padding(12.)
                .radius(8.)
                .fill(rgb(WELL))
                .border(1., rgb(EDGE))
                .child(header)
                .child(hint(&parts.join(" · ")));
            if l.locked {
                card = card.child(hint(
                    "Access removed on the server. Disconnect or ask your admin to restore access.",
                ));
            }
            if let Some(status) = status
                && !status.error.is_empty()
            {
                card = card.child(label(&status.error, 12., WARNING).wrap_anywhere());
            }
            let mut actions = line(6.);
            if !l.locked && id != self.workspace_id() {
                let local = id.clone();
                actions = actions.child(secondary("Open", move |s| {
                    s.switch_workspace(&local);
                }));
            }
            if !l.locked {
                let local = id.clone();
                actions = actions.child(secondary("Sync now", move |s| s.sync_now(&local)));
            }
            if status.is_some_and(|st| !st.error.is_empty()) {
                let origin = l.origin.clone();
                actions = actions.child(secondary("Update key…", move |s| {
                    s.connect_with_origin(&origin)
                }));
            }
            let local = id.clone();
            actions = actions.child(secondary("Disconnect…", move |s| {
                s.ask_disconnect(&local, false)
            }));
            let active_on_account = self
                .team
                .links
                .values()
                .filter(|v| !v.forgotten && !v.detached && v.account() == l.account())
                .count();
            if active_on_account > 1 {
                let local = id.clone();
                actions = actions.child(secondary("Disconnect server…", move |s| {
                    s.ask_disconnect(&local, true)
                }));
            }
            card = card.child(actions);
            if id == self.workspace_id() {
                for conflict in l.queue.conflicts() {
                    let name = conflict
                        .local
                        .as_ref()
                        .or(conflict.server.as_ref())
                        .or(conflict.base.as_ref())
                        .map_or("Deleted item", |i| i.name.as_str());
                    let title = format!("Conflict · {name} · {} pending", conflict.remaining);
                    let generation = l.generation.clone();
                    card = card.child(
                        line(10.)
                            .child(label(&title, 13., WARNING).truncate().min_w(0.).grow(1.))
                            .child(secondary("Review…", move |s| {
                                s.show(Dialog::TeamReview);
                                s.team.review = Some((conflict.clone(), generation.clone()));
                            })),
                    );
                }
            }
            rows = rows.child(card);
        }
        frame(
            "Connections",
            620.,
            rows,
            Some(line(8.).children([
                secondary("Close", State::dismiss),
                spacer(),
                primary("Connect server", |s, _| s.add_workspace()),
            ])),
        )
    }

    pub(super) fn resolve_team(&mut self, choice: Choice) {
        let Some((conflict, generation)) = &self.team.review else {
            return;
        };
        let Some(mut link) = self.link().cloned() else {
            return;
        };
        if &link.generation != generation && !link.queue.same_review(conflict) {
            self.show_connections();
            return self.notify("The workspace changed. Review the latest copy.");
        }
        if !link.writable() && !matches!(choice, Choice::Server) {
            return self.notify("Editor access required.");
        }
        if self.team.busy {
            return;
        }
        let reviewed = conflict.id.clone();
        let version = conflict.server_version;
        let generation = link.generation.clone();
        if let Err(e) = link.resolve_reviewed(&reviewed, choice) {
            return self.notify(&e);
        }
        if let Some(item) = link.queue.approved(&reviewed)
            && let Err(e) = model::sharing::check_secrets(&self.ws, item)
        {
            return self.notify(&e);
        }
        let account = link.account();
        let cached = self.team.keys.get(&account).cloned();
        let id = self.workspace_id().to_owned();
        let attempt = self.team.attempt;
        self.team.busy = true;
        self.team.spawn(move || {
            let current = cached
                .map_or_else(|| vault::get(&account), Ok)
                .and_then(|key| link.review_current(&key, &reviewed, version));
            Box::new(move |s| {
                s.team.busy = false;
                if s.team.attempt != attempt
                    || s.dialog != Dialog::TeamReview
                    || s.workspace_id() != id
                {
                    return;
                }
                let valid = match current {
                    Ok(valid) => valid,
                    Err(e) => return s.notify(&e),
                };
                if !valid || s.link().is_none_or(|l| l.generation != generation) {
                    s.team.schedule.entry(id).or_default().next = None;
                    s.show_connections();
                    return s.notify(
                        "Access or content changed. Sync again and review the latest copy.",
                    );
                }
                if let Some(item) = link.queue.approved(&reviewed)
                    && let Err(e) = model::sharing::check_secrets(&s.ws, item)
                {
                    return s.notify(&e);
                }
                link.changed();
                if let Err(e) = s.install_remote(link) {
                    return s.notify(&e);
                }
                s.team.schedule.entry(id).or_default().next = None;
                s.show_connections();
            })
        });
    }

    pub(super) fn trust_team_changes(&mut self) {
        let workspace = self.workspace_id().to_owned();
        let ids = std::mem::take(&mut self.team.trust);
        {
            let Some(link) = self.team.links.get_mut(&workspace) else {
                return;
            };
            for id in &ids {
                link.unreviewed.remove(id);
            }
            link.changed();
        }
        self.dismiss();
        self.write_snapshot(None);
        self.notify("Changes trusted on this device.");
    }

    pub(super) fn trust_cards(&self, targets: &[&model::Request]) -> Vec<TrustCard> {
        let Some(link) = self.link() else {
            return Vec::new();
        };
        let items = link.queue.items();
        let mut cards = Vec::new();
        let targets: BTreeMap<_, _> = targets.iter().map(|r| (&r.id, *r)).collect();
        for id in &self.team.trust {
            let saved = items.get(id);
            let before = link.unreviewed.get(id).and_then(Option::as_ref);
            let target = targets.get(id);
            let outgoing = target.and_then(|request| {
                let item = model::sharing::project_request(&self.ws, request).ok()?;
                (request.unsafe_fields().is_empty()
                    && model::sharing::check_secrets(&self.ws, &item).is_ok())
                .then_some(item)
            });
            let draft = target.is_some() && (outgoing.is_none() || outgoing.as_ref() != saved);
            if draft {
                if let Some(item) = &outgoing {
                    let note = if saved.is_some() {
                        "Draft to send"
                    } else {
                        "Copy of a team change that needs review"
                    };
                    cards.push(TrustCard::new(item, None, &items, note));
                } else {
                    cards.push(TrustCard {
                        title: "Draft to send".into(),
                        note: "This draft has private or unsupported fields. Check it in the editor before sending.",
                        fields: Vec::new(),
                    });
                }
            }
            if let Some(item) = saved {
                let note = if draft {
                    "Saved version for collection runs"
                } else if before.is_none() {
                    "Team request or folder to review"
                } else {
                    ""
                };
                cards.push(TrustCard::new(
                    item,
                    before.filter(|_| !draft),
                    &items,
                    note,
                ));
            }
        }
        cards
    }

    fn trust_panel(&self) -> El {
        let body = col()
            .key("team-trust-changes")
            .gap(8.)
            .max_h(324.)
            .scroll(Default::default())
            .child(hint(
                "Review the changes before trusting them on this device.",
            ))
            .children(self.team.trust_cards.iter().map(TrustCard::view));
        frame(
            "Review team changes",
            620.,
            body,
            Some(line(8.).children([
                secondary("Cancel", State::dismiss),
                spacer(),
                primary("Trust", |s, _| s.trust_team_changes()),
            ])),
        )
    }

    fn review_panel(&self) -> El {
        let Some((c, _)) = &self.team.review else {
            return hint("Reopen the comparison.");
        };
        let mut actions = line(8.)
            .child(secondary("Later", State::show_connections))
            .child(spacer());
        let mut body = col().gap(8.).child(hint(&format!(
            "Review the first of {} pending saves. Later saves stay separate.",
            c.remaining
        )));
        if self.team.busy {
            return frame(
                "Review conflict",
                670.,
                hint("Checking access and the current server version…"),
                Some(actions),
            );
        }
        if self.team.merge {
            body = body
                .child(hint(
                    "Edit this private template. Keep the item ID. No request will run.",
                ))
                .child(
                    fields::multiline(
                        self,
                        "team-merge",
                        &self.detail,
                        "Shared template JSON",
                        |s, v| s.detail = v,
                    )
                    .h(242.)
                    .w_full(),
                );
            actions = actions.child(primary("Confirm merge", |s, _| match serde_json::from_str(
                &s.detail,
            ) {
                Ok(item) => s.resolve_team(Choice::Merge(item)),
                Err(_) => s.notify("Invalid shared template. Review the JSON fields."),
            }));
        } else {
            let time = |date| {
                chrono::DateTime::from_timestamp(date, 0)
                    .filter(|_| date > 0)
                    .map(|d| {
                        d.with_timezone(&chrono::Local)
                            .format("%d %b %Y %H:%M:%S")
                            .to_string()
                    })
                    .unwrap_or_default()
            };
            let server_time = time(c.saved_at);
            let your_time = time(c.saves.first().map_or(0, |s| s.saved_at));
            let server_meta = if c.author.is_empty() {
                server_time
            } else {
                format!("{} · {server_time}", c.author)
            };
            let mut changes = col().gap(8.).h(256.).scroll(Default::default());
            for (title, meta, item) in [
                ("Server version", server_meta, c.server.as_ref()),
                ("Your version", your_time, c.local.as_ref()),
            ] {
                changes = changes.child(
                    col()
                        .gap(4.)
                        .padding(10.)
                        .radius(6.)
                        .fill(rgb(WELL))
                        .border(1., rgb(EDGE))
                        .child(bold(title, 12., INK))
                        .child(hint(&meta))
                        .child(label(&summarize_item(item), 12., SOFT).wrap_anywhere()),
                );
            }
            body = body.child(changes);
            actions = actions.child(secondary("Use server", |s| s.resolve_team(Choice::Server)));
            if self.link().is_some_and(|l| l.writable()) {
                if let Some(item) = c.local.as_ref().or(c.server.as_ref()) {
                    let data = serde_json::to_string_pretty(item).unwrap_or_default();
                    actions = actions.child(secondary("Edit JSON…", move |s| {
                        s.team.merge = true;
                        s.detail = data.clone();
                    }));
                }
                actions = actions.child(primary(
                    if c.server.is_none() {
                        "Confirm restore"
                    } else if c.local.is_none() {
                        "Confirm deletion"
                    } else {
                        "Keep mine"
                    },
                    |s, _| s.resolve_team(Choice::Mine),
                ));
            }
        }
        frame("Review conflict", 670., body, Some(actions))
    }

    pub(crate) fn team_panel(&self) -> El {
        match self.dialog {
            Dialog::AddWorkspace => self.add_panel(),
            Dialog::TeamReview => self.review_panel(),
            Dialog::TeamTrust => self.trust_panel(),
            Dialog::TeamDisconnect(all_for_account) => {
                let Some(l) = self.team.links.get(&self.target) else {
                    return hint("Workspace not found.");
                };
                let title = if all_for_account {
                    "Disconnect server?"
                } else {
                    "Disconnect workspace?"
                };
                let affected: Vec<_> = if all_for_account {
                    self.team
                        .links
                        .values()
                        .filter(|v| v.account() == l.account())
                        .collect()
                } else {
                    vec![l]
                };
                let mut list = col().gap(6.);
                for v in affected {
                    let name = v.label();
                    let pending = v.queue.pending();
                    list = list.child(
                        line(8.)
                            .child(
                                label(&name, 13., INK)
                                    .min_w(0.)
                                    .grow(1.)
                                    .truncate_middle()
                                    .help(&name),
                            )
                            .children(
                                (pending > 0)
                                    .then(|| label(&format!("{pending} unsent"), 12., WARNING)),
                            ),
                    );
                }
                let content = col().gap(10.).child(list).child(hint(
                    "Removes the synced copy from this device. Nothing on the server is deleted.",
                ));
                frame(
                    title,
                    540.,
                    content,
                    Some(line(8.).children([
                        secondary("Cancel", State::show_connections),
                        spacer(),
                        primary("Disconnect", move |s, _| s.disconnect(all_for_account)),
                    ])),
                )
            }
            _ => self.connections_panel(),
        }
    }
}
