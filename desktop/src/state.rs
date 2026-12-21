use crate::{
    fields::Fields,
    persistence::{self, Worker},
};
use model::{Auth, Environment, History, Request, Workspace, interchange};
use rune::{Tx, Waker};
pub(crate) mod collaboration;
pub(crate) use collaboration::{SyncBadge, SyncTone};
#[cfg(test)]
mod import_tests;
#[cfg(test)]
mod interaction_tests;
mod recovery;
mod trash;
pub mod updates;
mod versions;
mod workspaces;

use std::{
    collections::HashSet,
    sync::mpsc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Dialog {
    #[default]
    None,
    Save,
    Manage,
    Folder,
    Responses,
    Options,
    Bulk,
    OAuth,
    Method,
    Console,
    Delete,
    Close,
    Quit,
    UnsavedSecrets(Leave),
    CredentialCleanup,
    Settings,
    Commands,
    Import,
    Preview,
    ExportPicker,
    Export,
    ExportEnvironment,
    Environments,
    NewWorkspace,
    AddWorkspace,
    Connections,
    TeamReview,
    TeamTrust,
    TeamDisconnect(bool),
    TeamPassword,
    TeamCreateCollection,
    TeamAccess,
    TeamCreateKey,
    OutdatedSave(bool),
    ChangeHistory,
    RenameWorkspace,
    DeleteWorkspace,
    ProtocolConnect(bool),
    Recovery,
    Versions,
    Trash,
    Purge,
    ProductionSend,
    Schema,
    ProductionSchema,
    ProductionRun(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leave {
    Quit,
    Create,
    Switch,
    Delete,
    Restart,
}

pub(crate) fn mutating(method: &str) -> bool {
    !matches!(method.trim(), "GET" | "HEAD" | "OPTIONS" | "TRACE")
}
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    #[default]
    Split,
    Request,
    Response,
}

#[derive(Default)]
pub struct Tab {
    recovery: recovery::Tracker,
    pub grpc: Option<Box<crate::protocols::State>>,
    pub test_results: Vec<String>,
    pub test_error: String,
    pub script_post: bool,
    pub id: u64,
    pub request: Request,
    pub dirty: bool,
    pub outdated: bool,
    pub section: usize,
    pub running: Option<Run>,
    pub response: Option<transport::Response>,
    pub error: String,
    pub url_required: bool,
    pub raw: bool,
    pub headers: bool,
    pub pane: Pane,
    pub inspector: bool,
    pub find: bool,
    pub search: String,
    pub sent_as: String,
    pub page: usize,
    pub multipart_draft: Vec<model::Part>,
    pub form_draft: Vec<model::Part>,
    pub form_raw: bool,
    pub schema: crate::schema::Explorer,
    pub graphql: bool,
    pub graphql_query: String,
    pub graphql_variables: String,
    pub viewer: crate::viewer::Options,
    pub media: Option<crate::viewer::Media>,
}
impl Tab {
    pub fn edited(&self) -> bool {
        self.dirty
            || self
                .grpc
                .as_ref()
                .is_some_and(|g| self.request.protocol.as_ref().is_none_or(|p| g.changed(p)))
    }
    pub fn needs_confirmation(&self) -> bool {
        self.edited() || self.grpc.as_ref().is_some_and(|g| g.running())
    }
    pub fn draft(&self) -> Request {
        let mut request = self.request.clone();
        if let Some(g) = &self.grpc {
            request.protocol = Some(g.definition());
        }
        request
    }
}
struct PendingHttp {
    request: Request,
    path: Option<std::path::PathBuf>,
    timeout: u64,
    credential: Option<String>,
}
enum SavePrompt {
    BeforeForm { after_save: Dialog },
    ResumeForm,
}
pub struct Run {
    pub started: Instant,
    number: u64,
    cancel: Option<transport::Cancel>,
    pending: Option<PendingHttp>,
    history: Option<History>,
    scripts: model::automation::Collection,
    download: bool,
    draft: Request,
    variables: std::collections::BTreeMap<String, String>,
}
enum Update {
    Release(updates::Updater),
    Events(u64, u64, crate::viewer::Events),
    Network(
        u64,
        u64,
        Box<Result<transport::Response, String>>,
        Option<crate::viewer::Media>,
    ),
    Storage(persistence::Event),
}
#[derive(Clone)]
struct Sink(mpsc::Sender<Update>, Waker);
impl Sink {
    fn post(&self, event: Update) {
        if self.0.send(event).is_ok() {
            (self.1)();
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeItem {
    Folder(String),
    Request(String),
}
#[derive(Clone, PartialEq, Eq)]
pub enum TreeMenu {
    Item(TreeItem),
    Example {
        path: std::path::PathBuf,
        name: String,
    },
}
pub struct Rename {
    pub in_title: bool,
    pub item: TreeItem,
    pub name: String,
    pub creating: bool,
}
#[derive(Default)]
pub struct State {
    pub updater: updates::Updater,
    pub preferences: model::Preferences,
    pub settings_page: crate::settings::Page,
    pub appearance: crate::appearance::Appearance,
    initialize_appearance: bool,
    pub ws: Workspace,
    /// Registry ID of the open workspace; empty means the default one.
    pub workspace: String,
    pub workspaces: Vec<storage::WorkspaceInfo>,
    workspace_job: Option<workspaces::Pending>,
    team: collaboration::Team,
    pending_removals: std::collections::BTreeSet<String>,
    /// The opened workspace's Store, until setup() hands it to the writer.
    store: Option<storage::Store>,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub fields: Fields,
    pub filter: String,
    pub tree_menu: Option<TreeMenu>,
    pub tree_point: Option<rune::PointerPress>,
    pub rename: Option<Rename>,
    pub configs: Vec<crate::config::Config>,
    pub active_config: Option<usize>,
    pub responses: crate::responses::State,
    pub bulk: crate::bulk::State,
    pub oauth: crate::oauth::State,
    pub refreshes: crate::oauth::Queue,
    pub oauth_accounts: crate::oauth::Accounts,
    pub options: crate::options::Draft,
    pub runner: crate::runner::Runner,
    recent: Vec<Request>,
    pub console: Vec<String>,
    pub closed: Vec<String>,
    pub include_examples: bool,

    pub selection: crate::organize::Selection,
    pub command_index: usize,

    pub collapsed: HashSet<String>,
    /// Saved examples per request id, and the requests showing them in the tree.
    pub examples: crate::responses::Index,
    pub examples_open: HashSet<String>,
    /// Right-click menu on a request tab: the tab's id and where it opened.
    pub tab_menu: Option<(u64, rune::PointerPress)>,
    pub tab_bar_width: f32,
    pub tab_content_width: f32,
    pub tab_offset: std::rc::Rc<std::cell::Cell<f32>>,
    /// Tabs still to close after "Close other/all tabs", by tab id. Unsaved
    /// tabs are asked about one at a time through the Close dialog.
    close_queue: Vec<u64>,
    close_focus: Option<u64>,
    pub sidebar_hidden: std::cell::Cell<bool>,
    pub sidebar_override: Option<bool>,
    /// The collection runner has a tab in the strip.
    pub runner_tab: bool,
    /// The runner page is what the workspace shows.
    pub runner_view: bool,
    pub history: bool,
    pub dialog: Dialog,
    pub input: String,
    pub detail: String,
    pub check: bool,
    pub target: String,
    pub preview: Option<interchange::Preview>,
    pub import_page: usize,
    pub envs: Vec<Environment>,
    pub env_index: usize,
    // Reveal validation errors without changing the intended active environment.
    pub env_problem: Option<(usize, String)>,
    pub delete_env: bool,
    pub session_only: bool,
    pub notice: String,
    pub notice_undo: bool,
    pub storage_error: String,
    pub(crate) network: Option<transport::Client>,
    worker: Option<Worker>,
    pub recoveries: Vec<storage::Checkpoint>,
    versions: versions::Browser,
    clear_checkpoints: Vec<String>,
    sink: Option<Sink>,
    updates: Option<mpsc::Receiver<Update>>,
    sequence: u64,
    delete_folder: bool,
    after_save: Dialog,
    save_prompt: Option<SavePrompt>,
    pending_download: Option<std::path::PathBuf>,
    focus: Option<&'static str>,
    notice_at: Option<f64>,
}
impl State {
    pub fn start(appearance: crate::appearance::Appearance, initialize_appearance: bool) -> Self {
        let registry = storage::Registry::load().unwrap_or_default();
        let mut s = Self {
            appearance,
            initialize_appearance,
            workspaces: registry.workspaces,
            ..Self::default()
        };
        let id = registry.last;
        if let Err(error) = s.team.load(&s.workspaces) {
            s.notify(&error);
        }
        let opened = persistence::open(&id).and_then(|(store, ws)| {
            let link = collaboration::Link::load(&store)?;
            s.team.opened(&id, link);
            Ok((store, ws))
        });
        s.adopt(&id, opened);
        s
    }
    /// Show a freshly opened workspace. On a failed open the session stays
    /// read-only: no writer starts, so nothing can overwrite the stored data.
    fn adopt(&mut self, id: &str, opened: Result<(storage::Store, Workspace), String>) {
        id.clone_into(&mut self.workspace);
        persistence::activate(id);
        let s = self;
        match opened {
            Ok((store, ws)) => {
                s.store = Some(store);
                s.ws = ws;
            }
            Err(e) => s.storage_error = format!("Read-only session. {e}"),
        }
        if s.ws.environments.is_empty() {
            s.ws.environments = Workspace::default().environments
        }
        s.ws.selected = s.ws.selected.min(s.ws.environments.len() - 1);
        if s.ws.preferences.restore_tabs {
            for id in s.ws.tabs.clone() {
                if let Some(r) = s.ws.requests.iter().find(|r| r.id == id).cloned() {
                    s.push(r, false);
                }
            }
        }
        if s.tabs.is_empty() {
            s.push(s.ws.preferences.new_request(), false)
        }
        s.active = s
            .tabs
            .iter()
            .position(|t| t.request.id == s.ws.active)
            .unwrap_or(0);
        for path in crate::navigation::all_folders(s) {
            s.add_folder(&path);
        }
        crate::responses::reindex(s);
        s.focus = Some(if s.grpc_active() {
            "grpc-endpoint"
        } else {
            "url"
        });
    }
    pub fn setup(&mut self, wake: Waker) {
        let (tx, rx) = mpsc::channel();
        let sink = Sink(tx, wake);
        self.sink = Some(sink.clone());
        self.updates = Some(rx);
        self.update_app(updates::Action::Startup);
        if let Some(store) = self.store.take() {
            self.start_worker(store);
            if self.initialize_appearance {
                self.persist_appearance(true);
            }
        }
    }

    fn persist_appearance(&mut self, initialize: bool) {
        if !self
            .worker
            .as_ref()
            .is_some_and(|w| w.appearance(self.appearance, initialize))
        {
            self.notify("Could not save appearance. This change applies only to this session.");
        }
    }

    pub fn set_appearance(&mut self, choice: crate::appearance::Appearance, tx: &mut Tx) {
        self.fields.menu = None;
        self.appearance = choice;
        tx.set_color_scheme(choice.native());
        tx.instant();
        self.persist_appearance(false);
    }

    fn start_worker(&mut self, store: storage::Store) {
        let Some(sink) = self.sink.clone() else {
            return;
        };
        self.worker = Some(Worker::start(
            store,
            self.workspace_id(),
            &self.ws,
            move |ev| sink.post(Update::Storage(ev)),
        ));
    }
    pub fn poll(&mut self, now: f64, tx: &mut Tx) -> bool {
        if self.workspace_job.is_some() {
            let done = self.poll_workspace();
            if done {
                tx.instant();
            }
            tx.wake_at(if done { now } else { now + 0.025 });
            return done;
        }
        // Resizing can unmount the tree and its overlay without a menu close event.
        if self.sidebar_hidden.get() {
            self.tree_menu = None;
            self.tree_point = None;
        }
        let mut changed = match self.dialog {
            Dialog::OAuth => crate::oauth::poll(self, now, tx),
            Dialog::Schema => crate::schema::poll(self, now, tx),
            _ => false,
        };
        // A run keeps going while another tab is in front.
        if self.runner_tab || self.runner.running {
            changed |= crate::runner::poll(self, now, tx);
        }
        if self.refreshes.active() {
            changed = true;
        }
        if crate::oauth::tick(self) {
            tx.wake_at(now + 0.04);
        }
        for tab in &mut self.tabs {
            if let Some(grpc) = &mut tab.grpc {
                changed |= crate::protocols::poll(grpc, now, tx);
            }
        }
        let mut event_batches = 0;
        while let Some(update) = self.updates.as_ref().and_then(|r| r.try_recv().ok()) {
            changed = true;
            use persistence::Event::*;
            match update {
                Update::Release(status) => self.received_release(status),
                Update::Events(id, num, events) => {
                    if let Some(tab) = self
                        .tabs
                        .iter_mut()
                        .find(|t| t.id == id && t.running.as_ref().is_some_and(|r| r.number == num))
                    {
                        events.append(tab);
                    }
                    // A busy stream must yield to paint and Cancel even if the queue never empties.
                    event_batches += 1;
                    if event_batches == 32 {
                        tx.wake_at(now);
                        break;
                    }
                }
                Update::Network(id, num, result, media) => {
                    // The completed response adds its own toolbars and
                    // remounts the list. Restore only this visible attempt.
                    let t = self.tab();
                    if t.id == id
                        && result.is_ok()
                        && t.running.as_ref().is_some_and(|r| r.number == num)
                        && matches!(t.media, Some(crate::viewer::Media::Events(_)))
                    {
                        tx.scroll_to_instant("events", 0., t.viewer.stream_offset.get());
                    }
                    if let Some(tab) = self
                        .tabs
                        .iter_mut()
                        .find(|t| t.id == id && t.running.as_ref().is_some_and(|r| r.number == num))
                        && !matches!(&tab.media, Some(crate::viewer::Media::Events(e)) if !e.is_empty())
                    {
                        tab.media = media;
                    }
                    self.completed(id, num, *result);
                }
                Update::Storage(Changes(attempt, result)) => self.received_changes(attempt, result),
                Update::Storage(Versions(attempt, result)) => {
                    self.received_versions(attempt, result)
                }
                Update::Storage(ExampleDeleted(path, deleted)) => {
                    crate::responses::delete_finished(self, &path, deleted);
                }
                Update::Storage(Purged(ids)) => {
                    self.responses.purged(&ids);
                    let count = self.ws.pending_purge.len();
                    self.ws.pending_purge.retain(|id| !ids.contains(id));
                    self.examples.retain(|id, _| !ids.contains(id));
                    if count != self.ws.pending_purge.len() {
                        self.persist();
                    }
                }
                Update::Storage(Recover(rows)) => {
                    self.recoveries = rows;
                    if self.dialog == Dialog::None {
                        self.show(Dialog::Recovery);
                    } else {
                        self.notify(crate::ui::key_hint!(
                            "Use ",
                            "K",
                            " → Recover drafts to review unsaved requests."
                        ));
                    }
                }
                Update::Storage(AppearanceFailed) => self
                    .notify("Could not save appearance. This change applies only to this session."),
                Update::Storage(Saved) => self.storage_error.clear(),
                Update::Storage(Error(e)) => self.storage_error = e,
                Update::Storage(SessionOnly) => {
                    self.session_only = true;
                    self.notify("Keyring unavailable. Secret changes are session-only. Check your keyring before quitting.")
                }
                Update::Storage(SecretsSaved) => {
                    if self.session_only {
                        self.notify("Secret changes saved to the keyring.");
                    }
                    self.session_only = false;
                }
                Update::Storage(Secret(id, value)) => {
                    if !self
                        .ws
                        .environments
                        .iter()
                        .flat_map(|env| &env.variables)
                        .any(|v| v.secret && v.id == id && v.value.is_empty())
                    {
                        continue;
                    }
                    let Some(value) = crate::oauth::decode(self, &id, value) else {
                        self.notify("Could not restore OAuth credentials. Authorize again.");
                        continue;
                    };
                    for env in self.ws.environments.iter_mut().chain(&mut self.envs) {
                        for v in &mut env.variables {
                            if v.secret && v.id == id && v.value.is_empty() {
                                v.value.clone_from(&value)
                            }
                        }
                    }
                }
            }
        }
        changed |= crate::responses::poll(self, now, tx);
        changed |= self.poll_updates(now, tx);
        changed |= self.poll_team(now, tx);
        self.checkpoint_tabs(now, tx);
        if let Some(key) = self.focus.take() {
            tx.focus(key, true);
            if key == "grpc-endpoint" {
                tx.scroll_into_view(format!("request-tab-{}", self.active));
            }
            changed = true;
        }
        if !self.notice.is_empty() {
            let start = *self.notice_at.get_or_insert(now);
            if now - start >= 6. {
                self.notice.clear();
                changed = true
            } else {
                tx.wake_at(start + 6.)
            }
        }
        if changed {
            tx.instant();
        }
        changed
    }
    pub fn notify(&mut self, text: &str) {
        self.notice = text.to_owned();
        self.notice_at = None;
        self.notice_undo = false;
    }
    pub(crate) fn notify_undo(&mut self, text: &str) {
        self.notify(text);
        self.notice_undo = true;
    }
    pub(crate) fn persist_rotation(&mut self, id: &str, record: String) {
        if let Some(worker) = &self.worker {
            worker.rotate(id, record);
            self.persist();
        }
    }
    pub fn persist(&mut self) {
        if self.is_linked()
            && let Err(error) = self.stage_team()
        {
            self.storage_error = error;
            return;
        }
        self.write_snapshot(None);
    }
    fn write_snapshot(&mut self, save: Option<String>) {
        self.ws.tabs = self
            .tabs
            .iter()
            .filter(|t| t.request.revision > 0)
            .map(|t| t.request.id.clone())
            .collect();
        self.ws.active = self.tab().request.id.clone();
        if let Some(w) = &self.worker {
            for tab in &mut self.tabs {
                if !tab.edited() {
                    tab.retire(&mut self.clear_checkpoints);
                }
            }
            let clear = std::mem::take(&mut self.clear_checkpoints);
            w.save_linked(&self.ws, clear, save, self.link())
        }
    }
    pub fn retry_storage(&mut self) {
        if self.worker.is_some() {
            self.persist()
        } else {
            self.storage_error =
                "Workspace not loaded. Close other instances and reopen to retry.".into()
        }
    }
    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }
    pub fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }
    fn push_private_copy(&mut self, request: Request) {
        self.push(request, true);
    }
    fn push(&mut self, request: Request, dirty: bool) {
        self.sequence += 1;
        let graphql = request.graphql && request.body_kind == model::Body::Json;
        let (graphql_query, graphql_variables) = if graphql {
            crate::editor::graphql_parts(&request.body).unwrap_or_default()
        } else {
            Default::default()
        };
        self.tabs.push(Tab {
            graphql,
            graphql_query,
            graphql_variables,
            grpc: request
                .protocol
                .as_ref()
                .map(|p| Box::new(crate::protocols::State::restore(p))),
            id: self.sequence,
            section: if request.body_kind == model::Body::None {
                0
            } else {
                3
            },
            request,
            dirty,
            ..Default::default()
        });
        self.active_config = None;
        self.runner_view = false;
        self.active = self.tabs.len() - 1;
    }
    pub fn edit(&mut self, change: impl FnOnce(&mut Request)) {
        let tab = self.tab_mut();
        change(&mut tab.request);
        if !tab.request.url.trim().is_empty() {
            tab.url_required = false;
        }
        tab.dirty = true;
        if !tab.sent_as.is_empty() && !tab.sent_as.ends_with("earlier draft") {
            tab.sent_as.push_str(" · earlier draft");
        }
    }
    pub fn new_tab(&mut self) {
        self.push(self.ws.preferences.new_request(), false);
        self.focus = Some("url");
        self.fields.clear();
    }
    pub fn local_example(&mut self) {
        self.new_tab();
        self.edit(|r| r.set_url("http://localhost:3000/users?limit=10".into()));
    }
    pub fn focus_url(&mut self) {
        if self.tab().pane == Pane::Response {
            self.tab_mut().pane = Pane::Split;
        }
        self.focus = Some("url");
    }
    pub fn new_grpc(&mut self, folder: String, session: crate::protocols::State) {
        let protocol = session.definition();
        self.push(
            Request {
                folder,
                method: protocol.label().into(),
                protocol: Some(protocol),
                ..Default::default()
            },
            false,
        );
        self.focus = Some("grpc-endpoint");
        self.fields.clear();
    }
    pub fn grpc_active(&self) -> bool {
        self.config().is_none() && self.tab().grpc.is_some()
    }
    pub fn select(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active_config = None;
            self.runner_view = false;
            self.active = index;
            self.fields.clear();
            self.write_snapshot(None);
        }
    }
    pub fn open(&mut self, id: &str) {
        if let Some(i) = self.tabs.iter().position(|t| t.request.id == id) {
            self.select(i);
            return;
        }
        if let Some(r) = self.ws.requests.iter().find(|r| r.id == id).cloned() {
            if self.tab().grpc.is_none()
                && self.tab().request.revision == 0
                && !self.tab().dirty
                && self.tab().running.is_none()
                && self.tab().response.is_none()
            {
                self.tabs.remove(self.active);
            }
            self.push(r, false);
            self.fields.clear();
            self.write_snapshot(None);
        } else {
            self.notify("This request is no longer saved.")
        }
    }
    pub fn close(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.close_queue.clear();
        self.close_focus = None;
        if self.tabs[index].needs_confirmation() {
            self.runner_view = false;
            self.active_config = None;
            self.active = index;
            self.show(Dialog::Close)
        } else {
            self.remove_tab(index)
        }
    }
    /// Closes several request tabs. `keep` stays open and is selected
    /// afterwards; unsaved tabs still get the Save/Discard prompt.
    pub fn close_tabs(&mut self, ids: Vec<u64>, keep: Option<u64>) {
        self.tab_menu = None;
        self.close_queue = ids;
        self.close_queue.reverse();
        self.close_focus = keep;
        self.continue_closing();
    }
    /// "Discard" in the Close prompt, then on to any remaining bulk close.
    fn discard_and_close(&mut self) {
        self.dismiss();
        if let Some(i) = self.active_config {
            self.remove_config(i)
        } else {
            self.remove_tab(self.active);
            self.continue_closing();
        }
    }
    /// "Keep editing" stops a bulk close as well as the current prompt.
    pub fn cancel_closing(&mut self) {
        self.close_queue.clear();
        self.close_focus = None;
        self.dismiss();
    }
    fn continue_closing(&mut self) {
        while let Some(id) = self.close_queue.pop() {
            let Some(i) = self.tabs.iter().position(|t| t.id == id) else {
                continue;
            };
            if self.tabs[i].needs_confirmation() {
                self.active_config = None;
                self.runner_view = false;
                self.active = i;
                self.fields.clear();
                return self.show(Dialog::Close);
            }
            self.remove_tab(i);
        }
        if let Some(keep) = self.close_focus.take()
            && let Some(i) = self.tabs.iter().position(|t| t.id == keep)
        {
            self.select(i);
        }
    }
    pub fn reopen(&mut self) {
        while let Some(id) = self.closed.pop() {
            if self.ws.requests.iter().any(|r| r.id == id) {
                self.open(&id);
                return;
            }
        }
        self.notify("No recently closed saved requests.");
    }
    fn remove_tab(&mut self, index: usize) {
        if self.tabs[index].request.revision > 0 {
            self.closed.push(self.tabs[index].request.id.clone());
            if self.closed.len() > 20 {
                self.closed.remove(0);
            }
        }
        self.tabs[index].retire(&mut self.clear_checkpoints);
        if let Some(cancel) = self.tabs.remove(index).running.and_then(|run| run.cancel) {
            cancel.cancel()
        }
        if self.tabs.is_empty() {
            let selected = self.active_config;
            self.new_tab();
            self.active_config = selected;
            if selected.is_some() {
                self.focus = None;
            }
        } else if index < self.active || self.active == self.tabs.len() {
            self.active -= 1
        }
        self.fields.clear();
        self.write_snapshot(None)
    }
    pub fn can_quit(&mut self) -> bool {
        if self.workspace_busy() {
            return false;
        }
        if let Some(i) = self.configs.iter().position(|c| c.dirty(&self.ws)) {
            self.active_config = Some(i);
            self.show(Dialog::Quit);
            return false;
        }
        if let Some(i) = self.tabs.iter().position(Tab::needs_confirmation) {
            self.runner_view = false;
            self.active_config = None;
            self.active = i;
            self.show(Dialog::Quit);
            false
        } else {
            self.discard_checkpoints();
            self.flush()
        }
    }
    fn flush(&mut self) -> bool {
        self.flush_for(Leave::Quit, "", false)
    }
    fn flush_for(&mut self, action: Leave, destination: &str, discard_secrets: bool) -> bool {
        let unsaved = if let Some(worker) = &self.worker {
            match worker.flush() {
                Ok(()) => false,
                Err(persistence::FlushError::Save(message)) => {
                    self.storage_error = message;
                    return false;
                }
                Err(persistence::FlushError::Secrets) => true,
            }
        } else {
            self.session_only
                && self
                    .ws
                    .environments
                    .iter()
                    .flat_map(|e| &e.variables)
                    .any(|v| v.secret && !v.value.is_empty())
        };
        if unsaved && !discard_secrets {
            self.session_only = true;
            self.show(Dialog::UnsavedSecrets(action));
            destination.clone_into(&mut self.target);
            return false;
        }
        true
    }
    pub fn retry_secrets(&mut self) {
        self.dismiss();
        if let Some(worker) = &self.worker {
            worker.retry_secrets();
            self.persist();
            self.notify("Retrying the keyring save…");
        }
    }
    pub fn leave_without_secrets(&mut self, tx: &mut Tx) {
        let Dialog::UnsavedSecrets(action) = self.dialog else {
            return;
        };
        let destination = std::mem::take(&mut self.target);
        self.dismiss();
        match action {
            Leave::Quit => {
                // A draft can be checkpointed again while the keyring
                // warning is open. Retire it only after confirming exit.
                self.discard_checkpoints();
                if self.flush_for(action, "", true) {
                    tx.quit();
                }
            }
            Leave::Create => self.create_and_switch(destination, true),
            Leave::Switch => {
                self.switch_to(&destination, true);
            }
            Leave::Delete => self.remove_current_workspace(true),
            Leave::Restart => self.restart(tx, true),
        }
    }
    pub fn close_runner(&mut self) {
        crate::runner::dismiss(&mut self.runner);
        self.runner_tab = false;
        self.runner_view = false;
    }
    pub fn toggle_sidebar(&mut self) {
        self.sidebar_override = Some(self.sidebar_hidden.get());
    }
    pub fn show_history(&mut self, enabled: bool) {
        self.history = enabled;
        self.sidebar_override = Some(true);
    }
    pub fn clear_history(&mut self) {
        self.recent.clear();
        self.ws.history.clear();
        self.persist()
    }
    pub fn history_name(&self, index: usize) -> String {
        self.recent
            .get(index)
            .or_else(|| {
                let id = &self.ws.history.get(index)?.request_id;
                self.ws
                    .requests
                    .iter()
                    .find(|r| !id.is_empty() && r.id == *id)
            })
            .map(display_name)
            .unwrap_or_else(|| "Unsaved request".into())
    }
    pub fn open_history(&mut self, index: usize) {
        let Some(h) = self.ws.history.get(index).cloned() else {
            return;
        };
        if self.ws.hidden(&h.request_id) {
            return self.notify("Restore this request from Trash before reopening.");
        }
        if let Some(mut draft) = self.recent.get(index).cloned() {
            if self.ws.requests.iter().any(|r| r == &draft)
                && !self
                    .tabs
                    .iter()
                    .any(|t| t.request.id == draft.id && t.dirty)
            {
                return self.open(&draft.id);
            }
            let blocked = self.team_flags().request_flagged(&self.ws, &draft);
            let to = model::id();
            draft.id.clone_from(&to);
            draft.revision = 0;
            if !self.ws.folders.contains(&draft.folder) && draft.auth == Auth::Inherit {
                draft.auth = Auth::None;
            }
            self.push_private_copy(draft);
            if blocked && self.carry_team_flag(&to) {
                self.write_snapshot(None);
            }
            self.fields.clear();
            return self.notify("Opened a session snapshot. Review current variables and authorization before sending.");
        }
        if h.request_id.is_empty() {
            self.notify("Unsaved request. Only timing and status were recorded.");
            return;
        }
        self.open(&h.request_id);
        if self.tab().request.id == h.request_id
            && (self.tab().dirty || self.tab().request.revision != h.revision)
        {
            self.notify("This request has changed since it was sent. Showing the current draft.")
        }
    }
    pub fn missing(&self) -> Vec<String> {
        let request = &self.tab().request;
        let mut vars = self.ws.vars_for(&request.folder);
        let _ = self
            .ws
            .scripts(&request.folder)
            .before(&request.pre_script, &mut vars);
        self.ws.missing_for(request, &vars)
    }
    pub fn production(&self) -> bool {
        self.ws
            .environments
            .get(self.ws.selected)
            .is_some_and(|env| {
                env.name.split(|c: char| !c.is_alphanumeric()).any(|word| {
                    word.eq_ignore_ascii_case("prod") || word.eq_ignore_ascii_case("production")
                })
            })
    }

    pub fn confirm_production(&mut self) {
        let action = self.dialog;
        let download = self.pending_download.take();
        self.dismiss();
        match action {
            Dialog::ProductionSend => self.transmit(download, true),
            Dialog::ProductionSchema => crate::schema::fetch(self, true),
            Dialog::ProductionRun(_) => crate::runner::run_confirmed(self),
            _ => (),
        }
    }

    pub fn download(&mut self) {
        if self.config().is_some() || self.tab().grpc.is_some() || self.tab().running.is_some() {
            return self.notify("Select an idle request before downloading.");
        }
        let Some(path) = crate::transfer::pick(self, Some("response.bin")) else {
            return;
        };
        self.transmit(Some(path), false);
    }
    pub fn send(&mut self) {
        if self.grpc_active() {
            return crate::protocols::grpc::submit(self);
        }
        self.transmit(None, false);
    }
    fn transmit(&mut self, path: Option<std::path::PathBuf>, confirmed: bool) {
        if self.tab().request.protocol.is_some() {
            return self.notify("Select an HTTP request first.");
        }
        // A retry supersedes input validation, not unrelated notices (e.g. Undo).
        if matches!(self.notice.as_str(), INVALID_GRAPHQL | MISSING_VARS) {
            self.notice.clear();
        }
        if let Some(run) = self.tab_mut().running.take() {
            if let Some(cancel) = run.cancel {
                cancel.cancel()
            };
            self.tab_mut().error = "Request cancelled.".into();
            if let Some(history) = run.history {
                self.record(history, run.draft, "Cancelled", 0, 0);
            }
            return;
        }
        let target = self.tab().request.clone();
        if !self.allow_team_send(&[&target]) {
            return;
        }
        let tab = self.tab();
        if !crate::editor::valid_graphql(tab) {
            return self.notify(INVALID_GRAPHQL);
        }
        let mut r = self.tab().request.clone();
        self.ws.resolve_auth(&mut r);
        r.url = r.url.trim().to_string();
        if r.url.starts_with("curl ") {
            self.import_text(r.url);
            return;
        }
        if r.url.is_empty() {
            self.tab_mut().url_required = true;
            self.focus_url();
            return;
        }
        let mut vars = self.ws.vars_for(&r.folder);
        let scripts = self.ws.scripts(&r.folder);
        if let Err(e) = scripts.before(&r.pre_script, &mut vars) {
            self.tab_mut().test_error = e.clone();
            return self.notify(&e);
        }
        if !r.missing(&vars).is_empty() {
            // The editor already shows which variables are missing; only
            // speak up when the response is expanded over it.
            if self.tab().pane == Pane::Response {
                self.notify(MISSING_VARS);
            }
            return;
        }
        if !confirmed && self.production() && mutating(&r.method) {
            self.show(Dialog::ProductionSend);
            self.pending_download = path;
            return;
        }
        if self.sink.is_none() {
            return;
        }
        if self.network.is_none() {
            match transport::Client::new() {
                Ok(c) => self.network = Some(c),
                Err(e) => {
                    self.tab_mut().error = e;
                    return;
                }
            }
        }
        self.sequence += 1;
        let num = self.sequence;
        let id = self.tab().id;
        let sent_as = format!(
            "{} · {}",
            r.method, self.ws.environments[self.ws.selected].name
        );
        let history = History {
            time: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            request_id: if r.revision > 0 {
                r.id.clone()
            } else {
                String::new()
            },
            revision: if self.tab().dirty { 0 } else { r.revision },
            method: r.method.clone(),
            ..Default::default()
        };
        let binding = crate::oauth::Binding::resolve(self, &r);
        let download = path.is_some();
        let pending = PendingHttp {
            request: r,
            path,
            timeout: self.ws.timeout,
            credential: binding.as_ref().map(|b| b.name.clone()),
        };
        if binding.is_some() {
            vars = self.ws.vars_for(&pending.request.folder);
        }
        let format = crate::viewer::MODES
            .into_iter()
            .find(|m| m.label(false) == self.ws.preferences.response_format)
            .unwrap_or_default();
        let tab = self.tab_mut();
        tab.test_results.clear();
        tab.test_error.clear();
        tab.sent_as = sent_as;
        tab.error.clear();
        tab.response = None;
        tab.media = None;
        tab.find = false;
        tab.search.clear();
        tab.headers = false;
        tab.raw = false;
        tab.pane = Pane::Split;
        tab.page = 0;
        tab.viewer = Default::default();
        tab.viewer.mode = format;
        tab.running = Some(Run {
            started: Instant::now(),
            download,
            variables: vars,
            draft: tab.request.clone(),
            number: num,
            cancel: None,
            pending: Some(pending),
            scripts,
            history: Some(history),
        });
        if let Some(binding) = binding {
            crate::oauth::ensure(self, binding, crate::oauth::Waiter::Tab(id, num));
        } else {
            self.dispatch(id, num, Ok(String::new()));
        }
    }
    pub(crate) fn waiting(&self, id: u64, num: u64) -> bool {
        self.tabs.iter().any(|t| {
            t.id == id
                && t.running
                    .as_ref()
                    .is_some_and(|run| run.number == num && run.pending.is_some())
        })
    }
    pub(crate) fn dispatch(&mut self, id: u64, num: u64, access: Result<String, String>) {
        let access = match access {
            Ok(v) => v,
            Err(e) => return self.completed(id, num, Err(e)),
        };
        let Some(run) = self
            .tabs
            .iter_mut()
            .find(|t| t.id == id)
            .and_then(|t| t.running.as_mut())
            .filter(|r| r.number == num)
        else {
            return;
        };
        let Some(PendingHttp {
            request: r,
            path,
            timeout,
            credential,
        }) = run.pending.take()
        else {
            return;
        };
        let mut vars = std::mem::take(&mut run.variables);
        if let Some(name) = credential {
            vars.insert(name, access);
            if let Err(e) = run.scripts.before(&r.pre_script, &mut vars) {
                return self.completed(id, num, Err(e));
            }
        }
        if !r.post_script.is_empty() || !run.scripts.post.is_empty() {
            run.variables = vars.clone();
        }
        let sink = self.sink.clone().unwrap();
        let client = self.network.as_ref().unwrap();
        let progress = sink.clone();
        let events = move |messages| {
            progress.post(Update::Events(
                id,
                num,
                crate::viewer::Events::batch(messages),
            ));
        };
        let complete = move |result: Result<transport::Response, String>| {
            let media = result.as_ref().ok().and_then(crate::viewer::Media::prepare);
            sink.post(Update::Network(id, num, Box::new(result), media))
        };
        let limit = usize::from(self.ws.preferences.preview_mib.clamp(1, 10)) * 1024 * 1024;
        run.cancel = Some(
            client
                .with_preview_limit(limit)
                .send_with_events(r, vars, timeout, path, events, complete),
        );
    }
    fn completed(&mut self, id: u64, num: u64, result: Result<transport::Response, String>) {
        let Some(t) = self
            .tabs
            .iter_mut()
            .find(|t| t.id == id && t.running.as_ref().is_some_and(|r| r.number == num))
        else {
            return;
        };
        let mut run = t.running.take().unwrap();
        let (status, elapsed, bytes) = match result {
            Ok(resp) => {
                let meta = (resp.status.to_string(), resp.elapsed_ms, resp.bytes);
                if !run.draft.post_script.is_empty() || !run.scripts.post.is_empty() {
                    match run.scripts.after(
                        &run.draft.post_script,
                        resp.status,
                        resp.elapsed_ms,
                        (!resp.binary && !resp.truncated).then_some(resp.raw.as_str()),
                        &mut run.variables,
                    ) {
                        Ok(passed) => t.test_results = passed,
                        Err(message) => t.test_error = message,
                    }
                }
                t.response = Some(resp);
                meta
            }
            Err(err) => {
                let class = if err.contains("timed out") {
                    "Timeout"
                } else {
                    "Error"
                };
                t.error = err;
                (class.into(), 0, 0)
            }
        };
        if run.download && t.response.is_some() {
            self.notify("Full response downloaded.");
        }
        if let Some(history) = run.history {
            self.record(history, run.draft, &status, elapsed, bytes);
        }
    }
    fn record(&mut self, mut h: History, draft: Request, status: &str, ms: u64, bytes: usize) {
        let stamp = chrono::Local::now().format("%H:%M:%S");
        self.console.insert(
            0,
            format!(
                "{stamp}    {:<10}  {:<12}  {ms:>6} ms    {bytes} B",
                h.method, status
            ),
        );
        self.console.truncate(200);
        if !self.ws.remember {
            return;
        }
        h.status = status.into();
        h.elapsed_ms = ms;
        h.bytes = bytes;
        self.recent.insert(0, draft);
        self.recent.truncate(30);
        self.ws.history.insert(0, h);
        self.ws.history.truncate(500);
        self.persist();
    }
}

const INVALID_GRAPHQL: &str = "GraphQL variables must be a JSON object.";
const MISSING_VARS: &str = "Set missing variables before sending.";

pub(crate) fn display_name(request: &Request) -> String {
    let name = request.name.trim();
    if request.revision == 0
        && (name.is_empty() || name == "Untitled")
        && !request.url.contains(char::is_whitespace)
        && let Some(title) = suggested_name(&request.url)
    {
        return title;
    }
    if name.is_empty() {
        "Untitled".into()
    } else {
        name.into()
    }
}

/// The last literal path segment of a URL, as a readable request name:
/// `{{base_url}}/users?limit=2` → "Users". Template and `:param` segments
/// are skipped; the host is never used.
pub(crate) fn suggested_name(url: &str) -> Option<String> {
    let path = url.trim().split(['?', '#']).next()?;
    let path = path.split_once("://").map_or(path, |(_, rest)| rest);
    let last = path
        .split('/')
        .skip(1)
        .filter(|s| !s.is_empty() && !s.starts_with("{{") && !s.starts_with(':'))
        .last()?;
    let mut chars = last.chars();
    let first = chars.next()?;
    Some(first.to_uppercase().chain(chars).collect())
}

fn inside(path: &str, root: &str) -> bool {
    path == root
        || path
            .strip_prefix(root)
            .is_some_and(|tail| tail.starts_with('/'))
}
fn folder_path(text: &str) -> Option<String> {
    let parts: Vec<_> = text.trim_matches('/').split('/').map(str::trim).collect();
    (parts.len() <= 32
        && parts
            .iter()
            .all(|p| !p.is_empty() && *p != "." && *p != ".." && !p.contains(char::is_control)))
    .then(|| parts.join("/"))
}
impl State {
    pub(crate) fn record_example(&self, action: &'static str) {
        if let Some(worker) = &self.worker {
            worker.example(action);
        }
    }
    pub fn delete_sidebar_example(&mut self, path: std::path::PathBuf) {
        if self
            .worker
            .as_ref()
            .is_some_and(|w| w.delete_example(path.clone()))
        {
            crate::responses::delete_queued(self, path);
            self.dismiss();
        } else {
            self.notify("Example storage unavailable.");
        }
    }

    pub fn dismiss(&mut self) {
        self.team.dismiss();
        if self.dialog == Dialog::Schema {
            self.tab_mut().schema.cancel();
            self.focus = Some("graphql-query");
        }
        let restore_query = self.dialog == Dialog::Schema;
        self.versions = Default::default();
        self.bulk = Default::default();
        if self.dialog == Dialog::OAuth {
            crate::oauth::dismiss(&mut self.oauth);
        }
        self.options = Default::default();
        self.include_examples = false;
        self.command_index = 0;
        self.dialog = Dialog::None;
        self.tree_menu = None;
        self.tree_point = None;
        self.rename = None;
        crate::responses::reset(&mut self.responses);
        self.check = false;
        self.target.clear();
        self.input.clear();
        self.detail.clear();
        self.preview = None;
        self.envs.clear();
        self.env_problem = None;
        self.delete_env = false;
        self.fields.clear();
        if restore_query {
            let tab = &self.tabs[self.active];
            self.fields.restore_caret(
                tab.id,
                "graphql-query",
                &tab.graphql_query,
                tab.schema.cursor,
            );
        }
        self.after_save = Dialog::None;
        self.save_prompt = None;
        self.pending_download = None;
        self.notice.clear();
    }
    pub(crate) fn show(&mut self, dialog: Dialog) {
        self.dismiss();
        self.dialog = dialog;
    }
    pub fn settings(&mut self) {
        self.show(Dialog::Settings);
        self.preferences = self.ws.preferences.clone();
        self.settings_page = if self.updater.needs_attention() {
            crate::settings::Page::Updates
        } else {
            crate::settings::Page::General
        };
        self.input = self.ws.timeout.to_string();
        self.check = self.ws.remember;
    }
    pub fn run_collection(&mut self) {
        let path = self
            .config()
            .map(|c| c.path.clone())
            .unwrap_or_else(|| self.tab().request.folder.clone());
        crate::runner::open(self, &path)
    }
    pub fn toggle_timings(&mut self) {
        if self.runner_view || self.config().is_some() || self.tab().response.is_none() {
            return self.notify("Send an HTTP request first to inspect timings.");
        }
        let t = self.tab_mut();
        if t.pane == Pane::Request {
            t.pane = Pane::Split;
        }
        t.inspector = !t.inspector;
    }
    pub fn find_response(&mut self, tx: &mut Tx) {
        if self.runner_view || self.config().is_some() || self.tab().response.is_none() {
            return self.notify("Send an HTTP request first to search the response.");
        }
        let t = self.tab_mut();
        if t.pane == Pane::Request {
            t.pane = Pane::Split;
        }
        t.inspector = false;
        t.find = true;
        tx.focus("viewer-find", true);
    }
    pub fn commands(&mut self) {
        self.show(Dialog::Commands);
    }
    pub(crate) fn offers_command(&self, action: &str) -> bool {
        match action {
            "Run collection" => self.runner_view && !self.runner.running,
            "Cancel run" => self.runner_view && self.runner.running,
            "Save"
            | "Send or cancel"
            | "Find response"
            | "Request settings"
            | "OAuth 2.0"
            | "Bulk edit"
            | "Export"
            | "Send and download"
            | "Request versions"
            | "Move request to Trash"
            | "GraphQL schema"
            | "Response timings" => !self.runner_view,
            _ => true,
        }
    }
    pub fn command(&mut self, action: &str, tx: &mut Tx) {
        self.dismiss();
        if !self.offers_command(action) {
            return self.notify("Choose an action for the current tab.");
        }
        if self.grpc_active()
            && matches!(
                action,
                "Request settings"
                    | "Bulk edit"
                    | "OAuth 2.0"
                    | "Export"
                    | "Find response"
                    | "Send and download"
            )
        {
            return self.notify("Select an HTTP request to use this command.");
        }
        match action {
            "Run collection" => crate::runner::start_run(self),
            "Cancel run" => crate::runner::cancel(self),
            "Request versions" => self.show_versions(&self.tab().request.id.clone()),
            "Trash" => self.show(Dialog::Trash),
            "Move request to Trash" => {
                if self.config().is_some() || self.runner_view || self.tab().request.revision == 0 {
                    return self.notify("Select a saved request first.");
                }
                self.manage(&self.tab().request.id.clone());
                if self.dialog == Dialog::Manage {
                    self.ask_delete();
                }
            }
            "Recover drafts" => {
                if self.recoveries.is_empty() {
                    self.notify("No recovery drafts in this workspace.");
                } else {
                    self.show(Dialog::Recovery);
                }
            }
            "New request" => self.new_tab(),
            "Open local example" => self.local_example(),
            "New GraphQL request" => crate::editor::new_graphql(self),
            "Undo move" | "Undo organization change" => crate::organize::undo(self),
            "Select requests" => {
                self.show_history(false);
                crate::organize::toggle(self);
            }
            "Send and download" => self.download(),
            "New collection" => self.folder(""),
            "New workspace" => self.new_workspace(),
            "New shared collection" => self.open_create_collection_dialog(None),
            "Collection access" => self.open_access_for_active(),
            "Change server password" => self.change_server_password(),
            "Connect server" | "Add workspace" => self.add_workspace(),
            "Connections" => self.show_connections(),
            "Change history" => self.show_changes(),
            "Appearance: System" => self.set_appearance(crate::appearance::Appearance::System, tx),
            "Appearance: Light" => self.set_appearance(crate::appearance::Appearance::Light, tx),
            "Appearance: Dark" => self.set_appearance(crate::appearance::Appearance::Dark, tx),
            "Reopen closed request" => self.reopen(),
            "OAuth 2.0" if self.config().is_none() => crate::oauth::open(self),
            "Bulk edit" if self.config().is_none() => crate::bulk::open(self),
            "Request settings" if self.config().is_none() => self.request_options(),
            "Collection runner" => self.run_collection(),
            "Protocols" | "New gRPC request" => crate::protocols::open(self),
            "New WebSocket request" => crate::protocols::open_socket(self),
            "Console" => self.show(Dialog::Console),
            "Export" if self.config().is_some() => {
                self.export_collection(&self.config().unwrap().path.clone())
            }
            "Save" => self.save(),
            "Saved examples" => crate::responses::browse(self),
            "Send or cancel" | "Find response" | "Request settings" | "OAuth 2.0" | "Bulk edit"
                if self.config().is_some() =>
            {
                self.notify("Select a request tab first.")
            }
            "Send or cancel" => self.send(),
            "Import" => self.import(),
            "Export" => self.export(),
            "Export Postman environment" => self.export_environment(),
            "Environments" => self.environments(),
            "History" => self.show_history(true),
            "Settings" => self.settings(),
            "Toggle sidebar" => self.toggle_sidebar(),
            "Find response" => self.find_response(tx),
            "Response timings" => self.toggle_timings(),
            "GraphQL schema"
                if !self.runner_view && self.config().is_none() && self.tab().graphql =>
            {
                crate::schema::open(self)
            }
            "GraphQL schema" => self.notify("Choose Body → GraphQL on an HTTP request first."),
            _ => (),
        }
    }
    pub fn environments(&mut self) {
        self.show(Dialog::Environments);
        self.envs = self.ws.environments.clone();
        self.env_index = self.ws.selected;
    }
    pub fn commit_environments(&mut self) {
        let tab = self.tabs.get(self.active).map(|t| t.id);
        let mut names = HashSet::new();
        let before: std::collections::HashMap<_, _> = self
            .ws
            .environments
            .iter()
            .flat_map(|e| &e.variables)
            .map(|v| (v.id.as_str(), v.value.as_str()))
            .collect();
        for (index, e) in self.envs.iter_mut().enumerate() {
            e.name = e.name.trim().to_owned();
            if e.name.is_empty() || !names.insert(e.name.to_lowercase()) {
                let key = format!("env{index}-name");
                if let Some(tab) = tab {
                    self.fields.select_name(tab, &key, &e.name);
                }
                self.env_problem = Some((index, key));
                return self.notify("Use a unique name for each environment.");
            }
            e.variables
                .retain(|v| !v.name.trim().is_empty() || !v.value.is_empty());
            let mut keys = HashSet::new();
            for (row, var) in e.variables.iter_mut().enumerate() {
                var.name = var.name.trim().to_owned();
                if var.name.is_empty()
                    || var.name.contains(['{', '}'])
                    || !keys.insert(var.name.clone())
                {
                    let key = crate::environments::variable_name_key(index, row, var);
                    if let Some(tab) = tab {
                        self.fields.select_name(tab, &key, &var.name);
                    }
                    self.env_problem = Some((index, key));
                    return self.notify("Each variable needs a unique name without braces.");
                }
                if var.id.is_empty()
                    || var.secret
                        && before
                            .get(var.id.as_str())
                            .is_some_and(|&value| value != var.value)
                {
                    var.id = model::id();
                }
            }
        }
        if let Some(worker) = &self.worker {
            worker.secrets(&self.ws.environments, &self.envs, &self.oauth_accounts)
        } else {
            self.session_only = true
        }
        if !self.oauth_accounts.is_empty() {
            let retained: HashSet<_> = self
                .envs
                .iter()
                .flat_map(|e| &e.variables)
                .filter(|v| v.secret)
                .map(|v| v.id.as_str())
                .collect();
            self.oauth_accounts
                .retain(|id, _| retained.contains(id.as_str()));
        }
        self.ws.environments = std::mem::take(&mut self.envs);
        self.ws.selected = self.env_index;
        crate::oauth::invalidate_replaced_session(self);
        self.dismiss();
        self.persist();
        if self.session_only {
            self.notify("Keyring unavailable. Secrets will be lost on exit.")
        }
    }
    pub fn save(&mut self) {
        self.prepare_save(None);
    }
    fn prepare_save(&mut self, pending: Option<(Dialog, &mut Tx)>) {
        if self.config().is_some() {
            self.save_config();
            return;
        }
        if self.is_viewer() {
            self.notify(
                "Viewer access is read-only. You can still edit locally and send requests.",
            );
            return;
        }
        let request = self.tab().draft();
        let unsafe_fields = request.unsafe_fields();
        if self.grpc_active() && !unsafe_fields.is_empty() {
            let message = unsafe_fields.join(". ");
            self.dismiss();
            return self.notify(&message);
        }
        if !crate::editor::valid_graphql(self.tab()) {
            self.dismiss();
            return self.notify("Fix GraphQL variables before saving.");
        }
        if self.tab().outdated {
            let deleted = !self
                .ws
                .requests
                .iter()
                .any(|r| r.id == self.tab().request.id);
            let after_save = pending.as_ref().map_or(Dialog::None, |(action, _)| *action);
            self.show(Dialog::OutdatedSave(deleted));
            self.save_prompt = Some(SavePrompt::BeforeForm { after_save });
            return;
        }
        self.open_save_dialog(pending);
    }
    fn open_save_dialog(&mut self, pending: Option<(Dialog, &mut Tx)>) {
        let request = self.tab().draft();
        let unsafe_fields = request.unsafe_fields();
        self.show(Dialog::Save);
        self.input = display_name(&request);
        self.detail = self.tab().request.folder.clone();
        let tx = pending.map(|(action, tx)| {
            self.after_save = action;
            tx
        });
        if self.ws.requests.iter().any(|r| r.id == request.id)
            && unsafe_fields.is_empty()
            && !self.input.trim().is_empty()
            && folder_path(&self.detail).is_some()
        {
            self.save_request(tx);
        }
    }
    pub fn save_before_close(&mut self, tx: &mut Tx) {
        let action = self.dialog;
        if let Some(i) = self.active_config {
            self.dismiss();
            if self.save_config() {
                if action == Dialog::Close {
                    self.close_config(i);
                } else if self.can_quit() {
                    tx.quit()
                }
            }
            return;
        }
        self.prepare_save(Some((action, tx)));
    }
    pub fn manage(&mut self, id: &str) {
        if let Some(r) = self.ws.requests.iter().find(|r| r.id == id).cloned() {
            self.show(Dialog::Manage);
            self.target = id.into();
            self.input = r.name;
            self.detail = r.folder;
        }
    }
    fn save_request(&mut self, tx: Option<&mut Tx>) {
        if !self.can_change_team() {
            return;
        }
        if self.dialog == Dialog::Save && matches!(self.save_prompt, Some(SavePrompt::ResumeForm)) {
            let deleted = !self
                .ws
                .requests
                .iter()
                .any(|r| r.id == self.tab().request.id);
            self.dialog = Dialog::OutdatedSave(deleted);
            return;
        }
        let Some(folder) = folder_path(&self.detail) else {
            return self.notify("Enter a collection or nested folder path.");
        };
        let name = self.input.trim().to_owned();
        if name.is_empty() {
            return self.notify("Enter a request name.");
        }
        let manage = self.dialog == Dialog::Manage;
        let mut r = if manage {
            let Some(saved) = self.ws.requests.iter().find(|r| r.id == self.target) else {
                return;
            };
            saved.clone()
        } else {
            self.tab().draft()
        };
        if r.protocol.is_some() && !r.unsafe_fields().is_empty() {
            return self.notify(&r.unsafe_fields().join(". "));
        }
        let omit = !r.unsafe_fields().is_empty();
        if omit && !self.check {
            return self.notify("Replace credentials with variables or choose to omit them.");
        }
        if omit {
            r.omit_unsafe();
        }
        if !r.unsafe_fields().is_empty() {
            return self.notify("Remove literal credentials before saving.");
        }
        if self.worker.is_none() {
            return self.retry_storage();
        }
        r.discard_inactive();
        r.name = name;
        r.folder = folder;
        if let Err(e) = model::sharing::check_draft(&self.ws, &r) {
            return self.notify(&e);
        }
        r.revision += 1;
        // Validate and enqueue the exact candidate we install, including new folder IDs.
        let mut candidate = self.is_linked().then(|| self.ws.clone());
        let next = candidate.as_mut().unwrap_or(&mut self.ws);
        let previous = if let Some(saved) = next.requests.iter_mut().find(|old| old.id == r.id) {
            Some(std::mem::replace(saved, r.clone()))
        } else {
            next.requests.push(r.clone());
            None
        };
        if let Some(mut next) = candidate {
            next.reconcile_trash();
            let id = self.workspace_id().to_owned();
            if let Err(error) = self.team.stage(&id, &mut next) {
                return self.notify(&error);
            }
            self.ws = next;
        } else {
            self.add_folder(&r.folder);
        }
        let changed_metadata = manage
            && previous
                .as_ref()
                .is_some_and(|old| self.selection.remember_metadata(old, &r.name, &r.folder));
        self.reveal(&r.folder);
        for t in self.tabs.iter_mut().filter(|t| t.request.id == r.id) {
            t.request.name.clone_from(&r.name);
            t.request.folder.clone_from(&r.folder);
            t.request.revision = r.revision;
            if !manage {
                t.dirty = omit;
                t.outdated = false;
                t.request.protocol.clone_from(&r.protocol);
            }
        }
        let action = self.after_save;
        self.dismiss();
        self.write_snapshot((!manage).then_some(r.id));
        if omit {
            return self.notify("Saved without credentials. The open draft still contains them.");
        }
        match action {
            Dialog::Close => {
                self.remove_tab(self.active);
                self.continue_closing();
            }
            Dialog::Quit => {
                if let Some(tx) = tx
                    && self.can_quit()
                {
                    tx.quit()
                }
            }
            _ if changed_metadata => {
                self.notify_undo("Request updated. Inherited settings follow the destination.")
            }
            _ => self.notify("Saved."),
        }
    }
    pub fn folder(&mut self, path: &str) {
        self.show(Dialog::Folder);
        self.input = path.into();
        self.target = path.into();
    }
    pub(crate) fn add_folder(&mut self, path: &str) {
        let mut prefix = String::new();
        for part in path.split('/').filter(|p| !p.is_empty()) {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            self.ws
                .folder_ids
                .entry(prefix.clone())
                .or_insert_with(model::id);
            if !self.ws.folders.contains(&prefix) {
                self.ws.folders.push(prefix.clone());
            }
        }
    }
    pub fn edit_folder_auth(&mut self, path: &str) {
        self.open_config(path);
        self.config_mut().section = crate::config::Section::Authorization;
    }
    pub fn new_request_in(&mut self, parent: &str) {
        self.push(
            Request {
                folder: parent.into(),
                auth: Auth::Inherit,
                ..self.ws.preferences.new_request()
            },
            false,
        );
        self.reveal(parent);
        self.focus = Some("url");
        self.fields.clear();
    }
    pub(crate) fn reveal(&mut self, path: &str) {
        self.collapsed.retain(|p| !inside(path, p));
    }
    pub fn begin_rename(&mut self, item: TreeItem, creating: bool) {
        let name = match &item {
            TreeItem::Folder(path) if creating => {
                self.filter.clear();
                self.reveal(path);
                let mut name = "New folder".to_owned();
                let mut n = 2;
                while self.folder_exists(&format!("{path}/{name}")) {
                    name = format!("New folder {n}");
                    n += 1;
                }
                name
            }
            TreeItem::Folder(path) => path.rsplit('/').next().unwrap().to_owned(),
            TreeItem::Request(id) => {
                let Some(r) = self.ws.requests.iter().find(|r| &r.id == id) else {
                    return;
                };
                r.name.clone()
            }
        };
        self.rename = Some(Rename {
            in_title: false,
            item,
            name,
            creating,
        });
        self.focus = Some("tree-rename");
    }
    pub fn rename_title(&mut self) {
        let request = &self.tab().request;
        self.rename = Some(Rename {
            in_title: true,
            item: TreeItem::Request(request.id.clone()),
            name: display_name(request),
            creating: false,
        });
        self.focus = Some("tree-rename");
    }
    pub fn finish_rename(&mut self) {
        if !self.can_change_team() {
            return;
        }
        let Some(edit) = self.rename.as_ref() else {
            return;
        };
        let creating = edit.creating;
        let name = edit.name.trim().to_owned();
        let item = edit.item.clone();
        self.notice.clear();
        if name.is_empty() || name.contains(char::is_control) {
            self.focus = Some("tree-rename");
            return self.notify("Enter a name.");
        }
        match item {
            TreeItem::Request(id) => {
                self.rename = None;
                let Some(r) = self.ws.requests.iter_mut().find(|r| r.id == id) else {
                    if let Some(tab) = self
                        .tabs
                        .iter_mut()
                        .find(|t| t.request.id == id && t.request.revision == 0)
                        && tab.request.name != name
                    {
                        tab.request.name = name;
                        tab.dirty = true;
                    }
                    return;
                };
                if name == r.name {
                    return;
                }
                self.selection.remember_metadata(r, &name, &r.folder);
                r.name = name;
                r.revision += 1;
                for tab in self.tabs.iter_mut().filter(|t| t.request.id == id) {
                    tab.request.name.clone_from(&r.name);
                    tab.request.revision = r.revision;
                }
                self.notify_undo("Request renamed.");
            }
            TreeItem::Folder(old) => {
                if name.contains('/') || matches!(name.as_str(), "." | "..") {
                    self.focus = Some("tree-rename");
                    return self.notify("Choose a folder name without slashes or path segments.");
                }
                let parent = if creating {
                    old.as_str()
                } else {
                    old.rsplit_once('/').map_or("", |(p, _)| p)
                };
                let path = if parent.is_empty() {
                    name
                } else {
                    format!("{parent}/{name}")
                };
                if !self.change_folder(if creating { "" } else { &old }, &path) {
                    self.focus = Some("tree-rename");
                    return;
                }
                self.rename = None;
                if !creating && old != path {
                    self.notify_undo("Folder renamed.");
                }
            }
        }
        self.persist();
    }
    fn folder_exists(&self, path: &str) -> bool {
        self.ws.folders.iter().any(|p| inside(p, path))
            || self.ws.requests.iter().any(|r| inside(&r.folder, path))
    }
    fn store_folder(&mut self) {
        if !self.can_change_team() {
            return;
        }
        let Some(path) = folder_path(&self.input) else {
            return self.notify("Enter a collection or nested folder path.");
        };
        let old = self.target.clone();
        if self.change_folder(&old, &path) {
            self.dismiss();
            if old.is_empty() {
                self.open_config(&path);
            } else if path != old {
                self.notify_undo("Folder updated. Inherited settings follow the destination.");
            }
            self.persist();
        }
    }
    pub(crate) fn change_folder(&mut self, old: &str, path: &str) -> bool {
        if !self.can_change_team() {
            return false;
        }
        if path == old {
            return true;
        }
        if path.contains('/')
            && (self
                .ws
                .folder_details
                .get(old)
                .is_some_and(|d| !d.variables.is_empty() || !d.scripts.is_empty())
                || self.configs.iter().any(|c| {
                    c.path == old
                        && (!c.details.variables.is_empty() || !c.details.scripts.is_empty())
                }))
        {
            self.notify("Remove collection variables and scripts before moving into a folder.");
            return false;
        }
        if self.folder_exists(path) || (!old.is_empty() && inside(path, old)) {
            self.notify("Choose a different folder path.");
            return false;
        }
        let too_deep = |p: &str| {
            inside(p, old) && path.matches('/').count() + p[old.len()..].matches('/').count() >= 32
        };
        if folder_path(path).is_none()
            || (!old.is_empty()
                && (self.ws.folders.iter().any(|p| too_deep(p))
                    || self.ws.requests.iter().any(|r| too_deep(&r.folder))))
        {
            self.notify("Use a valid path with at most 32 levels.");
            return false;
        }
        if !old.is_empty() {
            let id = self
                .ws
                .folder_ids
                .entry(old.to_owned())
                .or_insert_with(model::id);
            self.selection.remember_folder(old, path, id);
            let rename = |p: &mut String| {
                if inside(p, old) {
                    p.replace_range(..old.len(), path);
                }
            };
            for p in &mut self.ws.folders {
                rename(p)
            }
            for r in self
                .ws
                .requests
                .iter_mut()
                .chain(self.tabs.iter_mut().map(|t| &mut t.request))
            {
                rename(&mut r.folder);
            }
            for c in &mut self.configs {
                if c.path == old && c.name == old.rsplit('/').next().unwrap() {
                    c.name = path.rsplit('/').next().unwrap().to_owned();
                }
                rename(&mut c.path);
                if c.path.contains('/') && c.section == crate::config::Section::Variables {
                    c.section = crate::config::Section::Overview;
                }
            }
            self.ws.folder_ids = std::mem::take(&mut self.ws.folder_ids)
                .into_iter()
                .map(|(mut p, id)| {
                    rename(&mut p);
                    (p, id)
                })
                .collect();
            self.ws.folder_details = std::mem::take(&mut self.ws.folder_details)
                .into_iter()
                .map(|(mut p, d)| {
                    rename(&mut p);
                    (p, d)
                })
                .collect();
            self.ws.folder_auth = std::mem::take(&mut self.ws.folder_auth)
                .into_iter()
                .map(|(mut p, auth)| {
                    rename(&mut p);
                    (p, auth)
                })
                .collect();
            self.collapsed = self
                .collapsed
                .drain()
                .map(|mut p| {
                    rename(&mut p);
                    p
                })
                .collect();
        }
        self.add_folder(path);
        if let Some((parent, _)) = path.rsplit_once('/') {
            self.reveal(parent);
        }
        true
    }
    pub fn duplicate(&mut self, item: &TreeItem) {
        if !self.can_change_team() {
            return;
        }
        if self.team_duplicate_blocked(item) {
            return self.notify("Review the team changes before duplicating.");
        }
        let has_edits = self.tabs.iter().any(|t| {
            t.edited()
                && match item {
                    TreeItem::Folder(path) => inside(&t.request.folder, path),
                    TreeItem::Request(id) => &t.request.id == id,
                }
        });
        let has_edits = has_edits
            || matches!(item, TreeItem::Folder(path) if self.configs.iter().any(|c| inside(&c.path, path) && c.dirty(&self.ws)));
        let unique = |base: &str, taken: &dyn Fn(&str) -> bool| {
            let mut name = format!("{base} copy");
            let mut i = 2;
            while taken(&name) {
                name = format!("{base} copy {i}");
                i += 1;
            }
            name
        };
        let copy = |r: &Request| Request {
            id: model::id(),
            revision: 1,
            ..r.clone()
        };
        match item {
            TreeItem::Request(id) => {
                let Some(r) = self.ws.requests.iter().find(|r| &r.id == id) else {
                    return;
                };
                let mut new = copy(r);
                new.name = unique(&r.name, &|name| {
                    self.ws
                        .requests
                        .iter()
                        .any(|other| other.folder == r.folder && other.name == name)
                });
                self.ws.requests.push(new.clone());
                self.push(new, false);
            }
            TreeItem::Folder(old) => {
                let path = unique(old, &|path| self.folder_exists(path));
                let remap = |p: &str| format!("{path}{}", &p[old.len()..]);
                let folders: Vec<_> = self
                    .ws
                    .folders
                    .iter()
                    .filter(|p| inside(p, old))
                    .map(|p| remap(p))
                    .collect();
                let auth: Vec<_> = self
                    .ws
                    .folder_auth
                    .iter()
                    .filter(|(p, _)| inside(p, old))
                    .map(|(p, a)| (remap(p), a.clone()))
                    .collect();
                let requests: Vec<_> = self
                    .ws
                    .requests
                    .iter()
                    .filter(|r| inside(&r.folder, old))
                    .map(|r| {
                        let mut new = copy(r);
                        new.folder = remap(&r.folder);
                        new
                    })
                    .collect();
                for folder in folders {
                    self.add_folder(&folder);
                }
                self.add_folder(&path);
                let details: Vec<_> = self
                    .ws
                    .folder_details
                    .iter()
                    .filter(|(p, _)| inside(p, old))
                    .map(|(p, d)| (remap(p), d.clone()))
                    .collect();
                self.ws.folder_details.extend(details);
                self.ws.folder_auth.extend(auth);
                self.ws.requests.extend(requests);
                self.collapsed.insert(path);
            }
        }
        if has_edits {
            self.notify("Duplicated saved content. Unsaved edits remain in the original tabs.");
        }
        self.persist()
    }
    pub fn ask_delete(&mut self) {
        self.delete_folder = self.dialog == Dialog::Folder;
        if self.delete_folder
            && self
                .configs
                .iter()
                .any(|c| inside(&c.path, &self.target) && c.dirty(&self.ws))
        {
            let path = self.target.clone();
            self.dismiss();
            self.open_config(&path);
            return self
                .notify("Save or discard the open settings in this folder before deleting it.");
        }
        if !self.delete_folder {
            let Some(r) = self.ws.requests.iter().find(|r| r.id == self.target) else {
                return;
            };
            self.detail = r.id.clone();
            self.target = r.name.clone();
        }
        self.dialog = Dialog::Delete;
    }
    fn delete(&mut self) {
        if !self.can_change_team() {
            return;
        }
        let remove = |r: &Request| {
            if self.delete_folder {
                inside(&r.folder, &self.target)
            } else {
                r.id == self.detail
            }
        };
        let ids: HashSet<_> = self
            .ws
            .requests
            .iter()
            .filter(|r| remove(r))
            .map(|r| r.id.clone())
            .collect();
        let flags = self.team_flags();
        let retained_reviews: HashSet<_> = self
            .tabs
            .iter()
            .filter(|tab| {
                let forked = ids.contains(&tab.request.id) && tab.needs_confirmation();
                let moved = self.delete_folder
                    && inside(&tab.request.folder, &self.target)
                    && (tab.needs_confirmation() || tab.request.revision == 0);
                (forked || moved) && flags.request_flagged(&self.ws, &tab.request)
            })
            .map(|tab| tab.id)
            .collect();
        self.move_to_trash(&ids);
        let mut retained_drafts = false;
        if self.delete_folder {
            let parent = self.target.rsplit_once('/').map_or("", |(p, _)| p);
            for tab in &mut self.tabs {
                if inside(&tab.request.folder, &self.target)
                    && (tab.needs_confirmation() || tab.request.revision == 0)
                {
                    retained_drafts = true;
                    if let Some(grpc) = &mut tab.grpc {
                        grpc.detach_auth();
                        tab.dirty = true;
                        tab.request.folder = parent.to_owned();
                        continue;
                    }
                    // Freeze references, never expanded secrets, before removing the source.
                    self.ws.resolve_auth(&mut tab.request);
                    tab.request.folder = parent.to_owned();
                    tab.dirty = true;
                }
            }
            let selected = self.config().map(|c| c.path.clone());
            self.configs.retain(|c| !inside(&c.path, &self.target));
            self.active_config = self
                .configs
                .iter()
                .position(|c| Some(&c.path) == selected.as_ref());
            self.ws
                .folder_details
                .retain(|p, _| !inside(p, &self.target));
            self.ws
                .folder_ids
                .retain(|path, _| !inside(path, &self.target));
            self.ws.folders.retain(|path| !inside(path, &self.target));
            self.ws
                .folder_auth
                .retain(|path, _| !inside(path, &self.target));
            self.collapsed.retain(|path| !inside(path, &self.target));
        }
        self.ws.requests.retain(|r| !ids.contains(&r.id));
        let current = self.tab().id;
        self.tabs.retain_mut(|t| {
            if !ids.contains(&t.request.id) {
                return true;
            }
            if t.needs_confirmation() {
                retained_drafts = true;
                t.dirty = true;
                t.request.revision = 0;
                let to = model::id();
                t.request.id.clone_from(&to);
                return true;
            }
            if let Some(cancel) = t.running.take().and_then(|run| run.cancel) {
                cancel.cancel()
            }
            false
        });
        let carried: Vec<_> = self
            .tabs
            .iter()
            .filter(|tab| retained_reviews.contains(&tab.id))
            .map(|tab| tab.request.id.clone())
            .collect();
        for id in carried {
            self.carry_team_flag(&id);
        }
        if self.tabs.is_empty() {
            self.new_tab()
        } else {
            self.active = self.tabs.iter().position(|t| t.id == current).unwrap_or(0);
        }
        self.dismiss();
        self.persist();
        self.notify_undo(if retained_drafts {
            "Moved to Trash. Kept unsaved drafts open. Review their authorization."
        } else {
            "Moved to Trash."
        });
    }
    pub fn import(&mut self) {
        self.show(Dialog::Import);
    }
    pub fn import_text(&mut self, text: String) {
        self.show(Dialog::Import);
        self.input = text;
        self.parse_import()
    }
    pub(crate) fn parse_import(&mut self) {
        if self.input.len() > 8 * 1024 * 1024 {
            return self.notify("Paste up to 8 MiB of text.");
        }
        match interchange::parse(&self.input) {
            Ok(mut preview) => {
                // A workspace export can have loose requests alongside its roots.
                // Give them a separate root before resolving names, IDs and auth.
                if self
                    .input
                    .trim_start_matches('\u{feff}')
                    .trim_start()
                    .starts_with('{')
                    && preview.requests.iter().any(|r| r.folder.is_empty())
                {
                    let mut path = "Imported".to_owned();
                    for n in 2.. {
                        if !preview.folder_ids.contains_key(&path) {
                            break;
                        }
                        path = format!("Imported ({n})");
                    }
                    for r in preview.requests.iter_mut().filter(|r| r.folder.is_empty()) {
                        r.folder.clone_from(&path);
                    }
                    preview.folder_ids.insert(path.clone(), model::id());
                    preview.folders.push(path);
                }
                if let Err(reason) = crate::transfer::prepare(&self.ws, &mut preview) {
                    return self.notify(reason);
                }
                // Prepared collections have fresh roots. Only drafts can share a
                // folder with existing requests. Remember the next suffix per name.
                let mut names = HashSet::new();
                if preview.folders.is_empty() && preview.environment.is_none() {
                    names.extend(self.ws.requests.iter().map(|r| (&r.folder, r.name.clone())));
                }
                let mut suffixes = std::collections::HashMap::new();
                for r in &mut preview.requests {
                    if r.folder.trim().is_empty() {
                        r.folder = "Imported".into()
                    }
                    if r.name.trim().is_empty() {
                        r.name = "Imported request".into()
                    }
                    if names.insert((&r.folder, r.name.clone())) {
                        continue;
                    }
                    let original = std::mem::take(&mut r.name);
                    let n = suffixes
                        .entry((&r.folder, original.clone()))
                        .or_insert(2usize);
                    loop {
                        r.name = format!("{original} ({n})");
                        *n += 1;
                        if names.insert((&r.folder, r.name.clone())) {
                            break;
                        }
                    }
                    preview
                        .warnings
                        .push(format!("Duplicate name. Importing as {}", r.name));
                }
                self.import_page = 0;
                self.preview = Some(preview);
                self.dialog = Dialog::Preview;
            }
            Err(e) => self.notify(&e),
        }
    }
    fn finish_import(&mut self) {
        if self.preview.is_none() {
            return;
        }
        if self
            .preview
            .as_ref()
            .is_some_and(|preview| preview.environment.is_some())
        {
            if self.worker.is_none() {
                return self.retry_storage();
            }
            let env = self.preview.take().unwrap().environment.unwrap();
            self.dismiss();
            self.ws.environments.push(env);
            self.persist();
            return self.notify("Environment imported. Select it in the environment menu.");
        }
        if self
            .preview
            .as_ref()
            .is_some_and(|preview| preview.requests.is_empty() && preview.folders.is_empty())
        {
            return;
        }
        let collection = self
            .preview
            .as_ref()
            .is_some_and(|preview| !preview.folders.is_empty());
        if collection && self.is_linked() {
            if !self.can_change_team() {
                return;
            }
            let mut candidate = self.ws.clone();
            if let Some(preview) = self.preview.as_ref() {
                candidate.folder_ids.extend(preview.folder_ids.clone());
                candidate.folder_auth.extend(preview.folder_auth.clone());
                candidate
                    .folder_details
                    .extend(preview.folder_details.clone());
                candidate.folders.extend(preview.folders.clone());
                candidate
                    .requests
                    .extend(preview.requests.iter().cloned().map(|mut r| {
                        r.revision = 1;
                        r
                    }));
            }
            if let Some(mut link) = self.link().cloned()
                && let Err(e) = link.stage(&mut candidate)
            {
                return self.notify(&e);
            }
        }
        if collection && self.worker.is_none() {
            return self.retry_storage();
        }
        if self.preview.as_ref().is_some_and(|preview| {
            preview.requests.iter().any(|r| {
                !r.unsafe_fields().is_empty()
                    || r.folder.split('/').count() > 32
                    || model::sharing::check_draft(&self.ws, r).is_err()
            })
        }) {
            return self.notify("Import blocked. Check credential fields and folder depth.");
        }
        let preview = self.preview.take().unwrap();
        self.dismiss();
        if collection {
            let count = preview.requests.len();
            let first = preview.requests.first().map(|r| r.id.clone());
            let folder = preview.folders.first().cloned();
            self.ws.folder_ids.extend(preview.folder_ids);
            self.ws.folder_auth.extend(preview.folder_auth);
            self.ws.folder_details.extend(preview.folder_details);
            // The parser emits every parent before its children, once each.
            // prepare() reserved these roots against all existing folders.
            self.ws.folders.extend(preview.folders);
            self.ws
                .requests
                .extend(preview.requests.into_iter().map(|mut r| {
                    r.revision = 1;
                    r
                }));
            if let Some(first) = first {
                // Opening a tab only records the local selection. Stage the import first.
                if let Err(error) = self.stage_team() {
                    self.storage_error = error;
                    return;
                }
                self.open(&first);
            } else if let Some(path) = folder {
                self.open_config(&path);
                self.persist();
            }
            self.show_history(false);
            let failed = if preview.examples.is_empty() {
                0
            } else {
                let total = preview.examples.values().map(Vec::len).sum::<usize>();
                let failed = crate::responses::import_examples(&self.ws, preview.examples);
                for _ in failed..total {
                    self.record_example("Created");
                }
                crate::responses::reindex(self);
                failed
            };
            if failed > 0 {
                self.notify(&format!(
                    "Imported {count} requests. Could not save {failed} examples."
                ));
            } else {
                self.notify(&format!("Imported {count} requests."));
            }
        } else {
            for mut r in preview.requests {
                r.revision = 0;
                self.push(r, true)
            }
        }
    }
    pub fn confirm(&mut self, tx: &mut Tx) {
        match self.dialog {
            Dialog::Save | Dialog::Manage => self.save_request(Some(tx)),
            Dialog::Folder => self.store_folder(),
            Dialog::AddWorkspace => self.confirm_add(),
            Dialog::TeamPassword => self.confirm_password_change(),
            Dialog::TeamCreateCollection => self.confirm_create_collection(),
            Dialog::TeamAccess => self.invite_access_member(),
            Dialog::TeamCreateKey => self.confirm_create_key(),
            Dialog::Responses => crate::responses::confirm(self),
            Dialog::OAuth => crate::oauth::confirm(self),
            Dialog::Bulk => crate::bulk::apply(self),
            Dialog::Method | Dialog::Options => crate::options::apply(self),
            Dialog::Delete => self.delete(),
            Dialog::Close => self.discard_and_close(),
            Dialog::Quit => {
                self.discard_checkpoints();
                if self.flush() {
                    tx.quit()
                }
            }
            Dialog::UnsavedSecrets(_) => self.retry_secrets(),
            Dialog::CredentialCleanup => self.retry_credential_cleanup(),
            Dialog::Settings => {
                let Ok(value @ 1..=3600) = self.input.trim().parse() else {
                    self.settings_page = crate::settings::Page::Requests;
                    return self.notify("Timeout must be 1 to 3600 seconds.");
                };
                self.ws.preferences = self.preferences.clone();
                self.ws.timeout = value;
                self.ws.remember = self.check;
                if !self.check {
                    self.recent.clear();
                    self.ws.history.clear()
                }
                self.dismiss();
                self.persist();
            }
            Dialog::Import => self.parse_import(),
            Dialog::Preview => self.finish_import(),
            Dialog::NewWorkspace | Dialog::RenameWorkspace | Dialog::DeleteWorkspace => {
                self.confirm_workspace()
            }
            _ => (),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn runner_commands_never_act_on_a_background_request() {
        let mut state = State::default();
        state.new_tab();
        state.run_collection();
        let mut rt = rune::Runtime::new(state, crate::view, (1024., 640.), rune::Env::default());
        for action in [
            "Send or cancel",
            "Save",
            "Request settings",
            "Export",
            "Bulk edit",
            "OAuth 2.0",
            "Request versions",
        ] {
            rt.update(|s, tx| {
                s.commands();
                s.command(action, tx);
                assert_eq!(s.dialog, Dialog::None, "{action}");
                assert!(s.runner_view && !s.tab().url_required, "{action}");
                assert!(s.tab().running.is_none() && !s.runner.running);
            });
        }
    }

    #[test]
    fn production_writes_prompt_each_time_and_cancel_clears_download() {
        let mut s = State::default();
        s.new_tab();
        s.ws.environments[s.ws.selected].name = "EU-PROD".into();
        s.tab_mut().request.url = "http://127.0.0.1:1/users".into();
        s.tab_mut().request.method = "DELETE".into();
        s.transmit(Some("example.download".into()), false);
        assert_eq!(s.dialog, Dialog::ProductionSend);
        s.dismiss();
        assert!(s.pending_download.is_none());
        s.send();
        assert_eq!(s.dialog, Dialog::ProductionSend);
        s.dismiss();
        s.tab_mut().request.method = "GET".into();
        s.send();
        assert_eq!(s.dialog, Dialog::None);
        for custom in ["get", "Get", "Head", "options", "Trace"] {
            s.tab_mut().request.method = custom.into();
            s.send();
            assert_eq!(s.dialog, Dialog::ProductionSend, "{custom}");
            s.dismiss();
        }
        s.ws.environments[s.ws.selected].name = "Product development".into();
        assert!(!s.production());
    }

    #[test]
    fn blank_send_reveals_url_and_example_leaves_the_original_draft_intact() {
        let mut s = State::default();
        s.new_tab();
        s.tab_mut().pane = Pane::Response;
        s.edit(|r| r.method = "PATCH".into());
        s.send();
        assert!(s.tab().pane == Pane::Split);
        assert!(s.tab().url_required);
        let original = s.active;
        s.local_example();
        assert_ne!(s.active, original);
        assert_eq!(s.tab().request.method, "GET");
        assert_eq!(s.tab().request.params[0].key, "limit");
        assert!(!s.tab().url_required);
        assert!(s.ws.history.is_empty());
        s.select(original);
        assert_eq!(s.tab().request.method, "PATCH");
        assert!(s.tab().request.url.is_empty());
        assert!(s.tab().url_required);
    }

    #[test]
    fn draft_labels_and_retry_notices_follow_the_current_input() {
        let mut s = State::default();
        s.new_tab();
        s.send();
        assert!(s.tab().url_required);
        assert_eq!(s.focus, Some("url"));
        s.edit(|r| r.set_url("https://example.test/users?key=private".into()));
        assert!(!s.tab().url_required);
        assert_eq!(display_name(&s.tab().request), "Users");
        s.send();
        assert!(s.notice.is_empty());
        s.notify("Moved.");
        s.send();
        assert_eq!(s.notice, "Moved.");
        s.tab_mut().request.name = "Custom".into();
        assert_eq!(display_name(&s.tab().request), "Custom");
        s.tab_mut().request.name = "Untitled".into();
        s.tab_mut().request.revision = 1;
        assert_eq!(display_name(&s.tab().request), "Untitled");
    }

    #[test]
    fn save_suggests_a_name_from_the_url_path() {
        assert_eq!(
            suggested_name("{{base_url}}/users?limit=2").as_deref(),
            Some("Users")
        );
        assert_eq!(
            suggested_name("https://api.test/v1/teams/{{id}}").as_deref(),
            Some("Teams")
        );
        assert_eq!(
            suggested_name("https://api.test/orders/:id#x").as_deref(),
            Some("Orders")
        );
        assert_eq!(suggested_name("https://api.test/"), None);
        assert_eq!(suggested_name(""), None);
    }
    #[test]
    fn closing_other_tabs_asks_about_each_unsaved_tab_and_keeps_the_target() {
        let mut s = workspace();
        for _ in 0..3 {
            s.new_tab();
        }
        s.tabs[1].dirty = true;
        s.tabs[3].dirty = true;
        let ids: Vec<u64> = s.tabs.iter().map(|t| t.id).collect();
        let keep = ids[2];
        let others = ids.iter().copied().filter(|&i| i != keep).collect();
        s.close_tabs(others, Some(keep));
        // Tab 0 is clean and goes at once; tab 1 is unsaved and prompts.
        assert_eq!(s.dialog, Dialog::Close);
        assert_eq!(s.tab().id, ids[1]);
        s.discard_and_close();
        assert_eq!(s.dialog, Dialog::Close);
        assert_eq!(s.tab().id, ids[3]);
        s.discard_and_close();
        assert_eq!(s.dialog, Dialog::None);
        assert_eq!(s.tabs.iter().map(|t| t.id).collect::<Vec<_>>(), [keep]);
        assert_eq!(s.tab().id, keep);
    }

    #[test]
    fn keep_editing_stops_a_bulk_close() {
        let mut s = workspace();
        s.new_tab();
        s.new_tab();
        s.tabs[0].dirty = true;
        let ids: Vec<u64> = s.tabs.iter().map(|t| t.id).collect();
        s.close_tabs(ids.clone(), None);
        assert_eq!(s.dialog, Dialog::Close);
        s.cancel_closing();
        assert_eq!(s.dialog, Dialog::None);
        assert_eq!(s.tabs.iter().map(|t| t.id).collect::<Vec<_>>(), ids);
        // A later single close must not resume the abandoned queue.
        s.close(0);
        s.discard_and_close();
        assert_eq!(s.tabs.len(), 2);
    }

    #[test]
    fn closing_all_tabs_leaves_one_fresh_tab() {
        let mut s = workspace();
        s.new_tab();
        let ids: Vec<u64> = s.tabs.iter().map(|t| t.id).collect();
        s.close_tabs(ids.clone(), None);
        assert_eq!(s.tabs.len(), 1);
        assert!(!ids.contains(&s.tab().id));
    }

    use model::FolderAuth;
    pub(super) fn workspace() -> State {
        let mut s = State::default();
        s.new_tab();
        let (tx, rx) = mpsc::channel();
        s.sink = Some(Sink(tx, std::sync::Arc::new(|| {})));
        s.updates = Some(rx);
        s
    }

    #[test]
    fn title_rename_tracks_the_original_draft_and_preserves_unsaved_edits() {
        let mut s = workspace();
        s.rename_title();
        s.rename.as_mut().unwrap().name = "  Users  ".into();
        s.new_tab();
        s.finish_rename();
        assert_eq!(s.tabs[0].request.name, "Users");
        assert!(s.tabs[0].dirty);
        assert_eq!(s.tab().request.name, "Untitled");
        assert!(s.ws.requests.is_empty());
        s.select(0);
        s.tab_mut().request.revision = 1;
        s.ws.requests.push(s.tabs[0].request.clone());
        s.edit(|r| r.body = "pending".into());
        s.rename_title();
        s.rename.as_mut().unwrap().name = "List users".into();
        s.finish_rename();
        assert_eq!(s.ws.requests[0].name, "List users");
        assert_eq!(s.tab().request.name, "List users");
        assert_eq!(s.tab().request.revision, 2);
        assert_eq!(s.tab().request.body, "pending");
        assert!(s.tab().dirty && s.ws.requests[0].body.is_empty());
    }
    #[test]
    fn collection_tabs_reuse_paths_guard_edits_and_remap_details() {
        let mut s = workspace();
        s.edit(|r| r.body = "draft".into());
        s.open_config("My collection");
        s.config_mut().name = "People".into();
        s.config_mut().details.description = "Users".into();
        s.config_mut()
            .details
            .variables
            .push(("host".into(), "collection".into()));
        s.select(0);
        assert_eq!(s.tab().request.body, "draft");
        s.open_config("My collection");
        assert_eq!(s.configs.len(), 1);
        s.close_config(0);
        assert_eq!(s.dialog, Dialog::Close);
        s.dismiss();
        assert!(s.save_config());
        assert_eq!(s.tab().request.folder, "People");
        assert!(!s.config().unwrap().dirty(&s.ws));
        assert_eq!(s.ws.vars_for("People/Team")["host"], "collection");
        assert!(!s.ws.vars_for("Other").contains_key("host"));
        s.ws.environments[1].variables.push(model::Variable {
            name: "host".into(),
            value: "environment".into(),
            ..Default::default()
        });
        assert_eq!(s.ws.vars_for("People/Team")["host"], "environment");
        s.duplicate(&TreeItem::Folder("People".into()));
        assert_eq!(s.ws.folder_details["People copy"].description, "Users");
        s.config_mut()
            .details
            .variables
            .push(("api_token".into(), "literal".into()));
        assert!(!s.save_config());
        assert_eq!(s.ws.folder_details["People"].variables.len(), 1);
        s.folder("People");
        s.ask_delete();
        assert_eq!(s.dialog, Dialog::None);
        assert!(s.folder_exists("People"));
    }

    #[test]
    fn live_events_are_visible_before_eof_and_survive_cancel_but_not_a_new_attempt() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            time::Duration,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (release, wait) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            for line in BufReader::new(&socket).lines() {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\nevent: first\ndata: hello\n\n").unwrap();
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
        });
        let mut s = workspace();
        let (wake, notifications) = mpsc::channel();
        s.sink.as_mut().unwrap().1 = std::sync::Arc::new(move || {
            let _ = wake.send(());
        });
        s.edit(|r| r.set_url(url));
        s.send();
        let id = s.tab().id;
        let num = s.tab().running.as_ref().unwrap().number;
        s.new_tab();
        let mut rt = rune::Runtime::new(s, crate::view, (1000., 800.), rune::Env::new(true, 1.));
        // Header and first message each wake the UI. The server cannot finish yet.
        for _ in 0..2 {
            notifications.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        rt.update(|s, tx| {
            s.poll(0., tx);
            assert!(s.tab().media.is_none());
            s.select(0);
            assert!(s.tab().running.is_some() && s.tab().response.is_none());
        });
        rt.click("event-0");
        rt.click_by_role("button", "Copy event data");
        assert_eq!(rt.take_copy_request().as_deref(), Some("hello"));
        rt.click_by_role("button", "Cancel stream");
        assert!(rt.state.tab().running.is_none());
        rt.click_by_role("button", "Copy event data");
        assert_eq!(rt.take_copy_request().as_deref(), Some("hello"));
        release.send(()).unwrap();
        server.join().unwrap();
        rt.update(|s, tx| {
            s.edit(|r| r.set_url("invalid://new".into()));
            s.send();
            s.sink
                .as_ref()
                .unwrap()
                .post(Update::Events(id, num, Default::default()));
            s.poll(0., tx);
            assert!(s.tab().media.is_none());
        });
    }

    #[test]
    fn active_runs_are_bound_to_their_own_tab_and_attempt() {
        let mut s = workspace();
        // Invalid schemes let us exercise completion ordering without any real I/O.
        s.edit(|r| r.set_url("invalid://fixture".into()));
        s.send();
        let first = s.tab().id;
        let old = s.tab().running.as_ref().unwrap().number;
        s.send();
        s.send();
        let replacement = s.tab().running.as_ref().unwrap().number;
        s.new_tab();
        s.edit(|r| r.set_url("invalid://other".into()));
        s.send();
        let second = s.tab().id;
        let other = s.tab().running.as_ref().unwrap().number;
        s.completed(second, other, Err("second".into()));
        s.completed(first, old, Err("late".into()));
        assert!(s.tabs[0].running.is_some());
        s.completed(first, replacement, Err("first".into()));
        assert_eq!(s.tab().error, "second");
        assert_eq!(s.tabs[0].error, "first");
        s.remove_tab(0);
        s.completed(first, replacement, Err("closed".into()));
        assert_eq!(s.tab().error, "second");
        assert_eq!(s.ws.history.len(), 3);
    }
    #[test]
    fn importing_curl_never_sends_or_saves_it() {
        let mut s = workspace();
        s.import_text("curl https://example.test/users".into());
        assert_eq!(s.dialog, Dialog::Preview);
        s.finish_import();
        assert_eq!(s.tab().request.url, "https://example.test/users");
        assert!(s.tab().dirty && s.network.is_none() && s.ws.requests.is_empty());
        s.close(s.active);
        assert_eq!(s.dialog, Dialog::Close);
        s.dismiss();
        assert!(s.tab().dirty);
    }
    #[test]
    fn tree_actions_keep_drafts_and_copy_only_saved_content() {
        let mut s = workspace();
        let request = Request {
            name: "Old".into(),
            folder: "Work/A".into(),
            revision: 3,
            auth: Auth::Inherit,
            ..Default::default()
        };
        s.ws.requests.push(request.clone());
        s.open(&request.id);
        s.edit(|draft| draft.body = "unsaved".into());
        s.begin_rename(TreeItem::Request(request.id.clone()), false);
        s.rename.as_mut().unwrap().name = "New".into();
        s.finish_rename();
        assert_eq!(s.tab().request.name, "New");
        assert_eq!(s.tab().request.revision, 4);
        assert!(s.tab().dirty);
        s.edit_folder_auth("Work/A");
        s.config_mut().auth = FolderAuth {
            scheme: Auth::Bearer,
            value: "{{token}}".into(),
            ..Default::default()
        };
        assert!(s.save_config());
        s.begin_rename(TreeItem::Folder("Work/A".into()), false);
        s.rename.as_mut().unwrap().name = "B".into();
        s.finish_rename();
        assert_eq!(s.tab().request.folder, "Work/B");
        assert_eq!(s.tab().request.body, "unsaved");
        assert_eq!(s.missing(), ["token"]);
        assert!(!s.ws.folder_auth.contains_key("Work/A"));
        s.duplicate(&TreeItem::Folder("Work".into()));
        let copied = &s.ws.requests[1];
        assert_ne!(copied.id, request.id);
        assert_eq!(copied.folder, "Work copy/B");
        assert!(copied.body.is_empty());
        assert_eq!(s.ws.folder_auth["Work copy/B"], s.ws.folder_auth["Work/B"]);
        s.folder("Work copy");
        s.ask_delete();
        s.delete();
        assert_eq!(s.ws.requests.len(), 1);
        assert_eq!(s.ws.folder_auth.len(), 1);
        assert_eq!(s.missing(), ["token"]);
        assert!(s.tab().dirty);
    }

    #[test]
    fn deleting_a_folder_preserves_the_auth_of_dirty_and_unsaved_drafts() {
        let mut s = workspace();
        for (path, token) in [("Work", "{{root}}"), ("Work/A", "{{child}}")] {
            s.edit_folder_auth(path);
            s.config_mut().auth = FolderAuth {
                scheme: Auth::Bearer,
                value: token.into(),
                ..Default::default()
            };
            assert!(s.save_config());
        }
        let request = Request {
            folder: "Work/A".into(),
            revision: 1,
            auth: Auth::Inherit,
            ..Default::default()
        };
        s.ws.requests.push(request.clone());
        s.open(&request.id);
        s.edit(|draft| draft.body = "keep".into());
        s.new_request_in("Work/A");
        s.folder("Work/A");
        s.ask_delete();
        s.delete();
        assert_eq!(s.tabs.len(), 2);
        for tab in &s.tabs {
            assert!(tab.dirty);
            assert_eq!(tab.request.revision, 0);
            assert_eq!(tab.request.folder, "Work");
            assert_eq!(tab.request.auth, Auth::Bearer);
            assert_eq!(tab.request.auth_value, "{{child}}");
        }
        assert!(!s.folder_exists("Work/A"));
        assert_eq!(s.tabs[0].request.body, "keep");
    }

    #[test]
    fn inline_creation_and_rename_respect_implicit_parents() {
        let mut s = workspace();
        s.add_folder("Work/Existing/Child");
        s.collapsed.insert("Work".into());
        s.begin_rename(TreeItem::Folder("Work".into()), true);
        assert!(!s.collapsed.contains("Work"));
        s.rename.as_mut().unwrap().name = "New".into();
        s.finish_rename();
        assert!(s.folder_exists("Work/New"));
        s.begin_rename(TreeItem::Folder("Work/New".into()), false);
        s.rename.as_mut().unwrap().name = "Existing".into();
        s.finish_rename();
        assert_eq!(s.rename.as_ref().unwrap().name, "Existing");
        s.rename = None;
        assert!(!s.change_folder("Work/New", "Work/New/Child"));
        assert!(s.folder_exists("Work/New"));
        s.new_request_in("Work/New");
        assert_eq!(s.tab().request.auth, Auth::Inherit);
        assert_eq!(s.tab().request.folder, "Work/New");
    }

    #[test]
    fn moving_a_folder_keeps_edits_and_deletion_detaches_dirty_tabs() {
        let mut s = workspace();
        let r = Request {
            folder: "Team/Nested".into(),
            revision: 1,
            ..Default::default()
        };
        s.ws.requests.push(r.clone());
        s.open(&r.id);
        s.edit(|r| r.name = "Draft".into());
        s.folder("Team");
        s.input = "Work".into();
        s.store_folder();
        assert_eq!(s.tab().request.folder, "Work/Nested");
        s.folder("Work");
        s.ask_delete();
        s.delete();
        assert!(s.ws.requests.is_empty());
        assert_eq!(s.tab().request.name, "Draft");
        assert_eq!(s.tab().request.revision, 0);
        assert!(s.tab().dirty);
    }
}
