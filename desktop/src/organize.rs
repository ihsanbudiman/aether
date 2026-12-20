use crate::{State, state::TreeItem, ui::*};
use std::collections::HashSet;

#[derive(Default)]
pub struct Selection {
    pub active: bool,
    pub ids: HashSet<String>,
    hover: Option<TreeItem>,
    undo: Option<Move>,
}
impl Selection {
    pub fn remember_delete(&mut self, id: String) {
        self.undo = Some(Move::Delete(id));
    }
    pub fn remember_metadata(&mut self, r: &model::Request, name: &str, folder: &str) -> bool {
        if r.name != name || r.folder != folder {
            self.undo = Some(Move::Metadata {
                id: r.id.clone(),
                before: (r.name.clone(), r.folder.clone()),
                after: (name.into(), folder.into()),
            });
            true
        } else {
            false
        }
    }
    pub fn remember_folder(&mut self, before: &str, after: &str, id: &str) {
        self.undo = Some(Move::Folder {
            before: before.into(),
            after: after.into(),
            id: id.into(),
        });
    }
}

enum Move {
    Delete(String),
    Metadata {
        id: String,
        before: (String, String),
        after: (String, String),
    },
    Requests {
        from: Vec<(String, String)>,
        to: String,
    },
    Folder {
        before: String,
        after: String,
        id: String,
    },
}
pub fn toggle(s: &mut State) {
    s.selection.active = !s.selection.active;
    s.selection.ids.clear();
}
pub fn toggle_item(s: &mut State, id: &str) {
    if !s.selection.ids.insert(id.into()) {
        s.selection.ids.remove(id);
    }
}
pub fn undo(s: &mut State) {
    if !s.can_change_team() {
        return;
    }
    let Some(op) = s.selection.undo.take() else {
        return s.notify("No organization change to undo.");
    };
    match op {
        Move::Delete(id) => {
            s.restore_trash(&id);
            return;
        }
        Move::Metadata { id, before, after } => {
            if !s.ws.folders.contains(&before.1)
                || s.ws
                    .requests
                    .iter()
                    .any(|r| r.id != id && r.folder == before.1 && r.name == before.0)
            {
                return s.notify(
                    "Cannot undo: restore the original folder or resolve the name conflict first.",
                );
            }
            let Some(saved) =
                s.ws.requests
                    .iter_mut()
                    .find(|r| r.id == id && r.name == after.0 && r.folder == after.1)
            else {
                return s.notify("Cannot undo: this request has changed.");
            };
            (saved.name, saved.folder) = before;
            saved.revision += 1;
            for tab in s.tabs.iter_mut().filter(|t| t.request.id == id) {
                tab.request.name.clone_from(&saved.name);
                tab.request.folder.clone_from(&saved.folder);
                tab.request.revision = saved.revision;
            }
        }
        Move::Folder { before, after, id } => {
            if s.ws.folder_ids.get(&after) != Some(&id)
                || before
                    .rsplit_once('/')
                    .is_some_and(|(p, _)| !s.ws.folders.iter().any(|f| f == p))
            {
                return s.notify("The folder has changed since this move.");
            }
            if !s.change_folder(&after, &before) {
                s.selection.undo = Some(Move::Folder { before, after, id });
                return;
            }
        }
        Move::Requests { from, to } => {
            if from.iter().any(|(id, old)| {
                !s.ws.requests.iter().any(|r| &r.id == id && r.folder == to)
                    || !s.ws.folders.contains(old)
                    || s.ws.requests.iter().any(|r| {
                        &r.id == id
                            && s.ws.requests.iter().any(|other| {
                                other.id != r.id && other.folder == *old && other.name == r.name
                            })
                    })
            }) {
                return s.notify("The requests or folders have changed since this move.");
            }
            for (id, old) in from {
                relocate(s, &id, &old);
            }
        }
    }
    s.selection.undo = None;
    s.persist();
    s.notify("Organization change undone.");
}
fn relocate(s: &mut State, id: &str, path: &str) {
    let Some(r) = s.ws.requests.iter_mut().find(|r| r.id == id) else {
        return;
    };
    r.folder = path.to_owned();
    r.revision += 1;
    for t in &mut s.tabs {
        if t.request.id == id {
            t.request.folder = path.into();
            t.request.revision = r.revision;
        }
    }
}
fn move_into(s: &mut State, item: &TreeItem, dest: &str) {
    if !s.can_change_team() {
        return;
    }
    s.selection.hover = None;
    if !s.ws.folders.iter().any(|f| f == dest) {
        return;
    }
    let op = match item {
        TreeItem::Request(id) => {
            let from: Vec<_> = s
                .ws
                .requests
                .iter()
                .filter(|r| {
                    r.folder != dest
                        && (&r.id == id
                            || (s.selection.ids.contains(id) && s.selection.ids.contains(&r.id)))
                })
                .map(|r| (r.id.clone(), r.folder.clone()))
                .collect();
            if from.is_empty() {
                return;
            }
            let mut names: HashSet<_> =
                s.ws.requests
                    .iter()
                    .filter(|r| r.folder == dest)
                    .map(|r| r.name.as_str())
                    .collect();
            for r in
                s.ws.requests
                    .iter()
                    .filter(|r| from.iter().any(|(id, _)| id == &r.id))
            {
                if !names.insert(&r.name) {
                    return s.notify("A request already has that name. Rename it before moving.");
                }
            }
            for (id, _) in &from {
                relocate(s, id, dest);
            }
            Move::Requests {
                from,
                to: dest.into(),
            }
        }
        TreeItem::Folder(old) => {
            let Some(id) = s.ws.folder_ids.get(old).cloned() else {
                return;
            };
            let path = format!("{dest}/{}", old.rsplit('/').next().unwrap());
            if path == *old || !s.change_folder(old, &path) {
                return;
            }
            Move::Folder {
                before: old.clone(),
                after: path,
                id,
            }
        }
    };
    s.selection = Selection {
        undo: Some(op),
        ..Default::default()
    };
    s.reveal(dest);
    s.persist();
    s.notify_undo("Moved. Inherited settings follow the destination.");
}
pub fn can_undo(s: &State) -> bool {
    s.selection.undo.is_some()
}
pub fn folder(s: &State, mut row: El, path: &str) -> El {
    let item = TreeItem::Folder(path.into());
    if s.selection.hover.as_ref() == Some(&item) {
        row = row.fill(rgb(SUCCESS_BG)).border(1., rgb(GREEN));
    }
    let target = path.to_string();
    row.drag_payload(item.clone())
        .on_payload_hover(move |s: &mut State, event, tx| {
            tx.instant();
            if event.over() {
                s.selection.hover = Some(item.clone());
            } else if s.selection.hover.as_ref() == Some(&item) {
                s.selection.hover = None;
            }
        })
        .on_payload_drop_as(move |s: &mut State, item: &TreeItem, _, tx| {
            tx.instant();
            move_into(s, item, &target);
        })
}
struct TabIndex(usize);
pub fn tab(row: El, i: usize) -> El {
    row.drag_payload(TabIndex(i)).on_payload_drop_as(
        move |s: &mut State, source: &TabIndex, _, tx| {
            if source.0 == i || source.0 >= s.tabs.len() || i >= s.tabs.len() {
                return;
            }
            let current = s.tab().id;
            let tab = s.tabs.remove(source.0);
            s.tabs.insert(i, tab);
            s.active = s.tabs.iter().position(|t| t.id == current).unwrap();
            tx.instant();
            s.persist();
        },
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn move_selection_preserves_drafts_and_undo_does_not_rewind_other_edits() {
        let mut s = State::default();
        s.new_tab();
        s.ws.folders = vec!["A".into(), "B".into()];
        for name in ["one", "two"] {
            let r = model::Request {
                name: name.into(),
                folder: "A".into(),
                revision: 1,
                ..Default::default()
            };
            s.selection.ids.insert(r.id.clone());
            s.ws.requests.push(r);
        }
        let id = s.ws.requests[0].id.clone();
        s.open(&id);
        s.edit(|r| r.body = "draft".into());
        move_into(&mut s, &TreeItem::Request(id), "B");
        assert!(s.ws.requests.iter().all(|r| r.folder == "B"));
        assert!(s.notice_undo);
        s.notify("Request saved.");
        assert!(!s.notice_undo);
        assert!(can_undo(&s));
        s.ws.selected = 1;
        undo(&mut s);
        assert_eq!(s.tab().request.body, "draft");
        assert_eq!(s.tab().request.folder, "A");
        assert!(s.tab().dirty);
        assert_eq!(s.ws.selected, 1);
    }
}
