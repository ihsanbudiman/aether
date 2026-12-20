//! Transactional snapshots for local workspaces, one Store per workspace.
//! Keep each Store on the storage worker. Keyring operations are explicit and
//! never happen implicitly as part of a database load or save.

#![forbid(unsafe_code)]

mod history;
mod registry;
pub use history::Change;
#[cfg_attr(target_os = "macos", path = "keychain.rs")]
mod secrets;
pub use registry::{
    DEFAULT_WORKSPACE, Registry, WorkspaceInfo, create_and_open_workspace, create_linked_workspace,
    create_workspace, remove_workspace, remove_workspace_after_close, rename_workspace, secret_key,
    set_last_workspace, workspace_dir, workspace_link, workspace_name,
};
pub use secrets::{delete_secret, find_secret, get_secret, set_secret};

use model::Workspace;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use std::env;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

const DB_NAME: &str = "workspace.sqlite3";
const HISTORY_LIMIT: usize = 500;

pub struct Revision {
    pub saved_at: i64,
    pub request: model::Request,
}

pub struct Checkpoint {
    pub tab: String,
    pub request: model::Request,
    pub omitted: bool,
}

pub struct Store {
    // One exclusive writer. A cleared key can never be reused by this session.
    retired: std::collections::HashSet<String>,
    db: Connection,
    _writer_lock: WriterLock,
    directory: PathBuf,
}

// Drop after the database. A child process may briefly hold a duplicate of
// the open file during startup, delaying a close-only unlock on Unix.
struct WriterLock(File);

impl Drop for WriterLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub fn data_dir() -> Result<PathBuf, String> {
    let path = |key| {
        env::var_os(key)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    };
    if let Some(dir) = path("RUNE_API_DATA_DIR") {
        return Ok(dir);
    }
    #[cfg(windows)]
    return path("LOCALAPPDATA")
        .filter(|p| p.is_absolute())
        .map(|dir| dir.join("rune-api"))
        .ok_or_else(|| "Set RUNE_API_DATA_DIR or LOCALAPPDATA to save the workspace.".into());

    #[cfg(not(windows))]
    path("XDG_DATA_HOME")
        .filter(|p| p.is_absolute())
        .or_else(|| path("HOME").map(|p| p.join(".local/share")))
        .map(|dir| dir.join("rune-api"))
        .ok_or_else(|| "Set RUNE_API_DATA_DIR, XDG_DATA_HOME or HOME to save the workspace.".into())
}

fn db_error(error: rusqlite::Error) -> String {
    format!("Workspace database error: {error}")
}

fn create_private_dir(dir: &Path) -> Result<(), String> {
    let mut dirs = DirBuilder::new();
    dirs.recursive(true);
    #[cfg(unix)]
    dirs.mode(0o700);
    dirs.create(dir)
        .map_err(|e| format!("Cannot create workspace directory: {e}"))
}

impl Store {
    /// Open one workspace by its registry ID and take its writer lock.
    pub fn open(workspace: &str) -> Result<Self, String> {
        Self::open_registered(&data_dir()?, workspace)
    }

    fn open_registered(root: &Path, id: &str) -> Result<Self, String> {
        let dir = registry::dir_in(root, id)?;
        // A stale menu must never recreate a deleted directory. Hand off
        // from the registry lock to the writer lock before touching SQLite.
        let lock = {
            let (_registry_lock, _) = registry::lock_member(root, id)?;
            Self::lock_in(&dir)?
        };
        Self::open_locked(&dir, lock)
    }

    /// Open a workspace directory directly, outside the data directory.
    /// For tests and tools that use a temporary directory.
    pub fn open_dir(dir: &Path) -> Result<Self, String> {
        Self::open_in(dir)
    }

    fn open_in(dir: &Path) -> Result<Self, String> {
        Self::open_locked(dir, Self::lock_in(dir)?)
    }

    fn lock_in(dir: &Path) -> Result<WriterLock, String> {
        create_private_dir(dir)?;

        // SQLite serializes transactions, but two whole-workspace editors
        // could otherwise overwrite each other's changes between transactions.
        // Keep this independent of SQLite's own locks on the database file.
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("workspace.lock"))
            .map_err(|e| format!("Cannot open workspace lock: {e}"))?;
        lock.try_lock().map_err(|e| match e {
            std::fs::TryLockError::WouldBlock => {
                "This workspace is already open in another instance.".to_owned()
            }
            std::fs::TryLockError::Error(error) => format!("Cannot lock the workspace: {error}"),
        })?;

        Ok(WriterLock(lock))
    }

    fn open_locked(dir: &Path, lock: WriterLock) -> Result<Self, String> {
        // The override may be an existing shared directory. Create the database
        // itself with private permissions before SQLite opens it.
        let path = database_path(dir);
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        options.mode(0o600);
        if let Err(e) = options.open(&path)
            && e.kind() != ErrorKind::AlreadyExists
        {
            return Err(format!("Cannot create workspace database: {e}"));
        }
        let mut db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(db_error)?;
        // Overwrite freed SQLite cells, including values the user previously
        // saved as ordinary text and has since marked as secret.
        db.pragma_update(None, "secure_delete", true)
            .map_err(db_error)?;
        let version = schema_version(&db)?;
        if matches!(version, 1 | 2) {
            history::backup(&db, dir, version)?;
        }
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        match version {
            0 => tx
                .execute_batch(
                    "CREATE TABLE workspace (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    snapshot TEXT NOT NULL CHECK (json_valid(snapshot))
                ) STRICT;",
                )
                .map_err(db_error)?,
            1..=3 => (),
            other => return Err(format!("Unsupported workspace database version {other}.")),
        }
        if version < 2 {
            tx.execute_batch(
                "CREATE TABLE checkpoints (
                tab TEXT PRIMARY KEY, draft TEXT NOT NULL CHECK(json_valid(draft)),
                omitted INTEGER NOT NULL CHECK(omitted IN (0,1))
            ) STRICT;",
            )
            .map_err(db_error)?;
        }
        if version < 3 {
            history::upgrade(&tx, version)?;
        }
        tx.commit().map_err(db_error)?;
        Ok(Self {
            retired: Default::default(),
            db,
            _writer_lock: lock,
            directory: dir.to_owned(),
        })
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn load(&self) -> Result<Workspace, String> {
        Ok(read_snapshot(&self.db)?.unwrap_or_else(|| {
            let mut workspace = Workspace::default();
            history::ensure_folder_ids(&mut workspace, None);
            workspace
        }))
    }

    /// Local link metadata and outbox. Only commit_sync writes this row.
    pub fn sync_state(&self) -> Result<Option<String>, String> {
        read_sync_state(&self.db)
    }

    pub fn checkpoint(&mut self, tab: &str, draft: &model::Request) -> Result<(), String> {
        if self.retired.contains(tab) {
            return Ok(());
        }
        let safe = draft.recovery_copy();
        if !safe.unsafe_fields().is_empty() {
            return Err("Could not sanitize this draft for recovery.".into());
        }
        let json = serde_json::to_string(&safe).map_err(|_| "Cannot serialize the draft.")?;
        self.db
            .execute(
                "INSERT INTO checkpoints(tab,draft,omitted) VALUES (?1,?2,?3)
            ON CONFLICT(tab) DO UPDATE SET draft=excluded.draft, omitted=excluded.omitted",
                rusqlite::params![tab, json, safe != *draft],
            )
            .map_err(db_error)?;
        Ok(())
    }

    pub fn checkpoints(&self) -> Result<Vec<Checkpoint>, String> {
        let mut statement = self
            .db
            .prepare("SELECT tab,draft,omitted FROM checkpoints ORDER BY rowid")
            .map_err(db_error)?;
        let mut rows = statement.query([]).map_err(db_error)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(db_error)? {
            let json: String = row.get(1).map_err(db_error)?;
            out.push(Checkpoint {
                tab: row.get(0).map_err(db_error)?,
                request: serde_json::from_str(&json)
                    .map_err(|_| "Could not read a recovery draft.")?,
                omitted: row.get(2).map_err(db_error)?,
            });
        }
        Ok(out)
    }

    pub fn save(&mut self, workspace: &Workspace) -> Result<(), String> {
        self.commit(workspace, &[])
    }

    pub fn revisions(&self, id: &str) -> Result<Vec<Revision>, String> {
        let mut stmt = self
            .db
            .prepare("SELECT saved_at,draft FROM revisions WHERE request_id=?1 ORDER BY seq DESC")
            .map_err(db_error)?;
        let mut rows = stmt.query([id]).map_err(db_error)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(db_error)? {
            let json: String = row.get(1).map_err(db_error)?;
            out.push(Revision {
                saved_at: row.get(0).map_err(db_error)?,
                request: serde_json::from_str(&json).map_err(|_| "Cannot read request history.")?,
            });
        }
        Ok(out)
    }

    pub fn commit(&mut self, workspace: &Workspace, clear: &[String]) -> Result<(), String> {
        self.commit_saves(workspace, clear, &[])
    }

    pub fn commit_saves(
        &mut self,
        workspace: &Workspace,
        clear: &[String],
        saves: &[String],
    ) -> Result<(), String> {
        self.commit_snapshot(workspace, clear, saves, None)
    }

    /// The caller supplies a validated, credential-free JSON link state. Store
    /// it verbatim in the same transaction as the snapshot and change log.
    pub fn commit_sync(
        &mut self,
        workspace: &Workspace,
        clear: &[String],
        saves: &[String],
        state: &str,
    ) -> Result<(), String> {
        self.commit_snapshot(workspace, clear, saves, Some(state))
    }

    fn commit_snapshot(
        &mut self,
        workspace: &Workspace,
        clear: &[String],
        saves: &[String],
        state: Option<&str>,
    ) -> Result<(), String> {
        // Validate before constructing a snapshot. Never emit request contents
        // into an error or pass any marked secret to the SQLite connection.
        if workspace
            .requests
            .iter()
            .chain(workspace.trash.iter().flat_map(|entry| &entry.requests))
            .any(|r| !r.unsafe_fields().is_empty() || workspace.pending_purge.contains(&r.id))
            || workspace
                .folder_auth
                .values()
                .chain(
                    workspace
                        .trash
                        .iter()
                        .flat_map(|entry| entry.folder_auth.values()),
                )
                .any(|a| !a.valid())
        {
            return Err("Replace literal credentials with secret variables before saving.".into());
        }
        if !workspace.sidebar.is_finite() || !workspace.split.is_finite() {
            return Err("Invalid workspace pane size.".into());
        }
        let mut snapshot = workspace.clone();
        strip_secrets(&mut snapshot);
        snapshot
            .history
            .truncate(if snapshot.remember { HISTORY_LIMIT } else { 0 });
        let tx = self.db.transaction().map_err(db_error)?;
        let old = read_snapshot(&tx)?;
        history::ensure_folder_ids(&mut snapshot, old.as_ref());
        history::record(&tx, old.as_ref(), &snapshot, saves)?;
        write_snapshot(&tx, &snapshot)?;
        if let Some(state) = state {
            // Never transfer an existing queue or private cache to another
            // account, even after a disconnect. Other fields remain opaque.
            let changed = tx.execute(
                "INSERT INTO sync_state(id,state) VALUES(1,?1)
                 ON CONFLICT(id) DO UPDATE SET state=excluded.state
                 WHERE sync_state.state IS NULL OR
                    json_extract(sync_state.state,'$.origin','$.instance_id','$.member_id','$.workspace_id') =
                    json_extract(excluded.state,'$.origin','$.instance_id','$.member_id','$.workspace_id')",
                [state],
            )
            .map_err(db_error)?;
            if changed != 1 {
                return Err(
                    "The workspace link has changed. Reconnect to the original account.".into(),
                );
            }
        }
        for tab in clear {
            tx.execute("DELETE FROM checkpoints WHERE tab=?1", [tab])
                .map_err(db_error)?;
        }
        tx.commit().map_err(db_error)?;
        self.retired.extend(clear.iter().cloned());
        Ok(())
    }
}

fn database_path(dir: &Path) -> PathBuf {
    // macOS aliases /var and /tmp under /private. Expand only these system
    // paths so SQLite NOFOLLOW still rejects links inside the workspace.
    #[cfg(target_os = "macos")]
    if dir.starts_with("/var") || dir.starts_with("/tmp") {
        return Path::new("/private")
            .join(dir.strip_prefix("/").unwrap())
            .join(DB_NAME);
    }
    dir.join(DB_NAME)
}

fn schema_version(db: &Connection) -> Result<i64, String> {
    db.query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(db_error)
}

fn read_sync_state(db: &Connection) -> Result<Option<String>, String> {
    db.query_row("SELECT state FROM sync_state WHERE id=1", [], |row| {
        row.get(0)
    })
    .map_err(db_error)
}

fn read_snapshot(db: &Connection) -> Result<Option<Workspace>, String> {
    let snapshot: Option<String> = db
        .query_row("SELECT snapshot FROM workspace WHERE id=1", [], |row| {
            row.get(0)
        })
        .optional()
        .map_err(db_error)?;
    snapshot
        .map(|json| {
            let mut workspace = serde_json::from_str(&json).map_err(
                |_| "Cannot read the saved workspace. The original data has been retained.",
            )?;
            strip_secrets(&mut workspace);
            Ok(workspace)
        })
        .transpose()
}

fn write_snapshot(db: &Connection, snapshot: &Workspace) -> Result<(), String> {
    let json = serde_json::to_string(snapshot).map_err(|_| "Cannot serialize the workspace.")?;
    db.execute(
        "INSERT INTO workspace (id, snapshot) VALUES (1, ?1)
         ON CONFLICT(id) DO UPDATE SET snapshot = excluded.snapshot",
        [json],
    )
    .map_err(db_error)?;
    Ok(())
}

fn strip_secrets(workspace: &mut Workspace) {
    for r in workspace.requests.iter_mut().chain(
        workspace
            .trash
            .iter_mut()
            .flat_map(|entry| &mut entry.requests),
    ) {
        r.discard_inactive();
    }
    for env in &mut workspace.environments {
        for variable in &mut env.variables {
            if variable.secret {
                variable.value.clear();
            }
        }
    }
}

#[cfg(test)]
mod tests;
