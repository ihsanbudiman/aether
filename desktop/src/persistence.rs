//! One open workspace per app process at a time. Opening a workspace takes
//! its writer lock; the worker owns that Store until it is closed, which
//! releases the lock before another workspace replaces it.
use model::{Environment, Workspace};
use std::collections::{BTreeMap, BTreeSet};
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
    Saved,
    Error(String),
    Secret(String, String),
    SessionOnly,
    AppearanceFailed,
}

enum Job {
    Appearance(crate::appearance::Appearance, bool),
    DeleteExample(PathBuf),
    Save(Box<Workspace>, Vec<String>, Option<String>),
    Versions(u64, String),
    Checkpoint(String, Box<model::Request>),
    ChangedSecrets(BTreeSet<String>, BTreeMap<String, String>),
    Flush(mpsc::Sender<Result<(), String>>),
}

pub struct Worker {
    tx: mpsc::Sender<Job>,
    thread: std::thread::JoinHandle<()>,
}

impl Worker {
    /// Takes the Store from a successful open(). Never start a writer for a
    /// workspace that failed to load: a fallback UI with an empty workspace
    /// must not overwrite user data.
    pub fn start(
        mut store: Store,
        workspace: &str,
        ws: &Workspace,
        callback: impl Fn(Event) + Send + 'static,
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
            let mut clears = Vec::new();
            let mut saves = Vec::new();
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
            let mut pending = BTreeSet::new();
            let mut records = BTreeMap::new();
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
                        callback(Event::ExampleDeleted(path, deleted));
                    }
                    Job::ChangedSecrets(ids, values) => {
                        pending.extend(ids);
                        records.extend(values);
                    }
                    Job::Checkpoint(tab, draft) => {
                        if !clears.contains(&tab)
                            && let Err(e) = store.checkpoint(&tab, &draft)
                        {
                            callback(Event::Error(e));
                        }
                    }
                    Job::Versions(attempt, id) => {
                        callback(Event::Versions(attempt, store.revisions(&id)))
                    }
                    Job::Save(snapshot, clear, save) => {
                        clears.extend(clear);
                        saves.extend(save);
                        result = store.commit_saves(&snapshot, &clears, &saves);
                        if let Err(message) = &result {
                            callback(Event::Error(message.clone()));
                            continue;
                        }
                        clears.clear();
                        saves.clear();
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
                        if !pending.is_empty() {
                            apply_secrets(
                                &scope,
                                &snapshot.environments,
                                std::mem::take(&mut pending),
                                &callback,
                                std::mem::take(&mut records),
                            );
                        }
                    }
                    Job::Flush(reply) => {
                        let status = if result.is_ok() && !pending.is_empty() {
                            Err("Environment changes have not been saved yet.".into())
                        } else {
                            result.clone()
                        };
                        let _ = reply.send(status);
                    }
                }
            }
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
        drop(self.tx);
        let _ = self.thread.join();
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
        let _ = self.tx.send(Job::Save(Box::new(ws.clone()), clear, save));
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
    pub fn flush(&self) -> Result<(), String> {
        let (reply, rx) = mpsc::channel();
        self.tx.send(Job::Flush(reply)).map_err(|_| STOPPED)?;
        rx.recv().map_err(|_| STOPPED)?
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

/// Remove the keyring entries of a workspace that is being deleted.
pub fn forget_secrets(workspace: &str, envs: &[Environment]) {
    let keys: Vec<_> = secrets(envs)
        .into_keys()
        .map(|id| storage::secret_key(workspace, id))
        .collect();
    if keys.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        for key in keys {
            let _ = storage::delete_secret(&key);
        }
    });
}

fn apply_secrets(
    scope: &str,
    envs: &[Environment],
    ids: BTreeSet<String>,
    callback: &impl Fn(Event),
    records: BTreeMap<String, String>,
) {
    let current = secrets(envs);
    let mut failures = false;
    let mut removed = Vec::new();
    for id in ids {
        if let Some(value) = current.get(id.as_str()).filter(|v| !v.is_empty()) {
            let value = if id.starts_with("oauth-") {
                let Some(record) = records.get(&id) else {
                    failures = true;
                    continue;
                };
                record.as_str()
            } else {
                *value
            };
            failures |= storage::set_secret(&storage::secret_key(scope, &id), value).is_err();
        } else {
            removed.push(id);
        }
    }
    // If a value was moved to a fresh ID, write the replacement first.
    if !failures {
        for id in removed {
            failures |= storage::delete_secret(&storage::secret_key(scope, &id)).is_err();
        }
    }
    if failures {
        // Values remain in UI memory. A keyring failure never enables writing
        // those values into SQLite, even on a later retry.
        callback(Event::SessionOnly);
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
