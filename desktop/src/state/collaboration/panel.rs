use super::{Choice, ConnectMode, Dialog, Link, Selection, State, backend, vault};
use crate::{
    dialogs::{action, frame, hint, named_field, primary, primary_disabled, secondary},
    fields,
    ui::*,
};
use shared::Role;
use std::collections::{BTreeMap, BTreeSet};
use sync_client::Client;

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

enum LoginOutcome {
    SetupRequired(shared::Info),
    PasswordChange {
        selection: Selection,
        temporary: String,
    },
    Ready {
        selection: Selection,
        stored: bool,
        previous: Option<String>,
    },
}

fn store_session_key(selection: &Selection) -> (bool, Option<String>) {
    super::store_key_for(&selection.account(), &selection.key)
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
        match self.team.connect_mode {
            ConnectMode::ApiKey => self.confirm_add_api_key(),
            ConnectMode::Password => self.confirm_add_password(),
            ConnectMode::FirstRunSetup => self.confirm_add_setup(),
            ConnectMode::ForcePasswordChange => self.confirm_add_force_password(),
        }
    }

    fn confirm_add_api_key(&mut self) {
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

    fn expected_instance_for_origin(&self, origin: &str) -> Option<String> {
        self.team
            .accounts
            .values()
            .find(|a| a.origin == origin)
            .map(|a| a.instance_id.clone())
            .or_else(|| {
                self.team
                    .links
                    .values()
                    .find(|l| l.origin == origin && !l.forgotten)
                    .map(|l| l.instance_id.clone())
            })
    }

    pub(super) fn confirm_add_password(&mut self) {
        let origin = match normalize_server_input(&self.input) {
            Ok(url) => url,
            Err(e) => return self.notify(&e),
        };
        let email = self.team.connect_email.trim().to_owned();
        if email.is_empty() {
            return self.notify("Enter your email address.");
        }
        let password = std::mem::take(&mut self.team.connect_password);
        self.team.connect_password_confirm.clear();
        if password.is_empty() {
            return self.notify("Enter your password.");
        }
        let otp = self.team.otp_input.trim().to_owned();
        let retry_password = password.clone();
        let expected = self.expected_instance_for_origin(&origin);
        let attempt = self.team.attempt;
        self.team.busy = true;
        self.team.spawn(move || {
            let result = (|| -> Result<LoginOutcome, backend::AuthError> {
                let info = Client::probe(&origin, expected.as_deref())
                    .map_err(|e| backend::AuthError::message(e.to_string()))?;
                if info.setup_required {
                    return Ok(LoginOutcome::SetupRequired(info));
                }
                let selection = Selection::login_password(
                    origin.clone(),
                    email.clone(),
                    password.clone(),
                    (!otp.is_empty()).then_some(otp.clone()),
                    expected.clone(),
                )?;
                if selection.must_change_password {
                    return Ok(LoginOutcome::PasswordChange {
                        selection,
                        temporary: password,
                    });
                }
                let (stored, previous) = store_session_key(&selection);
                Ok(LoginOutcome::Ready {
                    selection,
                    stored,
                    previous,
                })
            })();
            Box::new(move |s| {
                s.team.busy = false;
                if s.team.attempt != attempt || s.dialog != Dialog::AddWorkspace {
                    if let Ok(outcome) = &result {
                        match outcome {
                            LoginOutcome::Ready {
                                selection,
                                stored,
                                previous,
                            } => {
                                super::cleanup_orphaned_selection(
                                    selection,
                                    *stored,
                                    previous.clone(),
                                );
                            }
                            LoginOutcome::PasswordChange { selection, .. } => {
                                super::cleanup_orphaned_selection(selection, false, None);
                            }
                            LoginOutcome::SetupRequired(_) => {}
                        }
                    }
                    return;
                }
                match result {
                    Ok(LoginOutcome::SetupRequired(info)) => {
                        s.team.connect_mode = ConnectMode::FirstRunSetup;
                        s.team.connect_server_name = if info.name.is_empty() {
                            "Aether".into()
                        } else {
                            info.name
                        };
                        s.team.connect_name.clear();
                        s.team.connect_password.clear();
                        s.team.connect_password_confirm.clear();
                    }
                    Ok(LoginOutcome::PasswordChange {
                        selection,
                        temporary,
                    }) => {
                        s.team.connect_mode = ConnectMode::ForcePasswordChange;
                        s.team.selection = Some(selection);
                        s.team.pending_password = temporary;
                        s.team.connect_password.clear();
                        s.team.connect_password_confirm.clear();
                        s.team.otp_input.clear();
                    }
                    Ok(LoginOutcome::Ready {
                        selection, stored, ..
                    }) => {
                        s.team.otp_input.clear();
                        s.complete_connect(selection, stored);
                    }
                    Err(error) => {
                        if matches!(
                            error.code,
                            Some("two_factor_required" | "invalid_two_factor")
                        ) {
                            s.team.connect_password = retry_password.clone();
                        }
                        s.notify(&error.message);
                    }
                }
            })
        });
    }

    fn confirm_add_setup(&mut self) {
        let origin = match normalize_server_input(&self.input) {
            Ok(url) => url,
            Err(e) => return self.notify(&e),
        };
        let email = self.team.connect_email.trim().to_owned();
        if email.is_empty() {
            return self.notify("Enter the administrator email address.");
        }
        let name = self.team.connect_name.trim().to_owned();
        let server_name = self.team.connect_server_name.trim().to_owned();
        let password = std::mem::take(&mut self.team.connect_password);
        let confirm = std::mem::take(&mut self.team.connect_password_confirm);
        if !(8..=256).contains(&password.len()) {
            return self.notify("Password must be between 8 and 256 characters.");
        }
        if password != confirm {
            return self.notify("Passwords do not match.");
        }
        let attempt = self.team.attempt;
        self.team.busy = true;
        self.team.spawn(move || {
            let result = (|| -> Result<(Selection, bool, Option<String>), String> {
                let selection = Selection::setup_server(
                    origin,
                    email,
                    (!name.is_empty()).then_some(name),
                    password,
                    (!server_name.is_empty()).then_some(server_name),
                )?;
                let (stored, previous) = store_session_key(&selection);
                Ok((selection, stored, previous))
            })();
            Box::new(move |s| {
                s.team.busy = false;
                if s.team.attempt != attempt || s.dialog != Dialog::AddWorkspace {
                    if let Ok((selection, stored, previous)) = &result {
                        super::cleanup_orphaned_selection(selection, *stored, previous.clone());
                    }
                    return;
                }
                match result {
                    Ok((selection, stored, _)) => s.complete_connect(selection, stored),
                    Err(e) => s.notify(&e),
                }
            })
        });
    }

    pub(super) fn confirm_add_force_password(&mut self) {
        let Some(selection) = self.team.selection.clone() else {
            return;
        };
        let new_password = self.team.connect_password.clone();
        let confirm = self.team.connect_password_confirm.clone();
        if !(8..=256).contains(&new_password.len()) {
            return self.notify("New password must be between 8 and 256 characters.");
        }
        if new_password != confirm {
            return self.notify("New passwords do not match.");
        }
        let current = self.team.pending_password.clone();
        if current.is_empty() {
            return self.notify("Sign in again to change your password.");
        }
        self.team.connect_password.clear();
        self.team.connect_password_confirm.clear();
        let attempt = self.team.attempt;
        self.team.busy = true;
        let otp = self.team.otp_input.trim().to_owned();
        self.team.spawn(move || {
            let result = (|| -> Result<(Selection, bool, Option<String>), backend::AuthError> {
                selection.change_password(
                    &current,
                    &new_password,
                    (!otp.is_empty()).then_some(otp.as_str()),
                )?;
                let mut updated = selection.clone();
                updated.must_change_password = false;
                let (stored, previous) = store_session_key(&updated);
                Ok((updated, stored, previous))
            })();
            Box::new(move |s| {
                s.team.busy = false;
                if s.team.attempt != attempt || s.dialog != Dialog::AddWorkspace {
                    if let Ok((selection, stored, previous)) = &result {
                        // Ok means the server already changed the password. That revokes
                        // the account's other sessions but keeps its manual API keys, so
                        // the previous token is restored only if the server still accepts it.
                        super::cleanup_orphaned_after_password_change(
                            selection,
                            *stored,
                            previous.clone(),
                        );
                    }
                    return;
                }
                match result {
                    Ok((selection, stored, _)) => {
                        s.team.pending_password.clear();
                        s.team.otp_input.clear();
                        s.complete_connect(selection, stored);
                    }
                    Err(error) => s.notify(&error.message),
                }
            })
        });
    }

    fn complete_connect(&mut self, selection: Selection, stored: bool) {
        let account_key = selection.account();
        self.team
            .keys
            .insert(account_key.clone(), selection.key.clone());
        self.team
            .accounts
            .insert(account_key.clone(), selection.account_record());
        self.team
            .available
            .insert(account_key, selection.workspaces.clone());
        self.team.connect_mode = ConnectMode::Password;
        self.team.connect_password.clear();
        self.team.connect_password_confirm.clear();
        self.team.pending_password.clear();
        self.team.selection = Some(selection);
        self.persist_accounts();
        if !stored && !cfg!(windows) {
            self.notify("Connected. Session is kept in memory for this session.");
        }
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
                if let Some(list) = s.team.available.get_mut(&account) {
                    list.retain(|assignment| !selection.selected.contains(&assignment.id));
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
        let mut buttons = line(8.);
        if self.team.busy {
            content = content.child(hint("Checking the server and workspace access…"));
            buttons = buttons
                .child(secondary("Cancel", State::dismiss))
                .child(spacer());
        } else if self.team.connect_mode == ConnectMode::FirstRunSetup
            && self.team.selection.is_none()
        {
            content = content.children([
                named_field(
                    "Server name",
                    fields::input(
                        self,
                        "team-server-name",
                        &self.team.connect_server_name,
                        "Aether",
                        |s, v| s.team.connect_server_name = v,
                    ),
                ),
                named_field(
                    "Your name",
                    fields::input(
                        self,
                        "team-owner-name",
                        &self.team.connect_name,
                        "e.g. Mira Chen",
                        |s, v| s.team.connect_name = v,
                    ),
                ),
                named_field(
                    "Admin email",
                    fields::input(
                        self,
                        "team-admin-email",
                        &self.team.connect_email,
                        "admin@example.com",
                        |s, v| s.team.connect_email = v,
                    ),
                ),
                named_field(
                    "Password",
                    fields::secret(
                        self,
                        "team-setup-password",
                        &self.team.connect_password,
                        "At least 8 characters",
                        |s, v| s.team.connect_password = v,
                    ),
                ),
                named_field(
                    "Confirm password",
                    fields::secret(
                        self,
                        "team-setup-confirm",
                        &self.team.connect_password_confirm,
                        "Repeat password",
                        |s, v| s.team.connect_password_confirm = v,
                    ),
                ),
                hint("This server has no administrator yet. Create the first admin account to continue."),
            ]);
            buttons = buttons
                .child(secondary("Cancel", State::dismiss))
                .child(spacer())
                .child(primary("Create admin account", |s, _| s.confirm_add()));
        } else if self.team.connect_mode == ConnectMode::ForcePasswordChange {
            let email = self
                .team
                .selection
                .as_ref()
                .map(|sel| sel.member_email.clone())
                .unwrap_or_default();
            content = content
                .child(bold(&email, 13., INK))
                .child(hint(
                    "This account must change its temporary password before continuing.",
                ))
                .child(named_field(
                    "New password",
                    fields::secret(
                        self,
                        "team-new-password",
                        &self.team.connect_password,
                        "At least 8 characters",
                        |s, v| s.team.connect_password = v,
                    ),
                ))
                .child(named_field(
                    "Confirm new password",
                    fields::secret(
                        self,
                        "team-confirm-password",
                        &self.team.connect_password_confirm,
                        "Repeat new password",
                        |s, v| s.team.connect_password_confirm = v,
                    ),
                ))
                .child(named_field(
                    "Authenticator or recovery code (optional)",
                    fields::secret(
                        self,
                        "team-force-password-otp",
                        &self.team.otp_input,
                        "Required for 2FA server admins",
                        |s, v| s.team.otp_input = v,
                    ),
                ));
            buttons = buttons
                .child(secondary("Cancel", State::dismiss))
                .child(spacer())
                .child(primary("Change password", |s, _| s.confirm_add()));
        } else if let Some(sel) = &self.team.selection {
            let account = sel.account();
            let connected = self.team.accounts.contains_key(&account);
            let member = if sel.member_email.is_empty() {
                sel.member_name.clone()
            } else {
                format!("{} · {}", sel.member_name, sel.member_email)
            };
            content = content
                .child(bold(&format!("{} · {member}", sel.origin), 13., INK))
                .child(hint(
                    "Choose one or more collections. Existing links keep their drafts and history.",
                ));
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
            if sel.workspaces.is_empty() {
                content = content.child(hint(if connected {
                    "No collections yet. Create one with New collection…"
                } else {
                    "No assignments. Ask the server admin to grant access."
                }));
            }
            buttons = buttons.child(if connected {
                secondary("Done", State::dismiss)
            } else {
                secondary("Cancel", State::dismiss)
            });
            buttons = buttons.child(spacer());
            if connected {
                let account_key = account.clone();
                buttons = buttons.child(secondary("New collection…", move |s| {
                    s.open_create_collection_dialog(Some(account_key.clone()))
                }));
            }
            if sel.selected.is_empty() && !existing {
                if !connected {
                    buttons = buttons.child(primary_disabled(
                        "Add workspace",
                        "Choose at least one workspace.",
                    ));
                }
            } else if sel.selected.is_empty() {
                buttons = buttons.child(primary("Update API key", |s, _| s.confirm_add()));
            } else if sel.selected.len() == 1 {
                buttons = buttons.child(primary("Add workspace", |s, _| s.confirm_add()));
            } else {
                buttons = buttons.child(primary(
                    &format!("Add {} workspaces", sel.selected.len()),
                    |s, _| s.confirm_add(),
                ));
            }
        } else {
            let api_key_mode = self.team.connect_mode == ConnectMode::ApiKey;
            let mut fields_col = col().gap(10.);
            fields_col = fields_col.child(named_field(
                "Server URL",
                fields::input(
                    self,
                    "server-origin",
                    &self.input,
                    "https://team.example or http://localhost:8080",
                    move |s, v| {
                        if let Some((url, key)) = split_connect_paste(&v) {
                            s.input = url;
                            s.detail = key;
                            s.team.connect_mode = ConnectMode::ApiKey;
                        } else {
                            s.input = v;
                        }
                    },
                )
                .autofocus(),
            ));
            if api_key_mode {
                fields_col = fields_col
                    .child(named_field(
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
                    ))
                    .child(hint(
                        "Enter the Server URL and API key from your admin (or paste 'Copy both' into either field).",
                    ));
                content = content.child(fields_col);
                buttons = buttons
                    .child(secondary("Cancel", State::dismiss))
                    .child(secondary("Use email & password instead", |s| {
                        s.team.connect_mode = ConnectMode::Password;
                        s.detail.clear();
                    }))
                    .child(spacer())
                    .child(primary("Connect", |s, _| s.confirm_add()));
            } else {
                fields_col = fields_col
                    .child(named_field(
                        "Email",
                        fields::input(
                            self,
                            "team-login-email",
                            &self.team.connect_email,
                            "you@example.com",
                            |s, v| s.team.connect_email = v,
                        ),
                    ))
                    .child(named_field(
                        "Password",
                        fields::secret(
                            self,
                            "team-login-password",
                            &self.team.connect_password,
                            "Your password",
                            |s, v| s.team.connect_password = v,
                        ),
                    ))
                    .child(named_field(
                        "Authenticator or recovery code (optional)",
                        fields::secret(
                            self,
                            "team-login-otp",
                            &self.team.otp_input,
                            "Required if 2FA is enabled",
                            |s, v| s.team.otp_input = v,
                        ),
                    ))
                    .child(hint(
                        "Sign in with the email and password your server admin gave you. On first sign-in you will choose a new password.",
                    ));
                content = content.child(fields_col);
                buttons = buttons
                    .child(secondary("Cancel", State::dismiss))
                    .child(secondary("Use API key instead", |s| {
                        s.team.connect_mode = ConnectMode::ApiKey;
                        s.team.connect_password.clear();
                    }))
                    .child(spacer())
                    .child(primary("Connect", |s, _| s.confirm_add()));
            }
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
        let origin = link.origin.clone();
        let instance_id = link.instance_id.clone();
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
        let account_known = self.team.accounts.contains_key(&account);
        let forget_key = if all_for_account {
            true
        } else if account_known {
            false
        } else {
            !self
                .team
                .links
                .iter()
                .any(|(id, l)| !ids.contains(id) && !l.forgotten && l.account() == account)
        };
        if ids
            .iter()
            .any(|id| self.team.schedule.get(id).is_some_and(|s| s.running))
        {
            return self.notify("Sync in progress. Try again in a moment.");
        }
        let session = self
            .team
            .accounts
            .get(&account)
            .is_some_and(|account| account.session);
        let job = super::PendingDisconnect {
            ids,
            account,
            forget_key,
            reopen_connections: true,
            sign_out: all_for_account,
            origin,
            instance_id,
            token: None,
            session,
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

    pub(super) fn execute_disconnect(&mut self, job: super::PendingDisconnect) {
        self.team.busy = true;
        let super::PendingDisconnect {
            ids,
            account,
            forget_key,
            reopen_connections,
            sign_out,
            origin,
            instance_id,
            token,
            session,
        } = job;
        self.team.spawn(move || {
            if sign_out {
                if session {
                    let token = token.or_else(|| {
                        if cfg!(windows) {
                            None
                        } else {
                            vault::get(&account).ok()
                        }
                    });
                    if let Some(token) = token
                        && let Ok(client) = Client::new(&origin, &token, Some(&instance_id))
                    {
                        let _ = client.logout();
                    }
                }
                if !cfg!(windows) {
                    let _ = vault::remove(&account);
                }
            } else if forget_key && !cfg!(windows) {
                let _ = vault::remove(&account);
            }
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
            Box::new(move |s| {
                s.team.busy = false;
                for id in &removed {
                    s.team.links.remove(id);
                    s.team.schedule.remove(id);
                    s.workspaces.retain(|w| w.id != *id);
                }
                if sign_out {
                    s.team.accounts.remove(&account);
                    s.team.available.remove(&account);
                    s.team.account_poll.remove(&account);
                    s.team.account_jobs.remove(&account);
                    s.team.keys.remove(&account);
                    s.persist_accounts();
                } else if forget_key && error.is_none() {
                    s.team.keys.remove(&account);
                }
                if reopen_connections
                    && matches!(
                        s.dialog,
                        Dialog::TeamDisconnect(_) | Dialog::Connections | Dialog::None
                    )
                {
                    if !s.team.links.is_empty() || !s.team.accounts.is_empty() {
                        s.show_connections();
                    } else {
                        s.dismiss();
                    }
                }
                if let Some(error) = error {
                    s.notify(&error);
                } else if sign_out || removed.len() > 1 {
                    s.notify("Disconnected server.");
                } else {
                    s.notify("Disconnected workspace.");
                }
            })
        });
    }

    fn connections_panel(&self) -> El {
        let mut rows = col().gap(10.).h(288.).scroll(Default::default());
        let has_accounts = !self.team.accounts.is_empty()
            || self
                .team
                .links
                .values()
                .any(|link| !link.forgotten && !link.detached);
        if !has_accounts {
            rows = rows.child(hint(
                "No connected servers yet. Connect a server to sync team collections.",
            ));
        }
        let mut account_keys: BTreeSet<String> = self.team.accounts.keys().cloned().collect();
        for link in self.team.links.values() {
            if !link.forgotten && !link.detached {
                account_keys.insert(link.account());
            }
        }
        for account_key in account_keys {
            let account = self.team.accounts.get(&account_key);
            let account_links: Vec<(&String, &Link)> = self
                .team
                .links
                .iter()
                .filter(|(_, l)| !l.forgotten && !l.detached && l.account() == account_key)
                .collect();
            let first = account_links.first().map(|(_, l)| *l);
            let origin = account
                .map(|a| a.origin.clone())
                .or_else(|| first.map(|l| l.origin.clone()))
                .unwrap_or_default();
            let server_name = account
                .map(|a| {
                    if a.server_name.is_empty() {
                        origin.clone()
                    } else {
                        a.server_name.clone()
                    }
                })
                .or_else(|| first.map(|l| l.origin.clone()))
                .unwrap_or_default();
            let member_email = account
                .map(|a| a.member_email.clone())
                .or_else(|| first.map(|l| l.member_email.clone()))
                .unwrap_or_default();
            let member_name = account
                .map(|a| a.member_name.clone())
                .or_else(|| first.map(|l| l.member_name.clone()))
                .unwrap_or_default();
            let is_server_admin = account.is_some_and(|a| a.is_server_admin);
            let mut group = col()
                .gap(8.)
                .padding(12.)
                .radius(8.)
                .fill(rgb(WELL))
                .border(1., rgb(EDGE));
            let mut meta = vec![origin.clone()];
            if !member_email.is_empty() {
                meta.push(member_email.clone());
            } else if !member_name.is_empty() {
                meta.push(member_name.clone());
            }
            let header = line(8.)
                .child(
                    bold(&server_name, 13., INK)
                        .truncate_middle()
                        .help(&server_name)
                        .grow(1.)
                        .min_w(0.),
                )
                .children(is_server_admin.then(|| badge("Server admin")));
            group = group.child(header).child(hint(&meta.join(" · ")));
            let mut account_actions = line(6.);
            let key_new = account_key.clone();
            account_actions = account_actions.child(secondary("New collection…", move |s| {
                s.open_create_collection_dialog(Some(key_new.clone()))
            }));
            let key_password = account_key.clone();
            account_actions = account_actions.child(secondary("Change password…", move |s| {
                s.open_password_dialog(&key_password)
            }));
            let key_refresh = account_key.clone();
            account_actions = account_actions.child(secondary("Refresh", move |s| {
                s.refresh_account(&key_refresh)
            }));
            let key_sign_out = account_key.clone();
            account_actions = account_actions.child(secondary("Sign out…", move |s| {
                s.sign_out_account(&key_sign_out)
            }));
            group = group.child(account_actions);

            for (id, l) in account_links {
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
                    .padding(10.)
                    .radius(6.)
                    .fill(rgb(EDITOR))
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
                if l.is_admin {
                    let key = account_key.clone();
                    let workspace_id = l.workspace_id.clone();
                    let workspace_name = l.name.clone();
                    actions = actions.child(secondary("Manage access…", move |s| {
                        s.open_access_dialog(&key, &workspace_id, &workspace_name)
                    }));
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
                group = group.child(card);
            }

            if let Some(assignments) = self.team.available.get(&account_key) {
                for assignment in assignments {
                    let linked = self
                        .team
                        .links
                        .values()
                        .any(|l| l.account() == account_key && l.workspace_id == assignment.id);
                    if linked {
                        continue;
                    }
                    let key_open = account_key.clone();
                    let workspace_id = assignment.id.clone();
                    let workspace_name = assignment.name.clone();
                    let mut actions = line(6.).child(secondary("Open", move |s| {
                        s.open_remote_collection(&key_open, &workspace_id)
                    }));
                    if assignment.is_admin {
                        let key = account_key.clone();
                        let workspace_id = assignment.id.clone();
                        let workspace_name2 = assignment.name.clone();
                        actions = actions.child(secondary("Manage access…", move |s| {
                            s.open_access_dialog(&key, &workspace_id, &workspace_name2)
                        }));
                    }
                    group = group.child(
                        line(10.)
                            .padding(8.)
                            .radius(6.)
                            .fill(rgb(EDITOR))
                            .border(1., rgb(EDGE))
                            .child(
                                col()
                                    .gap(4.)
                                    .grow(1.)
                                    .min_w(0.)
                                    .child(bold(&workspace_name, 13., INK).truncate())
                                    .child(hint(&format!("Invited · {:?}", assignment.role))),
                            )
                            .child(actions),
                    );
                }
            }
            rows = rows.child(group);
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

    fn password_panel(&self) -> El {
        let Some(account_key) = &self.team.password_account else {
            return hint("Choose a connected server first.");
        };
        let Some(account) = self.team.accounts.get(account_key) else {
            return hint("The server account is no longer connected.");
        };
        let server = if account.server_name.is_empty() {
            account.origin.clone()
        } else {
            format!("{} · {}", account.server_name, account.origin)
        };
        let content = col().gap(10.).children([
            bold(&server, 13., INK).truncate_middle(),
            hint(&format!("Signed in as {}", account.member_email)),
            named_field(
                "Current password",
                fields::secret(
                    self,
                    "team-current-password",
                    &self.detail,
                    "Current password",
                    |s, v| s.detail = v,
                ),
            ),
            named_field(
                "New password",
                fields::secret(
                    self,
                    "team-new-password",
                    &self.team.connect_password,
                    "At least 8 characters",
                    |s, v| s.team.connect_password = v,
                ),
            ),
            named_field(
                "Confirm new password",
                fields::secret(
                    self,
                    "team-confirm-password",
                    &self.team.connect_password_confirm,
                    "Repeat new password",
                    |s, v| s.team.connect_password_confirm = v,
                ),
            ),
            named_field(
                "Authenticator or recovery code (optional)",
                fields::secret(
                    self,
                    "team-password-otp",
                    &self.team.otp_input,
                    "Required if 2FA is enabled",
                    |s, v| s.team.otp_input = v,
                ),
            ),
        ]);
        frame(
            "Change password",
            520.,
            content,
            Some(line(8.).children([
                secondary("Cancel", State::dismiss),
                spacer(),
                primary("Change password", |s, _| s.confirm_password_change()),
            ])),
        )
    }

    fn create_collection_panel(&self) -> El {
        let accounts = self.account_rows();
        let mut content = col().gap(10.);
        if accounts.len() > 1 {
            let mut picker = col().gap(4.);
            for (key, name, origin, email) in &accounts {
                let selected = self.team.create_account.as_deref() == Some(key.as_str());
                let key = key.clone();
                let title = if name.is_empty() {
                    origin.clone()
                } else {
                    format!("{name} · {email}")
                };
                picker = picker.child(action(segment(&title, selected), &title, move |s, _| {
                    s.team.create_account = Some(key.clone())
                }));
            }
            content = content.child(named_field("Server", picker));
        }
        content = content
            .child(named_field(
                "Collection name",
                fields::input(
                    self,
                    "team-collection-name",
                    &self.input,
                    "e.g. Payments API",
                    |s, v| s.input = v,
                )
                .autofocus(),
            ))
            .child(
                line(8.)
                    .child(label("Default access for invited members", 13., INK))
                    .child(spacer())
                    .child(segmented([
                        action(
                            segment("Viewer", self.team.create_default_role == Role::Viewer),
                            "Viewer",
                            |s, _| s.team.create_default_role = Role::Viewer,
                        ),
                        action(
                            segment("Editor", self.team.create_default_role == Role::Editor),
                            "Editor",
                            |s, _| s.team.create_default_role = Role::Editor,
                        ),
                    ])),
            )
            .child(hint(
                "The creator becomes the collection admin. The server admin always has access.",
            ));
        frame(
            "New collection",
            520.,
            content,
            Some(line(8.).children([
                secondary("Cancel", State::dismiss),
                spacer(),
                primary("Create collection", |s, _| s.confirm_create_collection()),
            ])),
        )
    }

    fn create_key_panel(&self) -> El {
        let Some(account_key) = &self.team.create_key_account else {
            return hint("Choose a connected server first.");
        };
        let Some(account) = self.team.accounts.get(account_key) else {
            return hint("The server account is no longer connected.");
        };
        let server = if account.server_name.is_empty() {
            account.origin.clone()
        } else {
            format!("{} · {}", account.server_name, account.origin)
        };
        if let Some(created) = &self.team.created_key {
            let mut content = col().gap(10.).children([
                bold("API key created", 14., INK),
                hint("Copy this key now — you won't see it again. Aether does not store it."),
                line(8.)
                    .padding(10.)
                    .radius(6.)
                    .fill(rgb(WELL))
                    .border(1., rgb(EDGE))
                    .child(
                        mono(&created.key, 12., INK)
                            .selectable(true)
                            .wrap_anywhere(),
                    ),
            ]);
            if let Some(label) = &created.label {
                content = content.child(hint(&format!("Label: {label}")));
            }
            let token = created.key.clone();
            return frame(
                "Create API key",
                560.,
                content,
                Some(line(8.).children([
                    action(button("Copy", Some("copy")), "Copy", move |_, tx| {
                        tx.copy(token.clone());
                    }),
                    spacer(),
                    primary("Done", |s, _| s.dismiss()),
                ])),
            );
        }
        let content = col().gap(10.).children([
            bold(&server, 13., INK).truncate_middle(),
            hint(&format!("Signed in as {}", account.member_email)),
            named_field(
                "Label (optional)",
                fields::input(
                    self,
                    "team-key-label",
                    &self.team.create_key_label,
                    "e.g. Laptop",
                    |s, v| s.team.create_key_label = v,
                )
                .autofocus(),
            ),
            named_field(
                "Expiry in days (optional)",
                fields::input(
                    self,
                    "team-key-days",
                    &self.team.create_key_days,
                    "Leave empty for no expiry",
                    |s, v| s.team.create_key_days = v,
                ),
            ),
            hint("You can have at most two active API keys. Creating a new one shortens an existing key to a 15-minute handover window."),
        ]);
        frame(
            "Create API key",
            520.,
            content,
            Some(line(8.).children([
                secondary("Cancel", State::dismiss),
                spacer(),
                primary("Create API key", |s, _| s.confirm_create_key()),
            ])),
        )
    }

    fn access_panel(&self) -> El {
        let Some((account_key, workspace_id, workspace_name)) = &self.team.access_target else {
            return hint("Choose a collection first.");
        };
        let account = self.team.accounts.get(account_key);
        let mut content = col().gap(10.).child(bold(workspace_name, 14., INK));
        if let Some(account) = account {
            content = content.child(hint(&format!(
                "{} · {}",
                account.server_name, account.member_email
            )));
        }
        let Some(access) = &self.team.access_state else {
            content = content.child(hint(if self.team.busy {
                "Loading access…"
            } else {
                "Open this dialog again to retry."
            }));
            return frame(
                "Collection access",
                620.,
                content,
                Some(line(8.).children([
                    secondary("Close", State::dismiss),
                    spacer(),
                    secondary("Refresh", |s| s.refresh_access()),
                ])),
            );
        };
        let default_access = line(8.)
            .child(label("Default access", 13., INK))
            .child(spacer())
            .child(segmented([
                action(
                    segment("Viewer", access.default_role == Role::Viewer),
                    "Viewer",
                    |s, _| s.update_access_default_role(Role::Viewer),
                ),
                action(
                    segment("Editor", access.default_role == Role::Editor),
                    "Editor",
                    |s, _| s.update_access_default_role(Role::Editor),
                ),
            ]));
        content = content.child(default_access).child(hint(
            "Invited members follow the default unless they have an explicit role.",
        ));

        let mut invite = line(6.);
        invite = invite.child(
            fields::input(
                self,
                "team-invite-email",
                &self.team.invite_email,
                "colleague@example.com",
                |s, v| s.team.invite_email = v,
            )
            .grow(1.),
        );
        let current_invite_role = self.team.invite_role;
        invite = invite.child(segmented([
            action(
                segment("Default", current_invite_role.is_none()),
                "Default",
                |s, _| s.team.invite_role = None,
            ),
            action(
                segment("Viewer", current_invite_role == Some(Role::Viewer)),
                "Viewer",
                |s, _| s.team.invite_role = Some(Role::Viewer),
            ),
            action(
                segment("Editor", current_invite_role == Some(Role::Editor)),
                "Editor",
                |s, _| s.team.invite_role = Some(Role::Editor),
            ),
        ]));
        invite = invite.child(secondary("Invite", |s| s.invite_access_member()));
        content = content.child(invite);

        let mut members = col().gap(6.).max_h(190.).scroll(Default::default());
        for member in &access.members {
            let mut row = line(8.).child(
                col()
                    .gap(2.)
                    .grow(1.)
                    .min_w(0.)
                    .child(bold(&member.name, 12., INK))
                    .child(hint(if member.email.is_empty() {
                        &member.member_id
                    } else {
                        &member.email
                    })),
            );
            if member.is_owner {
                row = row.child(caption("Owner (Editor)", 11., 500., MUT));
            } else if member.is_server_admin {
                row = row.child(caption("Server admin (Editor)", 11., 500., MUT));
            } else {
                let member_id = member.member_id.clone();
                let current = member.role_override;
                let mut choices = segmented([
                    action(segment("Default", current.is_none()), "Default", {
                        let member_id = member_id.clone();
                        move |s, _| s.set_access_member_role(member_id.clone(), None)
                    }),
                    action(
                        segment("Viewer", current == Some(Role::Viewer)),
                        "Viewer",
                        {
                            let member_id = member_id.clone();
                            move |s, _| {
                                s.set_access_member_role(member_id.clone(), Some(Role::Viewer))
                            }
                        },
                    ),
                    action(
                        segment("Editor", current == Some(Role::Editor)),
                        "Editor",
                        {
                            let member_id = member_id.clone();
                            move |s, _| {
                                s.set_access_member_role(member_id.clone(), Some(Role::Editor))
                            }
                        },
                    ),
                ]);
                choices = choices.key(format!("member-role-{}", member.member_id));
                row = row.child(choices);
                row = row.child(secondary("Remove", move |s| {
                    s.remove_access_member(member_id.clone())
                }));
            }
            members = members.child(row);
        }
        if access.members.is_empty() {
            members = members.child(hint("No members have access yet."));
        }
        content = content.child(members);
        let _ = workspace_id;
        frame(
            "Collection access",
            620.,
            content,
            Some(line(8.).children([
                secondary("Close", State::dismiss),
                spacer(),
                secondary("Refresh", |s| s.refresh_access()),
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
            Dialog::TeamPassword => self.password_panel(),
            Dialog::TeamCreateCollection => self.create_collection_panel(),
            Dialog::TeamAccess => self.access_panel(),
            Dialog::TeamCreateKey => self.create_key_panel(),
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
                    "Removes the synced copy from this device. Nothing on the server is deleted; manual API keys stay active until revoked.",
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
