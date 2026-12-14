//! Several local workspaces, one open at a time. Switching closes the open
//! workspace as quitting would, so unsaved drafts and running requests stop
//! it, then replaces every piece of UI state with the other workspace.
use super::{Dialog, State};
use crate::persistence;
use storage::DEFAULT_WORKSPACE;

const DEFAULT_NAME: &str = "Personal workspace";

impl State {
    pub fn workspace_id(&self) -> &str {
        if self.workspace.is_empty() {
            DEFAULT_WORKSPACE
        } else {
            &self.workspace
        }
    }

    pub fn workspace_name(&self) -> &str {
        self.workspaces
            .iter()
            .find(|w| w.id == self.workspace_id())
            .map_or(DEFAULT_NAME, |w| w.name.as_str())
    }

    fn refresh_workspaces(&mut self) {
        if let Ok(registry) = storage::Registry::load() {
            self.workspaces = registry.workspaces;
        }
    }

    /// Why the open workspace can't close now. Brings the cause to the front.
    fn switch_blocker(&mut self) -> Option<&'static str> {
        if let Some(i) = self.configs.iter().position(|c| c.dirty(&self.ws)) {
            self.runner_view = false;
            self.active_config = Some(i);
            return Some("Save or discard the changes in this tab before switching workspaces.");
        }
        if let Some(i) = self.tabs.iter().position(|t| t.needs_confirmation()) {
            self.select(i);
            if self.tab().grpc.as_ref().is_some_and(|g| g.running()) {
                return Some("Stop the running session before switching workspaces.");
            }
            return Some("Save or discard the changes in this tab before switching workspaces.");
        }
        let busy = self.runner.running
            || self
                .tabs
                .iter()
                .any(|t| t.running.is_some() || t.grpc.as_ref().is_some_and(|g| g.running()));
        busy.then_some("Cancel or finish running requests before switching workspaces.")
    }

    /// Open another workspace in place of this one. Returns whether it did.
    pub fn switch_workspace(&mut self, id: &str) -> bool {
        self.fields.menu = None;
        if id == self.workspace_id() {
            return true;
        }
        if let Some(why) = self.switch_blocker() {
            self.notify(why);
            return false;
        }
        self.discard_checkpoints();
        // Every queued snapshot and keyring edit must land before closing.
        if !self.flush() {
            return false;
        }
        let opened = match persistence::open(id) {
            Ok(opened) => opened,
            Err(e) => {
                self.notify(&format!("Cannot open that workspace. {e}"));
                return false;
            }
        };
        self.replace_with(id, opened);
        let _ = storage::set_last_workspace(id);
        self.refresh_workspaces();
        let name = self.workspace_name().to_owned();
        self.notify(&format!("Opened {name}."));
        true
    }

    /// Close the writer, then rebuild all state from the opened workspace.
    fn replace_with(&mut self, id: &str, opened: (storage::Store, model::Workspace)) {
        if let Some(worker) = self.worker.take() {
            worker.close();
        }
        // Keep the event channel and a rising tab sequence, so nothing from
        // the closed workspace can match a tab of the new one.
        let mut next = State {
            updater: std::mem::take(&mut self.updater),
            sink: self.sink.take(),
            updates: self.updates.take(),
            sequence: self.sequence,
            sidebar_override: self.sidebar_override,
            appearance: self.appearance,
            workspaces: std::mem::take(&mut self.workspaces),
            ..State::default()
        };
        // Late events, such as a keyring value read for the old workspace.
        while let Some(event) = next.updates.as_ref().and_then(|rx| rx.try_recv().ok()) {
            if let super::Update::Release(status) = event {
                next.received_release(status);
            }
        }
        next.adopt(id, Ok(opened));
        if let Some(store) = next.store.take() {
            next.start_worker(store);
        }
        *self = next;
    }

    pub fn new_workspace(&mut self) {
        self.fields.menu = None;
        if let Some(why) = self.switch_blocker() {
            return self.notify(why);
        }
        self.show(Dialog::NewWorkspace);
    }

    pub fn rename_workspace(&mut self) {
        self.fields.menu = None;
        self.show(Dialog::RenameWorkspace);
        self.input = self.workspace_name().to_owned();
    }

    pub fn delete_workspace(&mut self) {
        self.fields.menu = None;
        if self.workspace_id() == DEFAULT_WORKSPACE {
            return self.notify("The default workspace can't be deleted.");
        }
        if let Some(why) = self.switch_blocker() {
            return self.notify(why);
        }
        self.show(Dialog::DeleteWorkspace);
        self.target = self.workspace_name().to_owned();
    }

    pub(super) fn confirm_workspace(&mut self) {
        match self.dialog {
            Dialog::NewWorkspace => match storage::create_workspace(&self.input) {
                Ok(info) => {
                    self.dismiss();
                    self.refresh_workspaces();
                    self.switch_workspace(&info.id);
                }
                Err(e) => self.notify(&e),
            },
            Dialog::RenameWorkspace => {
                match storage::rename_workspace(self.workspace_id(), &self.input) {
                    Ok(_) => {
                        self.dismiss();
                        self.refresh_workspaces();
                    }
                    Err(e) => self.notify(&e),
                }
            }
            Dialog::DeleteWorkspace => {
                self.dismiss();
                let id = self.workspace_id().to_owned();
                let name = self.workspace_name().to_owned();
                let environments = self.ws.environments.clone();
                if !self.switch_workspace(DEFAULT_WORKSPACE) {
                    return;
                }
                match storage::remove_workspace(&id) {
                    Ok(()) => {
                        persistence::forget_secrets(&id, &environments);
                        self.notify(&format!("Deleted {name}."));
                    }
                    Err(e) => self.notify(&e),
                }
                self.refresh_workspaces();
            }
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use model::Request;

    fn opened(dir: &std::path::Path, name: &str) -> (storage::Store, model::Workspace) {
        let store = storage::Store::open_dir(dir).unwrap();
        let mut ws = store.load().unwrap();
        let request = Request {
            name: name.into(),
            revision: 1,
            ..Default::default()
        };
        ws.tabs = vec![request.id.clone()];
        ws.requests.push(request);
        (store, ws)
    }

    #[test]
    fn switching_needs_saved_drafts_and_idle_requests() {
        let mut s = super::super::tests::workspace();
        s.tab_mut().dirty = true;
        s.new_tab();
        assert!(s.switch_blocker().is_some());
        assert_eq!(s.active, 0, "the unsaved tab comes to the front");
        s.tabs[0].dirty = false;
        assert!(s.switch_blocker().is_none());
        s.runner.running = true;
        assert!(s.switch_blocker().is_some());
    }

    #[test]
    fn protocol_saves_survive_switch_and_restart_without_starting_sessions() {
        use model::{Auth, FolderAuth, Protocol, ProtocolKind};
        let root = std::env::temp_dir().join(format!("rune-protocols-{}", model::id()));
        let one = root.join("one");
        let mut s = super::super::tests::workspace();
        s.replace_with("one", opened(&one, "First"));
        let mut ids = Vec::new();
        for kind in [
            ProtocolKind::Grpc {
                proto_path: "/not-read/service.proto".into(),
                method: "example.Echo/Reply".into(),
            },
            ProtocolKind::WebSocket { binary: true },
        ] {
            let grpc = matches!(kind, ProtocolKind::Grpc { .. });
            let template = Protocol {
                kind,
                endpoint: if grpc {
                    "127.0.0.1:1"
                } else {
                    "ws://127.0.0.1:1/test"
                }
                .into(),
                headers: "x-api-key: {{token}}".into(),
                auth: FolderAuth {
                    scheme: if grpc { Auth::Inherit } else { Auth::None },
                    ..Default::default()
                },
                timeout: "17".into(),
                message: "{{message}}".into(),
            };
            s.new_grpc(
                "First/Nested".into(),
                crate::protocols::State::restore(&template),
            );
            s.save();
            assert_eq!(s.dialog, crate::Dialog::Save);
            s.input = template.label().into();
            s.save_request(None);
            let id = s.tab().request.id.clone();
            s.manage(&id);
            s.detail = "Moved/Here".into();
            s.input = format!("Saved {}", template.label());
            s.save_request(None);
            assert!(!s.tab().needs_confirmation());
            s.close(s.active);
            s.reopen();
            assert_eq!(s.tab().draft().protocol.as_ref(), Some(&template));
            assert_eq!(s.tab().request.id, id);
            assert_eq!(s.tab().request.folder, "Moved/Here");
            assert_eq!(s.tab().request.name, format!("Saved {}", template.label()));
            s.export_postman_request();
            assert!(s.notice.contains("HTTP only"));
            s.export_collection("Moved");
            assert!(s.notice.contains("HTTP-only"));
            ids.push((id, template));
        }
        assert_eq!(crate::runner::requests_in_scope(&s.ws, "").len(), 1);
        assert!(s.switch_blocker().is_none());
        assert!(s.flush());
        s.replace_with("two", opened(&root.join("two"), "Second"));
        assert_eq!(s.tabs.len(), 1);
        assert!(!s.grpc_active());
        let store = storage::Store::open_dir(&one).unwrap();
        let ws = store.load().unwrap();
        s.replace_with("one", (store, ws));
        assert_eq!(s.tab().request.id, ids.last().unwrap().0);
        for (id, template) in ids {
            s.open(&id);
            assert_eq!(s.tab().draft().protocol, Some(template));
            assert!(!s.tab().needs_confirmation());
            assert!(!s.tab().grpc.as_ref().unwrap().running());
        }
        s.worker.take().unwrap().close();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn switching_replaces_every_tab_and_releases_the_old_lock() {
        struct Temp(std::path::PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let root = Temp(std::env::temp_dir().join(format!("rune-workspaces-{}", model::id())));
        let (one, two) = (root.0.join("one"), root.0.join("two"));
        let mut s = super::super::tests::workspace();
        s.replace_with("one", opened(&one, "First"));
        let old_tab = s.tab().id;
        assert_eq!(s.tab().request.name, "First");
        s.appearance = crate::appearance::Appearance::Light;
        s.ws.timeout = 9;
        s.persist();
        assert!(s.flush());

        s.replace_with("two", opened(&two, "Second"));
        assert_eq!(s.appearance, crate::appearance::Appearance::Light);
        assert_eq!(s.workspace_id(), "two");
        assert_eq!(s.tabs.len(), 1);
        assert_eq!(s.tab().request.name, "Second");
        // Late completions for a tab of the closed workspace match nothing.
        assert!(s.tab().id > old_tab);
        assert!(s.sink.is_some() && s.updates.is_some());
        assert!(s.worker.is_some());

        // The first workspace was saved, then unlocked.
        let reopened = storage::Store::open_dir(&one).unwrap();
        assert_eq!(reopened.load().unwrap().timeout, 9);
        assert!(storage::Store::open_dir(&two).is_err());
    }
}
