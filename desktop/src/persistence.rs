//! One open workspace per app process at a time. Opening a workspace takes
//! its writer lock; the worker owns that Store until it is closed, which
//! releases the lock before another workspace replaces it.
use crate::state::collaboration::Link;
use model::{Environment, Workspace};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Mutex, mpsc};
use storage::Store;

const STOPPED: &str = "Workspace writer unavailable. Reopen the application to retry.";

/// The workspace whose files (saved examples) the UI reads and writes.
static ACTIVE: Mutex<String> = Mutex::new(String::new());

/// Open a workspace and read its snapshot. The returned Store holds the lock.
pub fn open(id: &str) -> Result<(Store, Workspace), String> {
    let store = Store::open(id)?;
    let ws = store.load()?;
    Ok((store, ws))
}

/// Point workspace files (saved examples) at this workspace.
pub fn activate(id: &str) {
    if let Ok(mut active) = ACTIVE.lock() {
        id.clone_into(&mut active);
    }
}

/// Directory of the active workspace, for files kept beside its database.
pub fn dir() -> Result<PathBuf, String> {
    let id = ACTIVE.lock().map_err(|_| STOPPED)?.clone();
    storage::workspace_dir(if id.is_empty() {
        storage::DEFAULT_WORKSPACE
    } else {
        &id
    })
}

pub enum Event {
    Recover(Vec<storage::Checkpoint>),
    Purged(Vec<String>),
    ExampleDeleted(PathBuf, bool),
    Versions(u64, Result<Vec<storage::Revision>, String>),
    Changes(u64, Result<Vec<storage::Change>, String>),
    Saved,
    Error(String),
    Secret(String, String),
    SessionOnly,
    SecretsSaved,
    AppearanceFailed,
}

struct Save {
    snapshot: Box<Workspace>,
    clear: Vec<String>,
    explicit: Option<String>,
    link: Option<Box<Link>>,
}

impl Save {
    fn commit(&self, store: &mut Store) -> Result<(), String> {
        let ids = self.explicit.as_slice();
        match &self.link {
            Some(link) => store.commit_sync(&self.snapshot, &self.clear, ids, &link.encode()?),
            None => store.commit_saves(&self.snapshot, &self.clear, ids),
        }
    }
}

enum Job {
    Appearance(crate::appearance::Appearance, bool),
    DeleteExample(PathBuf),
    Save(Save),
    CommittedLink(mpsc::Sender<Result<Link, String>>),
    Example(&'static str),
    Changes(u64, Option<i64>),
    PrivateDrafts(Vec<(String, model::Request)>),
    Versions(u64, String),
    Checkpoint(String, Box<model::Request>),
    ChangedSecrets(BTreeSet<String>, BTreeMap<String, String>),
    RetrySecrets,
    Flush(mpsc::Sender<Result<(), FlushError>>),
}

#[derive(Debug, PartialEq)]
pub enum FlushError {
    Save(String),
    Secrets,
}

pub struct Worker {
    tx: mpsc::Sender<Job>,
    thread: std::thread::JoinHandle<BTreeSet<String>>,
}

impl Worker {
    /// Takes the Store from a successful open(). Never start a writer for a
    /// workspace that failed to load: a fallback UI with an empty workspace
    /// must not overwrite user data.
    pub fn start(
        store: Store,
        workspace: &str,
        ws: &Workspace,
        callback: impl Fn(Event) + Send + 'static,
    ) -> Self {
        Self::start_with_writer(store, workspace, ws, callback, |key, value| match value {
            Some(value) => storage::set_secret(key, value),
            None => storage::delete_secret(key),
        })
    }

    pub(crate) fn start_with_writer(
        mut store: Store,
        workspace: &str,
        ws: &Workspace,
        callback: impl Fn(Event) + Send + 'static,
        write_secret: impl Fn(&str, Option<&str>) -> Result<(), String> + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let ids: Vec<_> = secrets(&ws.environments)
            .into_iter()
            .filter(|(_, value)| value.is_empty())
            .map(|(id, _)| id.to_owned())
            .collect();
        let scope = workspace.to_owned();
        let thread = std::thread::spawn(move || {
            match store.checkpoints() {
                Ok(rows) if !rows.is_empty() => callback(Event::Recover(rows)),
                Ok(_) => (),
                Err(e) => callback(Event::Error(e)),
            }
            let mut writes: VecDeque<Save> = VecDeque::new();
            let mut unavailable = false;
            for id in ids {
                match storage::get_secret(&storage::secret_key(&scope, &id)) {
                    Ok(value) => callback(Event::Secret(id, value)),
                    Err(_) => unavailable = true,
                }
            }
            if unavailable {
                callback(Event::SessionOnly);
            }
            let mut result = Ok(());
            let mut pending = SecretEdits::default();
            for job in rx {
                match job {
                    Job::Appearance(choice, initialize) => {
                        if !storage::data_dir()
                            .is_ok_and(|root| choice.save(&root, initialize).is_ok())
                        {
                            callback(Event::AppearanceFailed);
                        }
                    }
                    Job::DeleteExample(path) => {
                        let deleted = path.parent()
                            == Some(store.directory().join("examples").as_path())
                            && std::fs::remove_file(&path).is_ok();
                        if deleted && let Err(e) = store.record_example("Deleted") {
                            callback(Event::Error(e));
                        }
                        callback(Event::ExampleDeleted(path, deleted));
                    }
                    Job::ChangedSecrets(ids, values) => {
                        pending.ids.extend(ids);
                        pending.records.extend(values);
                        pending.attempt = true;
                    }
                    Job::RetrySecrets => pending.attempt = !pending.ids.is_empty(),
                    Job::Checkpoint(tab, draft) => {
                        if !writes.iter().any(|w| w.clear.contains(&tab))
                            && let Err(e) = store.checkpoint(&tab, &draft)
                        {
                            callback(Event::Error(e));
                        }
                    }
                    Job::Versions(attempt, id) => {
                        callback(Event::Versions(attempt, store.revisions(&id)))
                    }
                    Job::Changes(attempt, before) => {
                        callback(Event::Changes(attempt, store.changes(before, 50)))
                    }
                    Job::PrivateDrafts(drafts) => {
                        if result.is_ok() {
                            for (key, draft) in drafts {
                                result = store.checkpoint(&key, &draft);
                                if let Err(error) = &result {
                                    callback(Event::Error(error.clone()));
                                    break;
                                }
                            }
                        }
                    }
                    Job::Example(action) => {
                        if let Err(e) = store.record_example(action) {
                            callback(Event::Error(e));
                        }
                    }
                    Job::CommittedLink(reply) => {
                        let committed = result.clone().and_then(|()| {
                            Link::load(&store)?.ok_or_else(|| "Workspace not linked.".into())
                        });
                        let _ = reply.send(committed);
                    }
                    Job::Save(save) => {
                        // Retry each immutable snapshot in FIFO order. Reconstructing earlier
                        // saves from a later snapshot would silently rewrite local history.
                        writes.push_back(save);
                        while let Some(write) = writes.front() {
                            result = write.commit(&mut store);
                            if let Err(message) = &result {
                                callback(Event::Error(message.clone()));
                                break;
                            }
                            if writes.len() == 1 {
                                break;
                            }
                            writes.pop_front();
                        }
                        if result.is_err() {
                            continue;
                        }
                        let snapshot = writes.pop_front().unwrap().snapshot;
                        callback(Event::Saved);
                        if !snapshot.pending_purge.is_empty() {
                            if crate::responses::purge_linked(
                                store.directory(),
                                &snapshot.pending_purge,
                            )
                            .is_ok()
                            {
                                callback(Event::Purged(snapshot.pending_purge.clone()));
                            } else {
                                callback(Event::Error("Could not finish removing examples. Check the examples directory and retry.".into()));
                            }
                        }
                        // A failed DB transaction leaves keyring entries intact.
                        // A retry applies edits against the latest snapshot.
                        if pending.attempt {
                            pending.apply(&scope, &snapshot.environments, &write_secret);
                            if pending.ids.is_empty() {
                                callback(Event::SecretsSaved);
                            } else {
                                callback(Event::SessionOnly);
                            }
                        }
                    }
                    Job::Flush(reply) => {
                        let status = match &result {
                            Err(e) => Err(FlushError::Save(e.clone())),
                            Ok(()) if pending.attempt => Err(FlushError::Save(
                                "Environment changes have not been saved yet.".into(),
                            )),
                            Ok(()) if !pending.ids.is_empty() => Err(FlushError::Secrets),
                            Ok(()) => Ok(()),
                        };
                        let _ = reply.send(status);
                    }
                }
            }
            pending.ids
        });
        let worker = Self { tx, thread };
        if !ws.pending_purge.is_empty() {
            worker.save(ws, vec![], None);
        }
        worker
    }

    /// Stop the writer after its queued jobs and release the workspace lock.
    /// Call flush() first to learn whether those jobs succeeded.
    pub fn close(self) {
        self.close_with_pending_ids();
    }

    /// A failed replacement can leave a previous account in the keyring
    /// after the environment no longer refers to it.
    pub fn close_with_pending_ids(self) -> BTreeSet<String> {
        drop(self.tx);
        self.thread.join().unwrap_or_default()
    }

    pub fn appearance(&self, choice: crate::appearance::Appearance, initialize: bool) -> bool {
        self.tx.send(Job::Appearance(choice, initialize)).is_ok()
    }

    pub fn checkpoint(&self, key: String, draft: model::Request) {
        let _ = self.tx.send(Job::Checkpoint(key, Box::new(draft)));
    }

    pub fn delete_example(&self, path: PathBuf) -> bool {
        self.tx.send(Job::DeleteExample(path)).is_ok()
    }

    pub fn versions(&self, attempt: u64, id: String) {
        let _ = self.tx.send(Job::Versions(attempt, id));
    }

    pub fn save(&self, ws: &Workspace, clear: Vec<String>, save: Option<String>) {
        self.save_linked(ws, clear, save, None);
    }

    pub fn save_linked(
        &self,
        ws: &Workspace,
        clear: Vec<String>,
        save: Option<String>,
        link: Option<&Link>,
    ) {
        let _ = self.tx.send(Job::Save(Save {
            snapshot: Box::new(ws.clone()),
            clear,
            explicit: save,
            link: link.cloned().map(Box::new),
        }));
    }

    pub fn committed_link(&self) -> mpsc::Receiver<Result<Link, String>> {
        let (reply, rx) = mpsc::channel();
        let _ = self.tx.send(Job::CommittedLink(reply));
        rx
    }

    pub fn example(&self, action: &'static str) {
        let _ = self.tx.send(Job::Example(action));
    }

    pub fn changes(&self, attempt: u64, before: Option<i64>) {
        let _ = self.tx.send(Job::Changes(attempt, before));
    }

    pub fn private_drafts(&self, drafts: Vec<(String, model::Request)>) {
        let _ = self.tx.send(Job::PrivateDrafts(drafts));
    }

    pub fn barrier(&self) -> mpsc::Receiver<Result<(), FlushError>> {
        let (reply, rx) = mpsc::channel();
        let _ = self.tx.send(Job::Flush(reply));
        rx
    }

    /// Stage explicitly edited secret IDs, then call save() for the same edit.
    // Rotation may change only the refresh token or expiry.
    pub fn rotate(&self, id: &str, record: String) {
        let _ = self.tx.send(Job::ChangedSecrets(
            BTreeSet::from([id.to_owned()]),
            BTreeMap::from([(id.to_owned(), record)]),
        ));
    }

    pub fn secrets(
        &self,
        before: &[Environment],
        after: &[Environment],
        accounts: &crate::oauth::Accounts,
    ) {
        let ids = changes(before, after);
        if !ids.is_empty() {
            let values = secrets(after);
            let records = ids
                .iter()
                .filter_map(|id| {
                    Some((
                        id.clone(),
                        crate::oauth::encode(accounts.get(id)?, values.get(id.as_str())?),
                    ))
                })
                .collect();
            let _ = self.tx.send(Job::ChangedSecrets(ids, records));
        }
    }

    /// FIFO barrier. Retry after a failed save by queuing a corrected snapshot.
    pub fn flush(&self) -> Result<(), FlushError> {
        let stopped = || FlushError::Save(STOPPED.into());
        self.barrier().recv().map_err(|_| stopped())?
    }

    pub fn retry_secrets(&self) {
        let _ = self.tx.send(Job::RetrySecrets);
    }
}

fn secrets(envs: &[Environment]) -> BTreeMap<&str, &str> {
    envs.iter()
        .flat_map(|env| &env.variables)
        .filter(|v| v.secret)
        .map(|v| (v.id.as_str(), v.value.as_str()))
        .collect()
}

fn changes(before: &[Environment], after: &[Environment]) -> BTreeSet<String> {
    let old = secrets(before);
    let new = secrets(after);
    let mut changed = BTreeSet::new();
    for (&id, &value) in &new {
        // A new empty field has never had a keyring entry.
        if old.get(id).copied().unwrap_or_default() != value {
            changed.insert(id.to_owned());
        }
    }
    for id in old.into_keys() {
        if !new.contains_key(id) {
            changed.insert(id.to_owned());
        }
    }
    changed
}

/// Capture only scoped identifiers before the workspace snapshot is replaced.
pub fn secret_keys(workspace: &str, envs: &[Environment]) -> BTreeSet<String> {
    secrets(envs)
        .into_keys()
        .map(|id| storage::secret_key(workspace, id))
        .collect()
}

// Keep failed writes in memory until an explicit retry or another secret
// edit. Ordinary history and tab saves must not reopen the keyring prompt.
#[derive(Default)]
struct SecretEdits {
    ids: BTreeSet<String>,
    records: BTreeMap<String, String>,
    attempt: bool,
}

impl SecretEdits {
    fn apply(
        &mut self,
        scope: &str,
        envs: &[Environment],
        write: &impl Fn(&str, Option<&str>) -> Result<(), String>,
    ) {
        self.attempt = false;
        let current = secrets(envs);
        let mut removed = Vec::new();
        for id in std::mem::take(&mut self.ids) {
            let Some(&value) = current.get(id.as_str()).filter(|v| !v.is_empty()) else {
                removed.push(id);
                continue;
            };
            let record = if id.starts_with("oauth-") {
                self.records.get(&id).map(String::as_str)
            } else {
                Some(value)
            };
            if record.is_none_or(|v| write(&storage::secret_key(scope, &id), Some(v)).is_err()) {
                self.ids.insert(id);
            }
        }
        // Replacements must be durable before removing the previous entries.
        if self.ids.is_empty() {
            for id in removed {
                if write(&storage::secret_key(scope, &id), None).is_err() {
                    self.ids.insert(id);
                }
            }
        } else {
            self.ids.extend(removed);
        }
        self.records.retain(|id, _| self.ids.contains(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use model::Variable;

    fn env(entries: &[(&str, &str, bool)]) -> [Environment; 1] {
        [Environment {
            name: "Test".into(),
            variables: entries
                .iter()
                .map(|(id, value, secret)| Variable {
                    id: id.to_string(),
                    value: value.to_string(),
                    secret: *secret,
                    ..Default::default()
                })
                .collect(),
        }]
    }

    #[test]
    fn keyring_retries_keep_oauth_records_and_only_repeat_failed_edits() {
        use std::cell::RefCell;
        let current = env(&[("oauth-new", "access", true), ("other", "value", true)]);
        let mut edits = SecretEdits {
            ids: ["old", "oauth-new", "other"].map(String::from).into(),
            records: BTreeMap::from([("oauth-new".into(), "encoded-record".into())]),
            attempt: true,
        };
        let writes = RefCell::new(Vec::new());
        edits.apply("test", &current, &|key, value| {
            writes.borrow_mut().push(key.to_owned());
            assert!(value.is_some(), "replacement must precede removal");
            if key.ends_with("oauth-new") {
                Err("unavailable".into())
            } else {
                Ok(())
            }
        });
        assert_eq!(writes.take(), ["test/oauth-new", "test/other"]);
        assert!(!edits.attempt);
        edits.apply("test", &current, &|key, value| {
            writes.borrow_mut().push(key.to_owned());
            if key.ends_with("old") {
                assert!(value.is_none());
                Err("locked".into())
            } else {
                assert_eq!(value, Some("encoded-record"));
                Ok(())
            }
        });
        assert_eq!(writes.take(), ["test/oauth-new", "test/old"]);
        assert!(edits.records.is_empty());
        assert_eq!(edits.ids, BTreeSet::from(["old".into()]));
        edits.apply("test", &current, &|key, value| {
            assert_eq!(key, "test/old");
            assert!(value.is_none());
            Ok(())
        });
        assert!(edits.ids.is_empty());
    }

    #[test]
    fn only_explicit_secret_edits_touch_the_keyring() {
        let before = env(&[
            ("untouched", "", true),
            ("changed", "old", true),
            ("removed", "value", true),
            ("unmarked", "value", true),
            ("cleared", "value", true),
        ]);
        let after = env(&[
            ("added", "value", true),
            ("empty", "", true),
            ("untouched", "", true),
            ("unmarked", "value", false),
            ("changed", "new", true),
            ("cleared", "", true),
            ("plain", "new", false),
        ]);
        assert_eq!(
            changes(&before, &after),
            BTreeSet::from(
                ["added", "changed", "cleared", "removed", "unmarked"].map(String::from)
            )
        );
    }
}
