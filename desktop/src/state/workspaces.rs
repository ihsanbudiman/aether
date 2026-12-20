//! Several local workspaces, one open at a time. Switching closes the open
//! workspace as quitting would, so unsaved drafts and running requests stop
//! it, then replaces every piece of UI state with the other workspace.
use super::{Dialog, Leave, State};
use crate::persistence;
use std::collections::BTreeSet;
use storage::DEFAULT_WORKSPACE;

const DEFAULT_NAME: &str = "Personal workspace";

// The switch is atomic from the user's perspective. Keep the active editor
// behind a modal while the worker drains or disk operations are in progress.
#[derive(Clone)]
enum Operation {
    Switch(String),
    Create(String),
    Rename(String),
    Delete,
    RetryCleanup,
}

impl Operation {
    fn leave(&self) -> Option<(Leave, &str)> {
        match self {
            Self::Switch(id) => Some((Leave::Switch, id)),
            Self::Create(name) => Some((Leave::Create, name)),
            Self::Delete => Some((Leave::Delete, "")),
            Self::Rename(_) | Self::RetryCleanup => None,
        }
    }
}

pub(super) struct Pending {
    operation: Operation,
    receiver: std::sync::mpsc::Receiver<Reply>,
}

// The UI cannot edit a workspace during a handoff. Returning the previous
// owner on failure keeps the SQLite writer lock and any unsaved keyring edits.
struct Owner {
    worker: Option<persistence::Worker>,
    store: Option<storage::Store>,
    removals: BTreeSet<String>,
}

impl Owner {
    fn close(&mut self) {
        if let Some(worker) = self.worker.take() {
            worker.close();
        }
        self.store = None;
    }
}

struct Opened {
    id: String,
    link: Option<super::collaboration::Link>,
    data: (storage::Store, model::Workspace),
    warning: Option<String>,
}

struct Reply {
    previous: Owner,
    registry: Option<storage::Registry>,
    result: Result<Option<Opened>, persistence::FlushError>,
}

fn change(
    current: &str,
    operation: Operation,
    previous: &mut Owner,
) -> Result<Option<Opened>, String> {
    let id = match operation {
        Operation::RetryCleanup => return Ok(None),
        Operation::Create(name) => {
            let (info, data) = storage::create_and_open_workspace(&name)?;
            previous.close();
            return Ok(Some(Opened {
                id: info.id,
                link: None,
                data,
                warning: None,
            }));
        }
        Operation::Rename(name) => {
            storage::rename_workspace(current, &name)?;
            return Ok(None);
        }
        Operation::Switch(id) => id,
        Operation::Delete => {
            let data = persistence::open(DEFAULT_WORKSPACE)?;
            let mut closed = false;
            let result = storage::remove_workspace_after_close(current, || {
                if let Some(worker) = previous.worker.take() {
                    previous.removals.extend(
                        worker
                            .close_with_pending_ids()
                            .iter()
                            .map(|id| storage::secret_key(current, id)),
                    );
                }
                previous.store = None;
                closed = true;
            });
            // A failure before the lock handoff leaves the old writer active.
            let warning = match result {
                Err(error) if !closed => return Err(error),
                outcome => outcome.err(),
            };
            return Ok(Some(Opened {
                id: DEFAULT_WORKSPACE.into(),
                link: None,
                data,
                warning,
            }));
        }
    };
    let data = persistence::open(&id)?;
    let link = super::collaboration::Link::load(&data.0)?;
    if link.as_ref().is_some_and(|l| l.detached || l.locked) {
        return Err("Workspace unavailable. Reconnect in Connect server.".into());
    }
    previous.close();
    let warning = storage::set_last_workspace(&id)
        .err()
        .map(|error| format!("Couldn't save the startup workspace. {error}"));
    Ok(Some(Opened {
        id,
        data,
        link,
        warning,
    }))
}

fn perform(
    current: String,
    operation: Operation,
    mut previous: Owner,
    discard_secrets: bool,
    mut remove_secret: impl FnMut(&str) -> Result<(), String>,
) -> Reply {
    if operation.leave().is_some()
        && let Some(worker) = &previous.worker
        && let Err(error) = worker.flush()
        && !(discard_secrets && error == persistence::FlushError::Secrets)
    {
        previous.removals.clear();
        return Reply {
            previous,
            registry: None,
            result: Err(error),
        };
    }
    let cleanup = matches!(operation, Operation::Delete | Operation::RetryCleanup);
    let retry = matches!(operation, Operation::RetryCleanup);
    let result = change(&current, operation, &mut previous).map_err(persistence::FlushError::Save);
    // Never remove credentials for a workspace whose files may still exist.
    // Complete keyring work on this thread before the app may quit.
    if cleanup && matches!(&result, Ok(None) | Ok(Some(Opened { warning: None, .. }))) {
        previous.removals.retain(|key| remove_secret(key).is_err());
    } else {
        previous.removals.clear();
    }
    Reply {
        previous,
        registry: if retry {
            None
        } else {
            storage::Registry::load().ok()
        },
        result,
    }
}

impl State {
    pub fn workspace_id(&self) -> &str {
        if self.workspace.is_empty() {
            DEFAULT_WORKSPACE
        } else {
            &self.workspace
        }
    }

    pub(crate) fn owns_workspace(&self) -> bool {
        self.store.is_some() || self.worker.is_some()
    }

    #[cfg(test)]
    pub(crate) fn with_test_store(store: storage::Store) -> Self {
        Self {
            store: Some(store),
            ..Self::default()
        }
    }

    pub fn workspace_name(&self) -> &str {
        self.workspaces
            .iter()
            .find(|w| w.id == self.workspace_id())
            .map_or(DEFAULT_NAME, |w| w.name.as_str())
    }

    #[cfg(test)]
    fn refresh_workspaces(&mut self) {
        if let Ok(registry) = storage::Registry::load() {
            self.workspaces = registry.workspaces;
        }
    }

    /// Why the open workspace can't close now. Brings the cause to the front.
    fn switch_blocker(&mut self) -> Option<&'static str> {
        let disconnecting = self.team.pending_disconnect.is_some();
        if !disconnecting && let Some(i) = self.configs.iter().position(|c| c.dirty(&self.ws)) {
            self.runner_view = false;
            self.active_config = Some(i);
            return Some("Save or discard the changes in this tab before switching workspaces.");
        }
        if let Some(i) = self.tabs.iter().position(|t| {
            t.needs_confirmation()
                && (t.grpc.as_ref().is_some_and(|g| g.running())
                    || (!disconnecting && !self.is_linked()))
        }) {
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

    pub fn workspace_progress(&self) -> Option<&'static str> {
        Some(match &self.workspace_job.as_ref()?.operation {
            Operation::Switch(_) => "Opening workspace…",
            Operation::Create(_) => "Creating workspace…",
            Operation::Rename(_) => "Renaming workspace…",
            Operation::Delete => "Deleting workspace…",
            Operation::RetryCleanup => "Removing workspace credentials…",
        })
    }

    pub(super) fn workspace_busy(&mut self) -> bool {
        if self.workspace_job.is_some() {
            return true;
        }
        if !self.pending_removals.is_empty() {
            self.show(Dialog::CredentialCleanup);
            return true;
        }
        false
    }

    pub fn leave_credentials(&mut self) {
        self.pending_removals.clear();
        self.dismiss();
    }

    pub fn retry_credential_cleanup(&mut self) {
        if !self.pending_removals.is_empty() {
            self.schedule_workspace(Operation::RetryCleanup, false);
        }
    }

    /// Returns whether the switch started. Only completion replaces the editor.
    pub fn switch_workspace(&mut self, id: &str) -> bool {
        self.switch_to(id, false)
    }

    pub(super) fn switch_to(&mut self, id: &str, discard_secrets: bool) -> bool {
        self.fields.menu = None;
        if id == self.workspace_id() && self.owns_workspace() {
            return true;
        }
        self.schedule_workspace(Operation::Switch(id.into()), discard_secrets)
    }

    pub(super) fn create_and_switch(&mut self, name: String, discard_secrets: bool) {
        self.schedule_workspace(Operation::Create(name), discard_secrets);
    }

    fn schedule_workspace(&mut self, operation: Operation, discard_secrets: bool) -> bool {
        self.schedule_with_keyring(operation, discard_secrets, storage::delete_secret)
    }

    fn schedule_with_keyring(
        &mut self,
        operation: Operation,
        discard_secrets: bool,
        remove: impl FnMut(&str) -> Result<(), String> + Send + 'static,
    ) -> bool {
        if self.workspace_job.is_some()
            || (!matches!(operation, Operation::RetryCleanup) && !self.pending_removals.is_empty())
        {
            if self.workspace_job.is_none() {
                self.show(Dialog::CredentialCleanup);
            }
            return false;
        }
        if let Some((leave, destination)) = operation.leave() {
            if let Some(why) = self.switch_blocker() {
                self.notify(why);
                return false;
            }
            if self.team.pending_disconnect.is_some() {
                self.configs.clear();
                self.active_config = None;
                self.discard_checkpoints();
            } else if self.is_linked() && !self.is_viewer() && self.tabs.iter().any(|t| t.edited())
            {
                if !self.keep_switch_drafts() {
                    return false;
                }
            } else {
                self.discard_checkpoints();
            }
            if self.worker.is_none() && !self.flush_for(leave, destination, discard_secrets) {
                return false;
            }
        }
        let current = self.workspace_id().to_owned();
        let previous = Owner {
            worker: self.worker.take(),
            store: self.store.take(),
            removals: match operation {
                Operation::Delete => persistence::secret_keys(&current, &self.ws.environments),
                Operation::RetryCleanup => self.pending_removals.clone(),
                _ => BTreeSet::new(),
            },
        };
        let (tx, receiver) = std::sync::mpsc::channel();
        self.workspace_job = Some(Pending {
            operation: operation.clone(),
            receiver,
        });
        std::thread::spawn(move || {
            let _ = tx.send(perform(
                current,
                operation,
                previous,
                discard_secrets,
                remove,
            ));
        });
        true
    }

    pub(super) fn poll_workspace(&mut self) -> bool {
        use std::sync::mpsc::TryRecvError;
        let Some(job) = &self.workspace_job else {
            return false;
        };
        let reply = match job.receiver.try_recv() {
            Ok(reply) => reply,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {
                self.workspace_job = None;
                self.team.pending_disconnect = None;
                self.storage_error = "Workspace operation stopped. Reopen the workspace.".into();
                return true;
            }
        };
        let operation = self.workspace_job.take().unwrap().operation;
        self.worker = reply.previous.worker;
        self.store = reply.previous.store;
        let old_name = self.workspace_name().to_owned();
        if let Some(registry) = reply.registry {
            self.workspaces = registry.workspaces;
        }
        let removals = reply.previous.removals;
        match reply.result {
            Err(persistence::FlushError::Save(message)) => {
                self.team.pending_disconnect = None;
                self.notify(&message);
            }
            Err(persistence::FlushError::Secrets) => {
                self.team.pending_disconnect = None;
                if let Some((action, destination)) = operation.leave() {
                    self.session_only = true;
                    self.show(Dialog::UnsavedSecrets(action));
                    destination.clone_into(&mut self.target);
                }
            }
            Ok(None) => {
                self.dismiss();
                if matches!(operation, Operation::RetryCleanup) {
                    self.pending_removals.clear();
                    if removals.is_empty() {
                        self.notify("Removed the remaining workspace credentials.");
                    }
                }
            }
            Ok(Some(opened)) => {
                let deleting = matches!(operation, Operation::Delete);
                self.team.opened(&opened.id, opened.link);
                self.replace_with(&opened.id, opened.data);
                if self.workspace_id() == DEFAULT_WORKSPACE
                    && self.team.pending_disconnect.is_some()
                {
                    self.run_pending_disconnect();
                }
                if let Some(message) = opened.warning {
                    self.notify(&message);
                } else if deleting && removals.is_empty() {
                    self.notify(&format!("Deleted {old_name}."));
                } else if !deleting {
                    self.notify(&format!("Opened {}.", self.workspace_name()));
                }
            }
        }
        if !removals.is_empty() {
            self.pending_removals = removals;
            self.show(Dialog::CredentialCleanup);
        }
        true
    }

    /// Close the writer, then rebuild all state from the opened workspace.
    pub(super) fn replace_with(&mut self, id: &str, opened: (storage::Store, model::Workspace)) {
        if let Some(worker) = self.worker.take() {
            worker.close();
        }
        // Keep the event channel and a rising tab sequence, so nothing from
        // the closed workspace can match a tab of the new one.
        let mut next = State {
            updater: std::mem::take(&mut self.updater),
            team: std::mem::take(&mut self.team),
            sink: self.sink.take(),
            updates: self.updates.take(),
            sequence: self.sequence,
            sidebar_override: self.sidebar_override,
            appearance: self.appearance,
            workspaces: std::mem::take(&mut self.workspaces),
            ..State::default()
        };
        // Late events, such as a keyring value read for the old workspace.
        while let Some(_event) = next.updates.as_ref().and_then(|rx| rx.try_recv().ok()) {
            if let super::Update::Release(status) = _event {
                next.received_release(status);
            }
        }
        next.team.dismiss();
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
        if self.is_linked() {
            return self.notify("Only the server admin can rename this workspace.");
        }
        self.show(Dialog::RenameWorkspace);
        self.input = self.workspace_name().to_owned();
    }

    fn can_delete_workspace(&mut self) -> bool {
        if self.is_linked() {
            self.notify("Use Connections to disconnect a shared workspace.");
        } else if self.workspace_id() == DEFAULT_WORKSPACE {
            self.notify("The default workspace can't be deleted.");
        } else if !self.owns_workspace() {
            self.notify("Read-only session. Reopen this workspace before deleting it.");
        } else {
            return true;
        }
        false
    }

    pub fn delete_workspace(&mut self) {
        self.fields.menu = None;
        if !self.can_delete_workspace() {
            return;
        }
        if let Some(why) = self.switch_blocker() {
            return self.notify(why);
        }
        self.show(Dialog::DeleteWorkspace);
        self.target = self.workspace_name().to_owned();
    }

    pub(super) fn confirm_workspace(&mut self) {
        match self.dialog {
            Dialog::NewWorkspace => self.create_and_switch(self.input.clone(), false),
            Dialog::RenameWorkspace => {
                self.schedule_workspace(Operation::Rename(self.input.clone()), false);
            }
            Dialog::DeleteWorkspace => {
                self.dismiss();
                self.remove_current_workspace(false);
            }
            _ => (),
        }
    }

    pub(super) fn remove_current_workspace(&mut self, discard_secrets: bool) {
        if !self.can_delete_workspace() {
            return;
        }
        self.schedule_workspace(Operation::Delete, discard_secrets);
    }
}

#[cfg(test)]
mod tests {
    use model::Request;

    fn finish(s: &mut super::State) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while s.workspace_job.is_some() {
            assert!(std::time::Instant::now() < deadline);
            if !s.poll_workspace() {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
    }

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

    fn isolated_registry() -> bool {
        // Isolate the process-wide data directory and active workspace from
        // parallel tests. Only the child touches the registry.
        const ROOT: &str = "AETHER_TEST_WORKSPACE_ROOT";
        let Some(root) = std::env::var_os(ROOT) else {
            let dir = tempfile::tempdir().unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("--exact")
                .arg(std::thread::current().name().unwrap())
                .env(ROOT, dir.path())
                .env("RUNE_API_DATA_DIR", dir.path())
                .status()
                .unwrap();
            assert!(status.success());
            return false;
        };
        assert_eq!(storage::data_dir().unwrap(), std::path::Path::new(&root));
        true
    }

    #[test]
    fn registry_contention_keeps_the_ui_available_and_the_previous_writer_on_failure() {
        if !isolated_registry() {
            return;
        }
        let mut s = super::super::tests::workspace();
        let default = storage::DEFAULT_WORKSPACE;
        s.replace_with(default, super::persistence::open(default).unwrap());
        let mut rt = rune::Runtime::new(s, crate::view, (760., 540.), rune::Env::default());
        rt.set_system_reduced_motion(true);
        rt.frame(1. / 60.);
        let lock = std::fs::OpenOptions::new()
            .write(true)
            .open(storage::data_dir().unwrap().join("workspaces.lock"))
            .unwrap();
        lock.lock().unwrap();
        rt.update(|s, _| {
            s.new_workspace();
            s.input = "Sync".into();
            s.confirm_workspace();
            assert!(s.workspace_progress().is_some());
            assert!(!s.can_quit());
        });
        rt.frame(1. / 60.);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("workspace-progress"))
        );
        lock.unlock().unwrap();
        rt.update(|s, _| {
            finish(s);
            assert_eq!(s.workspace_name(), "Sync");
            let id = s.workspace_id().to_owned();
            assert_ne!(id, default);
            s.rename_workspace();
            s.input = "Renamed".into();
            s.confirm_workspace();
            finish(s);
            assert_eq!(s.workspace_name(), "Renamed");
            let (other_writer, _) = super::persistence::open(default).unwrap();
            assert!(s.switch_workspace(default));
            finish(s);
            assert!(s.notice.contains("another instance"));
            assert_eq!(s.workspace_id(), id);
            assert!(s.owns_workspace());
            assert!(super::persistence::open(&id).is_err());
            drop(other_writer);
            assert!(s.switch_workspace(default));
            finish(s);
            assert_eq!(s.workspace_id(), default);
            assert!(super::persistence::open(&id).is_ok());
            s.worker.take().unwrap().close();
        });
    }

    #[test]
    fn read_only_delete_requires_reopening_and_stale_selection_cannot_resurrect() {
        if !isolated_registry() {
            return;
        }
        let mut s = super::super::tests::workspace();
        let id = storage::create_workspace("Shared").unwrap().id;
        let dir = storage::workspace_dir(&id).unwrap();
        let (mut owner, mut ws) = super::persistence::open(&id).unwrap();
        ws.requests.push(Request {
            name: "Stored".into(),
            ..Default::default()
        });
        owner.save(&ws).unwrap();
        s.refresh_workspaces();
        s.adopt(&id, super::persistence::open(&id));
        assert!(!s.owns_workspace());
        drop(owner);

        #[cfg(not(windows))]
        let mut s = {
            s.updater.restart = Some(dir.join("missing-restart-target"));
            let mut rt = rune::Runtime::new(s, crate::view, (760., 540.), rune::Env::default());
            rt.update(|s, tx| s.restart_to_update(tx));
            assert!(rt.state.notice.contains("Cannot restart"));
            assert!(!rt.state.owns_workspace());
            std::mem::take(&mut rt.state)
        };

        s.delete_workspace();
        assert_eq!(s.dialog, super::Dialog::None);
        assert!(s.notice.contains("Read-only"));
        s.dialog = super::Dialog::DeleteWorkspace;
        s.notice.clear();
        s.confirm_workspace();
        assert!(s.notice.contains("Read-only"));
        assert_eq!(s.workspace_id(), id);
        s.environments();
        s.envs[s.env_index].variables.push(model::Variable {
            id: model::id(),
            name: "session_token".into(),
            value: "synthetic".into(),
            secret: true,
        });
        s.commit_environments();
        assert!(!s.switch_workspace(&id));
        assert_eq!(
            s.dialog,
            super::Dialog::UnsavedSecrets(super::Leave::Switch)
        );
        assert_eq!(s.ws.vars()["session_token"], "synthetic");
        assert!(!s.owns_workspace());
        s.dismiss();
        assert!(s.switch_to(&id, true));
        finish(&mut s);
        assert!(s.owns_workspace());
        assert_eq!(s.ws.requests[0].name, "Stored");

        let stale = s.workspaces.clone();
        let other = storage::create_workspace("Other").unwrap();
        storage::set_last_workspace(&other.id).unwrap();
        s.delete_workspace();
        assert_eq!(s.dialog, super::Dialog::DeleteWorkspace);
        s.confirm_workspace();
        finish(&mut s);
        assert_eq!(s.workspace_id(), storage::DEFAULT_WORKSPACE);
        assert!(!dir.exists());
        assert_eq!(
            storage::Registry::load().unwrap().last,
            storage::DEFAULT_WORKSPACE
        );

        s.workspaces = stale;
        assert!(s.switch_workspace(&id));
        finish(&mut s);
        assert!(s.notice.contains("no longer exists"));
        assert!(s.workspaces.iter().all(|w| w.id != id));
        assert_eq!(s.workspace_id(), storage::DEFAULT_WORKSPACE);
        assert!(!dir.exists());
        s.worker.take().unwrap().close();
    }

    #[test]
    fn blank_start_keeps_saved_requests_and_applies_workspace_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let (store, mut ws) = opened(dir.path(), "First");
        ws.preferences.restore_tabs = false;
        ws.preferences.redirects = true;
        let mut s = super::State::default();
        s.adopt("one", Ok((store, ws)));
        assert_eq!(s.tabs.len(), 1);
        assert_eq!(s.tab().request.revision, 0);
        assert!(s.tab().request.options.follow_redirects);
        assert_eq!(s.ws.requests[0].name, "First");
        assert!(!s.ws.requests[0].options.follow_redirects);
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
    #[cfg(target_os = "linux")]
    #[ignore = "run scripts/check-keyring.sh with a disposable D-Bus session and keyring"]
    fn private_keyring_deletion_preserves_the_same_id_in_another_workspace() {
        assert_eq!(
            std::env::var("RUNE_ISOLATED_TEST_KEYRING").as_deref(),
            Ok("1")
        );
        let mut s = super::super::tests::workspace();
        let (workspace, opened) = storage::create_and_open_workspace("Disposable").unwrap();
        s.replace_with(&workspace.id, opened);
        let id = model::id();
        let scoped = storage::secret_key(&workspace.id, &id);
        let other = storage::secret_key(storage::DEFAULT_WORKSPACE, &id);
        storage::set_secret(&other, "other-workspace").unwrap();
        s.environments();
        s.envs[0].variables.push(model::Variable {
            id,
            name: "token".into(),
            value: "delete-only-this-entry".into(),
            secret: true,
        });
        s.commit_environments();
        assert!(s.flush());
        assert_eq!(
            storage::get_secret(&scoped).unwrap(),
            "delete-only-this-entry"
        );
        s.delete_workspace();
        s.confirm_workspace();
        finish(&mut s);
        assert_eq!(s.workspace_id(), storage::DEFAULT_WORKSPACE);
        assert!(s.pending_removals.is_empty());
        assert!(storage::get_secret(&scoped).is_err());
        assert_eq!(storage::get_secret(&other).unwrap(), "other-workspace");
        storage::delete_secret(&other).unwrap();
        s.worker.take().unwrap().close();
    }

    #[test]
    fn deletion_waits_for_keyring_cleanup_and_retries_only_failed_scoped_keys() {
        use super::{Dialog, Leave, Operation, persistence};
        use std::sync::mpsc;

        if !isolated_registry() {
            return;
        }
        let mut s = super::super::tests::workspace();
        let (info, (store, mut snapshot)) =
            storage::create_and_open_workspace("Disposable").unwrap();
        let id = info.id;
        snapshot.environments[0].variables = ["current", "retired"]
            .map(|name| model::Variable {
                id: name.into(),
                name: name.into(),
                value: "synthetic".into(),
                secret: true,
            })
            .into();
        s.adopt(&id, Ok((store, snapshot)));
        s.worker = Some(persistence::Worker::start_with_writer(
            s.store.take().unwrap(),
            &id,
            &s.ws,
            |_| {},
            |_, _| Err("locked".into()),
        ));
        s.environments();
        s.envs[0].variables.pop();
        s.commit_environments();
        assert!(s.schedule_with_keyring(Operation::Delete, false, |_| panic!("premature removal")));
        finish(&mut s);
        assert_eq!(s.dialog, Dialog::UnsavedSecrets(Leave::Delete));
        assert!(s.pending_removals.is_empty());
        assert!(s.owns_workspace());
        s.dismiss();
        let (tx, rx) = mpsc::channel();
        assert!(
            s.schedule_with_keyring(Operation::Delete, true, move |key| {
                tx.send(key.to_owned()).unwrap();
                if key.ends_with("/retired") {
                    Err("locked".into())
                } else {
                    Ok(())
                }
            })
        );
        assert!(!s.can_quit());
        finish(&mut s);
        assert_eq!(
            rx.into_iter().collect::<Vec<_>>(),
            [format!("{id}/current"), format!("{id}/retired")]
        );
        assert_eq!(s.workspace_id(), storage::DEFAULT_WORKSPACE);
        assert_eq!(s.dialog, Dialog::CredentialCleanup);
        assert!(!s.notice.starts_with("Deleted"));
        s.dismiss();
        assert!(!s.can_quit());
        assert_eq!(s.dialog, Dialog::CredentialCleanup);
        assert!(!s.switch_workspace("other"));
        let (tx, rx) = mpsc::channel();
        assert!(
            s.schedule_with_keyring(Operation::RetryCleanup, false, move |key| {
                tx.send(key.to_owned()).unwrap();
                Ok(())
            })
        );
        finish(&mut s);
        assert_eq!(
            rx.into_iter().collect::<Vec<_>>(),
            [format!("{id}/retired")]
        );
        assert!(s.pending_removals.is_empty());
        assert!(s.can_quit());
        s.worker.take().unwrap().close();
    }

    #[test]
    fn failed_deletion_preserves_writer_and_never_clears_credentials() {
        if !isolated_registry() {
            return;
        }
        let mut s = super::super::tests::workspace();
        let (info, opened) = storage::create_and_open_workspace("Writable").unwrap();
        s.replace_with(&info.id, opened);
        s.ws.environments[0].variables.push(model::Variable {
            id: "existing".into(),
            name: "token".into(),
            value: "synthetic".into(),
            secret: true,
        });
        let registry = storage::data_dir().unwrap().join("workspaces.json");
        let backup = registry.with_extension("backup");
        std::fs::rename(&registry, &backup).unwrap();
        std::fs::create_dir(&registry).unwrap();
        assert!(
            s.schedule_with_keyring(super::Operation::Delete, false, |_| panic!(
                "unexpected removal"
            ))
        );
        finish(&mut s);
        std::fs::remove_dir(&registry).unwrap();
        std::fs::rename(&backup, &registry).unwrap();
        assert!(s.notice.contains("Cannot save workspaces"), "{}", s.notice);
        assert_eq!(s.workspace_id(), info.id);
        assert!(s.owns_workspace());
        assert!(s.pending_removals.is_empty());
        assert!(super::persistence::open(&info.id).is_err());
        s.worker.take().unwrap().close();
    }

    #[test]
    fn failed_keyring_write_blocks_switch_and_quit_until_retried_or_discarded() {
        use super::super::{Dialog, Leave};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        if !isolated_registry() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let mut s = super::super::tests::workspace();
        let attempts = Arc::new(AtomicUsize::new(0));
        let writes = attempts.clone();
        let store = storage::Store::open_dir(root.path()).unwrap();
        s.worker = Some(crate::persistence::Worker::start_with_writer(
            store,
            "test",
            &s.ws,
            |_| {},
            move |_, value| {
                assert_eq!(value, Some("synthetic-session-value"));
                if writes.fetch_add(1, Ordering::SeqCst) == 0 {
                    Err("keyring locked".into())
                } else {
                    Ok(())
                }
            },
        ));
        s.environments();
        s.envs[s.env_index].variables.push(model::Variable {
            id: model::id(),
            name: "token".into(),
            value: "synthetic-session-value".into(),
            secret: true,
        });
        s.commit_environments();
        assert!(s.switch_workspace("other"));
        finish(&mut s);
        assert_eq!(s.dialog, Dialog::UnsavedSecrets(Leave::Switch));
        assert_eq!(s.target, "other");
        assert!(s.session_only);
        assert_eq!(s.ws.vars()["token"], "synthetic-session-value");
        s.dismiss();
        s.persist();
        assert!(!s.can_quit());
        assert_eq!(s.dialog, Dialog::UnsavedSecrets(Leave::Quit));
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert!(s.flush_for(Leave::Quit, "", true));
        #[cfg(unix)]
        {
            s.dismiss();
            s.updater.restart = Some(root.path().join("missing-executable"));
            s.restart(&mut rune::Tx::default(), true);
            assert!(s.notice.contains("Cannot restart"));
            assert!(!s.can_quit());
            assert_eq!(s.dialog, Dialog::UnsavedSecrets(Leave::Quit));
            // A file can exist and be executable yet still fail to launch.
            use std::os::unix::fs::PermissionsExt;
            let broken = root.path().join("new-version");
            std::fs::write(&broken, "#!/nonexistent/aether-test-interpreter\n").unwrap();
            std::fs::set_permissions(&broken, std::fs::Permissions::from_mode(0o700)).unwrap();
            s.dismiss();
            s.updater.restart = Some(broken);
            s.restart_to_update(&mut rune::Tx::default());
            assert_eq!(s.dialog, Dialog::UnsavedSecrets(Leave::Restart));
            s.leave_without_secrets(&mut rune::Tx::default());
            assert!(s.notice.contains("Cannot restart"));
            assert!(s.owns_workspace());
            assert_eq!(s.ws.vars()["token"], "synthetic-session-value");
            assert!(!s.can_quit());
            assert_eq!(s.dialog, Dialog::UnsavedSecrets(Leave::Quit));
            // An invalid binary must not fall through to a shell interpreter.
            let invalid = root.path().join("damaged-update");
            std::fs::write(&invalid, "exit 54\n").unwrap();
            std::fs::set_permissions(&invalid, std::fs::Permissions::from_mode(0o700)).unwrap();
            s.dismiss();
            s.updater.restart = Some(invalid);
            s.restart(&mut rune::Tx::default(), true);
            assert!(s.notice.contains("Cannot restart"));
            assert_eq!(s.ws.vars()["token"], "synthetic-session-value");
            assert!(!s.can_quit());
            assert_eq!(attempts.load(Ordering::SeqCst), 1);
        }
        // A failed switch after confirmation must not destroy the retry.
        s.retry_secrets();
        assert!(s.can_quit());
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        s.worker.take().unwrap().close();
        let stored = storage::Store::open_dir(root.path())
            .unwrap()
            .load()
            .unwrap();
        assert!(
            stored.environments[stored.selected].variables[0]
                .value
                .is_empty()
        );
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
