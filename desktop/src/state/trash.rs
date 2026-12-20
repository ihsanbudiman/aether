use super::{Dialog, State, inside};
use crate::{
    dialogs::{frame, hint, primary, secondary},
    ui::*,
};
use model::Trashed;
use std::collections::HashSet;

fn title(entry: &Trashed) -> String {
    entry
        .root
        .clone()
        .or_else(|| {
            entry
                .requests
                .first()
                .map(|r| format!("{} / {}", r.folder, r.name))
        })
        .unwrap_or_else(|| "Deleted request".into())
}

impl State {
    pub(super) fn move_to_trash(&mut self, ids: &HashSet<String>) {
        let root = self.delete_folder.then(|| self.target.clone());
        let included = |path: &str| root.as_ref().is_some_and(|root| inside(path, root));
        let entry = Trashed {
            id: model::id(),
            requests: self
                .ws
                .requests
                .iter()
                .filter(|r| ids.contains(&r.id))
                .cloned()
                .collect(),
            folders: self
                .ws
                .folders
                .iter()
                .filter(|p| included(p))
                .cloned()
                .collect(),
            folder_ids: self
                .ws
                .folder_ids
                .iter()
                .filter(|(p, _)| included(p))
                .map(|(p, v)| (p.clone(), v.clone()))
                .collect(),
            folder_auth: self
                .ws
                .folder_auth
                .iter()
                .filter(|(p, _)| included(p))
                .map(|(p, v)| (p.clone(), v.clone()))
                .collect(),
            folder_details: self
                .ws
                .folder_details
                .iter()
                .filter(|(p, _)| included(p))
                .map(|(p, v)| (p.clone(), v.clone()))
                .collect(),
            root,
        };
        self.selection.remember_delete(entry.id.clone());
        self.selection.ids.retain(|id| !ids.contains(id));
        self.ws.trash.push(entry);
    }

    pub(crate) fn restore_trash(&mut self, id: &str) {
        if !self.can_change_team() {
            return;
        }
        let Some(i) = self.ws.trash.iter().position(|entry| entry.id == id) else {
            return self.notify("That item is no longer in Trash.");
        };
        let entry = &self.ws.trash[i];
        let parent = match &entry.root {
            Some(root) => root.rsplit_once('/').map(|(p, _)| p),
            None => entry.requests.first().map(|r| r.folder.as_str()),
        };
        if let Some(parent) = parent
            && !self.ws.folders.iter().any(|p| p == parent)
        {
            return self.notify(&format!(
                "Restore or recreate the parent folder {parent} first."
            ));
        }
        let names: HashSet<_> = entry
            .requests
            .iter()
            .map(|r| (&r.folder, &r.name))
            .collect();
        if entry
            .root
            .as_deref()
            .is_some_and(|path| self.folder_exists(path))
            || self
                .ws
                .requests
                .iter()
                .any(|r| names.contains(&(&r.folder, &r.name)))
        {
            return self.notify(
                "Name conflict. Rename or move the existing item and try restoring again.",
            );
        }
        let ids: HashSet<_> = entry
            .folder_ids
            .values()
            .chain(entry.requests.iter().map(|r| &r.id))
            .collect();
        if self
            .ws
            .folder_ids
            .values()
            .chain(self.ws.requests.iter().map(|r| &r.id))
            .any(|id| ids.contains(id))
        {
            return self.notify("Cannot restore: an existing item already uses this ID.");
        }
        let entry = self.ws.trash.remove(i);
        self.ws.folders.extend(entry.folders);
        self.ws.folder_ids.extend(entry.folder_ids);
        self.ws.folder_auth.extend(entry.folder_auth);
        self.ws.folder_details.extend(entry.folder_details);
        self.ws.requests.extend(entry.requests);
        self.dismiss();
        self.persist();
        self.notify("Restored from Trash.");
    }

    fn purge(&mut self) {
        if self.dialog != Dialog::Purge {
            return;
        }
        let Some(i) = self
            .ws
            .trash
            .iter()
            .position(|entry| entry.id == self.target)
        else {
            return;
        };
        let entry = self.ws.trash.remove(i);
        // Commit cleanup while retaining the workspace change history. Example files
        // are removed only after commit; a crash leaves the queue for next open.
        self.ws
            .pending_purge
            .extend(entry.requests.into_iter().map(|r| r.id));
        let purged: HashSet<_> = self.ws.pending_purge.iter().collect();
        self.recent.retain(|r| !purged.contains(&r.id));
        self.ws.history.retain(|h| !purged.contains(&h.request_id));
        // A dirty tab can survive as an unsaved fork. Its in-flight request
        // still belongs to the permanently deleted item, even after cleanup.
        for run in self.tabs.iter_mut().filter_map(|t| t.running.as_mut()) {
            if run
                .history
                .as_ref()
                .is_some_and(|h| purged.contains(&h.request_id))
            {
                run.history = None;
            }
        }
        self.dismiss();
        self.persist();
        self.notify("Removed from Trash. Linked examples will be cleaned up after saving.");
    }

    pub fn trash_panel(&self) -> El {
        if self.dialog == Dialog::Purge {
            return frame("Permanently delete?",480.,col().gap(8.).children([
                bold(&self.detail,13.,INK).truncate_middle(),
                hint("This removes the item, linked examples and send history. Workspace change history stays available."),
            ]),Some(line(8.).children([secondary("Cancel",|s|s.show(Dialog::Trash)).autofocus(), spacer(),primary("Delete permanently",|s,_|s.purge())])));
        }
        let mut rows = col().gap(6.).max_h(312.).scroll(Default::default());
        for entry in self.ws.trash.iter().rev() {
            let name = title(entry);
            let restore_id = entry.id.clone();
            let purge_id = entry.id.clone();
            rows = rows.child(
                line(8.).h(32.).children([
                    label(&name, 13., INK)
                        .truncate_middle()
                        .help(&name)
                        .grow(1.)
                        .min_w(0.),
                    secondary(
                        if self.is_linked() {
                            "Restore to team"
                        } else {
                            "Restore"
                        },
                        move |s| s.restore_trash(&restore_id),
                    ),
                    secondary("Delete permanently…", move |s| {
                        s.show(Dialog::Purge);
                        s.target.clone_from(&purge_id);
                        s.detail.clone_from(&name);
                    }),
                ]),
            );
        }
        if self.ws.trash.is_empty() {
            rows = rows.child(hint("Trash is empty."));
        }
        frame(
            "Trash",
            640.,
            rows,
            Some(
                line(8.)
                    .child(spacer())
                    .child(secondary("Close", State::dismiss)),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{organize, state::TreeItem};
    use model::Request;

    fn workspace() -> State {
        let mut s = super::super::tests::workspace();
        s.add_folder("Root/Child");
        let r = Request {
            revision: 1,
            folder: "Root/Child".into(),
            name: "Archived".into(),
            ..Default::default()
        };
        s.ws.requests.push(r.clone());
        s.open(&r.id);
        s
    }

    #[test]
    fn a_late_completion_or_cancellation_cannot_restore_purged_history() {
        for cancel in [false, true] {
            let mut s = workspace();
            s.ws.remember = true;
            let id = s.tab().request.id.clone();
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            s.edit(|r| r.url = format!("http://{}/pending", listener.local_addr().unwrap()));
            s.send();
            let attempt = s.tab().running.as_ref().unwrap().number;
            s.manage(&id);
            s.ask_delete();
            s.delete();
            assert_ne!(s.tab().request.id, id);
            s.show(Dialog::Purge);
            s.target = s.ws.trash[0].id.clone();
            s.purge();
            // A long-running send can outlive the storage worker's cleanup.
            s.ws.pending_purge.clear();
            if cancel {
                s.send();
            } else {
                s.completed(s.tab().id, attempt, Err("Late response".into()));
            }
            assert!(s.tab().running.is_none());
            assert!(s.ws.history.is_empty());
            assert!(s.recent.is_empty());
            assert!(s.tab().request.url.ends_with("/pending"));
        }
    }

    #[test]
    fn undo_rename_and_deletion_preserve_edits_and_ids() {
        let mut s = workspace();
        let id = s.tab().request.id.clone();
        let folder = s.ws.folder_ids["Root/Child"].clone();
        s.edit(|r| r.url = "draft".into());
        s.begin_rename(TreeItem::Request(id.clone()), false);
        s.rename.as_mut().unwrap().name = "New".into();
        s.finish_rename();
        assert!(s.notice_undo);
        organize::undo(&mut s);
        assert!(!s.notice_undo);
        assert_eq!(s.tab().request.name, "Archived");
        assert_eq!(s.tab().request.url, "draft");
        assert!(s.change_folder("Root/Child", "Root/Renamed"));
        organize::undo(&mut s);
        assert_eq!(s.tab().request.folder, "Root/Child");
        s.folder("Root/Child");
        s.ask_delete();
        s.delete();
        assert!(s.notice_undo);
        assert!(s.notice.contains("drafts"));
        assert!(s.ws.hidden(&id));
        assert!(crate::runner::requests_in_scope(&s.ws, "").is_empty());
        assert!(!model::interchange::postman_workspace(&s.ws, None).contains("Archived"));
        assert_ne!(s.tab().request.id, id);
        assert_eq!(s.tab().request.url, "draft");
        organize::undo(&mut s);
        assert_eq!(s.ws.folder_ids["Root/Child"], folder);
        assert_eq!(s.ws.requests[0].id, id);
        assert!(s.ws.requests[0].url.is_empty());
        assert!(s.ws.trash.is_empty());
    }

    #[test]
    fn missing_parent_conflict_and_purge_are_explicit() {
        let mut s = workspace();
        let id = s.tab().request.id.clone();
        s.manage(&id);
        s.ask_delete();
        s.delete();
        let key = s.ws.trash[0].id.clone();
        s.ws.folders.retain(|p| p != "Root/Child");
        s.restore_trash(&key);
        assert!(s.notice.contains("parent folder"));
        s.add_folder("Root/Child");
        let mut conflict = s.ws.trash[0].requests[0].clone();
        conflict.id = model::id();
        s.ws.requests.push(conflict);
        s.restore_trash(&key);
        assert!(s.notice.contains("Name conflict"));
        s.show(Dialog::Trash);
        s.target = key.clone();
        s.purge();
        assert_eq!(s.ws.trash.len(), 1);
        s.show(Dialog::Purge);
        s.target = key;
        s.purge();
        assert!(s.ws.trash.is_empty());
        assert_eq!(s.ws.pending_purge, [id]);
    }

    #[test]
    fn restoring_a_subtree_checks_all_ids_before_moving_any_requests() {
        let mut s = super::super::tests::workspace();
        let requests = |folder: &str| {
            (0..2000)
                .map(|i| Request {
                    folder: folder.into(),
                    name: format!("Request {i}"),
                    revision: 1,
                    ..Default::default()
                })
                .collect::<Vec<_>>()
        };
        s.ws.requests = requests("Other");
        let archived = requests("Archived");
        let collision = archived.last().unwrap().id.clone();
        s.ws.trash.push(Trashed {
            id: "trash".into(),
            root: Some("Archived".into()),
            folders: vec!["Archived".into()],
            requests: archived,
            ..Default::default()
        });
        s.ws.folder_ids.insert("Other".into(), collision);
        s.restore_trash("trash");
        assert!(s.notice.contains("already uses this ID"));
        assert_eq!(s.ws.requests.len(), 2000);
        s.ws.folder_ids.insert("Other".into(), model::id());
        s.restore_trash("trash");
        assert!(s.ws.trash.is_empty());
        assert_eq!(s.ws.requests.len(), 4000);
    }

    #[test]
    fn undo_rejects_new_name_conflict() {
        let mut s = workspace();
        let old = s.tab().request.clone();
        s.begin_rename(TreeItem::Request(old.id.clone()), false);
        s.rename.as_mut().unwrap().name = "New".into();
        s.finish_rename();
        s.ws.requests.push(Request {
            id: model::id(),
            ..old
        });
        organize::undo(&mut s);
        assert!(s.notice.contains("conflict"));
        assert_eq!(s.tab().request.name, "New");
    }
}
