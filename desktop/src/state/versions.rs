use super::{Dialog, State};
use crate::{
    dialogs::{frame, hint, primary, secondary},
    ui::*,
};
use model::Request;
use serde_json::Value;

#[derive(Default)]
pub(super) struct Browser {
    attempt: u64,
    rows: Vec<storage::Revision>,
    selected: usize,
    diff: String,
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
        "No differences from the current saved request.".into()
    } else {
        out
    }
}

impl State {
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
        draft.id = model::id();
        draft.name = format!("{} (v{})", draft.name, draft.revision);
        draft.revision = 0;
        self.dismiss();
        self.push(draft, true);
    }

    pub fn version_panel(&self) -> El {
        let browser = &self.versions;
        let mut nav = line(8.).h(32.);
        if let Some(row) = browser.rows.get(browser.selected) {
            let stamp = chrono::DateTime::from_timestamp(row.saved_at, 0)
                .map(|d| {
                    d.with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M:%S")
                        .to_string()
                })
                .unwrap_or_default();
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
