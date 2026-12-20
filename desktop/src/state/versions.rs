use super::{Dialog, State};
use crate::{
    dialogs::{frame, hint, primary, secondary},
    ui::*,
};
use model::Request;
use serde_json::Value;

#[cfg(test)]
mod change_tests;
mod panel;

struct Change {
    number: u64,
    item_id: String,
    title: String,
    detail: String,
    author: Option<String>,
    content: Content,
}

enum Content {
    Local(Box<Request>),
    Team(Box<shared::SharedItem>),
    Metadata,
}

fn stamp(saved_at: i64) -> String {
    chrono::DateTime::from_timestamp(saved_at, 0)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_default()
}

impl From<storage::Change> for Change {
    fn from(row: storage::Change) -> Self {
        Self {
            number: row.seq as u64,
            item_id: row.item_id,
            title: format!("#{} · {} · {}", row.seq, row.action, row.name),
            detail: stamp(row.saved_at),
            author: None,
            content: row
                .request
                .map_or(Content::Metadata, |r| Content::Local(Box::new(r))),
        }
    }
}

impl From<shared::Revision> for Change {
    fn from(row: shared::Revision) -> Self {
        let name = row
            .entry
            .item
            .as_ref()
            .map_or(&row.entry.id, |item| &item.name);
        let detail = format!("{} · {}", stamp(row.saved_at), row.author);
        Self {
            number: row.revision,
            title: format!("r{} · {:?} · {name}", row.revision, row.action),
            detail,
            author: Some(row.author),
            item_id: row.entry.id,
            content: row
                .entry
                .item
                .map_or(Content::Metadata, |item| Content::Team(Box::new(item))),
        }
    }
}

impl Change {
    fn request(&self, ws: &model::Workspace) -> Result<Request, String> {
        match &self.content {
            Content::Local(r) if r.id == self.item_id && r.unsafe_fields().is_empty() => {
                Ok((**r).clone())
            }
            Content::Local(_) => Err("Cannot open an invalid request version.".into()),
            Content::Metadata => Err(
                "This entry has no request data. For a deletion, select an earlier save.".into(),
            ),
            Content::Team(item) => {
                item.validate()?;
                if item.id != self.item_id {
                    return Err("The item ID does not match this revision.".into());
                }
                if item.is_folder() {
                    return Err("This change affects a collection or folder, not a request.".into());
                }
                // Only the selected revision needs projection. Never apply it to the live workspace.
                let mut items = model::sharing::project(ws)?;
                let parent = item.parent_id.as_ref().ok_or("Missing parent ID.")?;
                let orphan = !items.contains_key(parent);
                if orphan {
                    // The projection requires a parent. Keep it in the preview only and
                    // leave the destination blank so Save must ask for a real folder.
                    items.insert(
                        parent.clone(),
                        shared::SharedItem {
                            id: parent.clone(),
                            parent_id: None,
                            name: parent.clone(),
                            description: String::new(),
                            auth: Default::default(),
                            kind: shared::SharedKind::Folder {},
                        },
                    );
                }
                items.insert(item.id.clone(), (**item).clone());
                let mut preview = ws.clone();
                model::sharing::apply(&mut preview, &items)?;
                let mut request = preview
                    .requests
                    .into_iter()
                    .find(|r| r.id == self.item_id)
                    .ok_or("Cannot read the request in this revision.")?;
                if orphan {
                    request.folder.clear();
                }
                Ok(request)
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Browser {
    attempt: u64,
    rows: Vec<storage::Revision>,
    selected: usize,
    diff: String,
    team: bool,
    before: Vec<u64>,
    changes: Vec<Change>,
    draft: Option<Box<Request>>,
    current: Option<Box<Request>>,
    pinned: Option<(u64, Box<Request>)>,
}

// Compare JSON fields instead of aligning whole documents on each keystroke.
// Retain a bounded window at the first changed byte of each large value.
fn difference(old: &Request, saved: &Request) -> String {
    let fields = |request: &Request| {
        let Value::Object(mut object) = serde_json::to_value(request).ok()? else {
            return None;
        };
        // The persisted format omits false, but the comparison needs both modes.
        object.insert("graphql".into(), Value::Bool(request.graphql));
        Some(object)
    };
    let mut out = String::new();
    let (Some(before), Some(after)) = (fields(old), fields(saved)) else {
        return "Cannot compare these versions.".into();
    };
    for key in before
        .keys()
        .chain(after.keys().filter(|key| !before.contains_key(*key)))
    {
        let value = before.get(key).unwrap_or(&Value::Null);
        let current = after.get(key).unwrap_or(&Value::Null);
        if key == "revision" || value == current {
            continue;
        }
        let render = |v: &Value| match v {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        let a = render(value);
        let b = render(current);
        let shared = a.bytes().zip(b.bytes()).take_while(|(a, b)| a == b).count();
        for (prefix, text) in [("−", a), ("+", b)] {
            let start = text.floor_char_boundary(shared.saturating_sub(100));
            let end = text.floor_char_boundary((start + 1200).min(text.len()));
            let left = if start > 0 { "…" } else { "" };
            let right = if end < text.len() { "…" } else { "" };
            out.push_str(&format!(
                "{prefix} {key}: {left}{}{right}\n",
                &text[start..end]
            ));
        }
    }
    if out.is_empty() {
        "No differences between these versions.".into()
    } else {
        out
    }
}

impl State {
    pub fn show_changes(&mut self) {
        self.open_changes(false);
    }

    fn open_changes(&mut self, team: bool) {
        if self.team_blocked() {
            return self
                .notify("This workspace is locked. Check your access with the administrator.");
        }
        self.show(Dialog::ChangeHistory);
        self.versions.team = team;
        self.load_changes();
    }

    fn load_changes(&mut self) {
        self.sequence += 1;
        let browser = &mut self.versions;
        browser.attempt = self.sequence;
        browser.changes.clear();
        browser.draft = None;
        browser.current = None;
        browser.selected = 0;
        browser.diff = "Loading changes…".into();
        let before = browser.before.last().copied();
        if browser.team {
            self.fetch_team_history(self.sequence, before);
        } else if let Some(worker) = &self.worker {
            worker.changes(self.sequence, before.map(|n| n as i64));
        } else {
            browser.diff = "Workspace storage unavailable.".into();
        }
    }

    fn older_changes(&mut self) {
        if let Some(last) = self.versions.changes.last() {
            self.versions.before.push(last.number);
            self.load_changes();
        }
    }

    fn newer_changes(&mut self) {
        if self.versions.before.pop().is_some() {
            self.load_changes();
        }
    }

    pub(super) fn received_changes(
        &mut self,
        attempt: u64,
        rows: Result<Vec<storage::Change>, String>,
    ) {
        self.received_page(attempt, false, rows);
    }

    pub(super) fn received_team_history(
        &mut self,
        attempt: u64,
        rows: Result<Vec<shared::Revision>, String>,
    ) {
        self.received_page(attempt, true, rows);
    }

    fn received_page(
        &mut self,
        attempt: u64,
        team: bool,
        rows: Result<Vec<impl Into<Change>>, String>,
    ) {
        let browser = &mut self.versions;
        if self.dialog != Dialog::ChangeHistory
            || browser.attempt != attempt
            || browser.team != team
        {
            return;
        }
        match rows {
            Ok(rows) if !rows.is_empty() => {
                browser.changes = rows.into_iter().map(Into::into).collect();
                self.select_change(0);
            }
            Ok(_) if browser.before.is_empty() => browser.diff = "No changes yet.".into(),
            Ok(_) => browser.diff = "No older changes.".into(),
            Err(e) => browser.diff = e,
        }
    }

    fn select_change(&mut self, index: usize) {
        let browser = &mut self.versions;
        let Some(row) = browser.changes.get(index) else {
            return;
        };
        browser.selected = index;
        browser.draft = None;
        browser.current = None;
        let request = match row.request(&self.ws) {
            Ok(r) => r,
            Err(e) => {
                browser.diff = e;
                return;
            }
        };
        let saved = self.ws.requests.iter().find(|r| r.id == request.id);
        if saved.is_some_and(|r| !r.unsafe_fields().is_empty()) {
            browser.diff = "Cannot safely compare this request.".into();
            return;
        }
        browser.diff = if let Some((number, other)) = &browser.pinned
            && other.id == request.id
        {
            if *number == row.number {
                format!(
                    "Select another save of {} to compare it with the pinned version.",
                    other.name
                )
            } else {
                format!("− Selected   + Pinned\n{}", difference(&request, other))
            }
        } else if let Some(current) = saved {
            format!(
                "− Selected   + Current save\n{}",
                difference(&request, current)
            )
        } else {
            format!(
                "No current save. Confirm the destination when you save this draft.\n{} / {}\n{} {}",
                request.folder,
                request.name,
                request.method,
                request.search_endpoint()
            )
        };
        if request.folder.is_empty() || !self.folder_exists(&request.folder) {
            self.versions.diff.insert_str(
                0,
                "The parent folder is missing. Choose a destination on Save.\n",
            );
        }
        let browser = &mut self.versions;
        browser.current = saved.cloned().map(Box::new);
        browser.draft = Some(Box::new(request));
    }

    fn pin_change(&mut self) {
        let browser = &mut self.versions;
        if browser.pinned.take().is_none()
            && let Some(draft) = &browser.draft
        {
            browser.pinned = Some((browser.changes[browser.selected].number, draft.clone()));
        }
        self.select_change(self.versions.selected);
    }

    fn restore_change(&mut self, copy: bool) {
        if self.dialog != Dialog::ChangeHistory || self.team_blocked() {
            return;
        }
        let Some(mut draft) = self.versions.draft.as_deref().cloned() else {
            return;
        };
        let blocked = self.team_flags().request_flagged(&self.ws, &draft);
        let teammate_flag = {
            let change = &self.versions.changes[self.versions.selected];
            match (&change.content, change.author.as_deref(), self.link()) {
                (Content::Team(item), Some(author), Some(link))
                    if author != link.member_name.as_str() =>
                {
                    let items = link.queue.items();
                    let baseline = link
                        .unreviewed
                        .get(&item.id)
                        .and_then(Option::as_ref)
                        .or_else(|| items.get(&item.id));
                    baseline.is_none_or(|current| model::sharing::needs_review(current, item))
                }
                _ => false,
            }
        };
        let mut replace = None;
        if copy {
            let to = model::id();
            draft.id.clone_from(&to);
            draft.name.push_str(" (copy)");
            draft.revision = 0;
        } else {
            // Sync can replace or delete the saved request while the comparison is open.
            let saved = self.ws.requests.iter().find(|r| r.id == draft.id);
            if saved != self.versions.current.as_deref() {
                self.versions.pinned = None;
                self.select_change(self.versions.selected);
                return self.notify(
                    "The saved request changed. Review the new comparison before restoring.",
                );
            }
            if self.ws.hidden(&draft.id) {
                return self.notify(
                    "This ID is in Trash or pending cleanup. Restore from Trash or open a copy.",
                );
            }
            if self.ws.folder_ids.values().any(|id| *id == draft.id) {
                return self.notify("A folder already uses this item ID. Open a copy instead.");
            }
            for (i, tab) in self
                .tabs
                .iter()
                .enumerate()
                .filter(|(_, t)| t.request.id == draft.id)
            {
                if replace.is_some()
                    || tab.needs_confirmation()
                    || tab.running.is_some()
                    || tab.response.is_some()
                {
                    return self.notify(
                        "Close the original request first, or restore as a copy to keep both tabs.",
                    );
                }
                replace = Some(i);
            }
            // Save increments this revision. A deleted request needs the destination prompt.
            draft.revision = saved.map_or(0, |r| r.revision);
        }
        let moved = matches!(&self.versions.changes[self.versions.selected].content,
            Content::Team(item) if self.ws.folder_ids.get(&draft.folder) != item.parent_id.as_ref());
        if moved || !self.folder_exists(&draft.folder) {
            draft.folder.clear();
        }
        let to = draft.id.clone();
        self.dismiss();
        self.push_private_copy(draft);
        if let Some(i) = replace {
            // Rebuild protocol and GraphQL editors through push, but keep one tab per saved ID.
            self.tabs.swap_remove(i).retire(&mut self.clear_checkpoints);
            self.active = i;
        }
        if (blocked || teammate_flag) && self.carry_team_flag(&to) {
            self.write_snapshot(None);
        }
    }

    pub fn show_versions(&mut self, id: &str) {
        if !self.ws.requests.iter().any(|r| r.id == id) {
            return self.notify("Save this request before viewing versions.");
        }
        self.show(Dialog::Versions);
        self.sequence += 1;
        self.versions.attempt = self.sequence;
        self.target = id.to_owned();
        self.versions.diff = "Loading versions…".into();
        if let Some(worker) = &self.worker {
            worker.versions(self.sequence, id.to_owned());
        } else {
            self.versions.diff = "Workspace storage unavailable.".into();
        }
    }

    pub(super) fn received_versions(
        &mut self,
        attempt: u64,
        result: Result<Vec<storage::Revision>, String>,
    ) {
        if self.dialog != Dialog::Versions || self.versions.attempt != attempt {
            return;
        }
        match result {
            Ok(rows) => {
                self.versions.rows = rows;
                self.select_version(0);
            }
            Err(e) => self.versions.diff = e,
        }
    }

    fn select_version(&mut self, index: usize) {
        let Some(row) = self.versions.rows.get(index) else {
            self.versions.diff = "No versions yet. Explicit saves record changed content.".into();
            return;
        };
        if let Some(current) = self.ws.requests.iter().find(|r| r.id == self.target) {
            self.versions.selected = index;
            self.versions.diff = difference(&row.request, current);
        }
    }

    fn restore_version(&mut self) {
        let Some(row) = self.versions.rows.get(self.versions.selected) else {
            return;
        };
        let mut draft = row.request.clone();
        let blocked = self.team_flags().request_flagged(&self.ws, &draft);
        let to = model::id();
        draft.id.clone_from(&to);
        draft.name = format!("{} (v{})", draft.name, draft.revision);
        draft.revision = 0;
        self.dismiss();
        self.push_private_copy(draft);
        if blocked && self.carry_team_flag(&to) {
            self.write_snapshot(None);
        }
    }

    pub fn version_panel(&self) -> El {
        let browser = &self.versions;
        let mut nav = line(8.).h(32.);
        if let Some(row) = browser.rows.get(browser.selected) {
            let stamp = stamp(row.saved_at);
            let i = browser.selected;
            nav = nav
                .child(bold(
                    &format!("v{} · {stamp}", row.request.revision),
                    13.,
                    INK,
                ))
                .child(spacer());
            if i + 1 < browser.rows.len() {
                nav = nav.child(secondary("Older", move |s| s.select_version(i + 1)));
            }
            if i > 0 {
                nav = nav.child(secondary("Newer", move |s| s.select_version(i - 1)));
            }
        }
        let content = col().gap(8.).children([nav,hint("− Selected version   + Current save   ·   Long values show the first change."),
            col().h(216.).scroll(Default::default()).child(mono(&browser.diff,12.,SOFT).wrap_anywhere()),
            hint("Restoring opens a separate unsaved request. The original and open edits are preserved.")]);
        let mut actions = line(8.)
            .child(secondary("Close", State::dismiss))
            .child(spacer());
        if !browser.rows.is_empty() {
            actions = actions.child(primary("Restore as draft", |s, _| s.restore_version()));
        }
        frame("Request versions", 680., content, Some(actions))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_diff_includes_graphql_mode_in_both_directions() {
        let json = Request {
            body_kind: model::Body::Json,
            body: r#"{"query":"{hello}"}"#.into(),
            ..Default::default()
        };
        let graphql = Request {
            graphql: true,
            ..json.clone()
        };
        assert!(difference(&json, &graphql).contains("+ graphql: true"));
        assert!(difference(&graphql, &json).contains("− graphql: true"));
    }

    #[test]
    fn restoring_older_version_preserves_open_edits_and_saved_content() {
        let mut s = super::super::tests::workspace();
        let saved = Request {
            revision: 2,
            url: "https://example.test/new".into(),
            ..Default::default()
        };
        let mut old = saved.clone();
        old.revision = 1;
        old.url = "https://example.test/old".into();
        s.ws.requests.push(saved.clone());
        s.open(&saved.id);
        s.edit(|r| r.url = "unsaved".into());
        s.show_versions(&saved.id);
        let attempt = s.versions.attempt;
        s.received_versions(attempt - 1, Err("stale".into()));
        assert!(!s.versions.diff.contains("stale"));
        s.received_versions(
            attempt,
            Ok(vec![storage::Revision {
                request: old.clone(),
                saved_at: 1,
            }]),
        );
        assert!(s.versions.diff.contains("− url: https://example.test/old"));
        assert!(s.versions.diff.contains("+ url: https://example.test/new"));
        s.restore_version();
        assert_ne!(s.tab().request.id, saved.id);
        assert_eq!(s.tab().request.url, old.url);
        assert_eq!(s.tab().request.revision, 0);
        assert!(s.tab().edited());
        assert_eq!(s.tabs[0].request.url, "unsaved");
        assert_eq!(s.ws.requests[0], saved);
        assert!(s.ws.history.is_empty());
    }
}
