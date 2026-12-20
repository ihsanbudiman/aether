//! The change log is independent of send history and the current item tree.
use super::{Store, database_path, db_error, read_snapshot, schema_version, write_snapshot};
use model::{FolderAuth, FolderDetails, Request, Workspace};
use rusqlite::{Connection, OpenFlags, params};
use std::collections::{BTreeMap, HashSet};
use std::fs::OpenOptions;
use std::path::Path;

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

#[derive(Clone)]
pub struct Change {
    pub seq: i64,
    pub saved_at: i64,
    pub item_id: String,
    pub action: String,
    pub name: String,
    pub request: Option<Request>,
}

impl Store {
    /// Record only the action. Example names, IDs and contents stay out of history.
    pub fn record_example(&mut self, action: &str) -> Result<(), String> {
        if !matches!(action, "Created" | "Edited" | "Deleted") {
            return Err("Invalid saved example action.".into());
        }
        Item::metadata("example", "Saved example").insert(&self.db, action, false, None)
    }

    /// Use the last sequence on a page as the exclusive cursor for the next.
    pub fn changes(&self, before: Option<i64>, limit: usize) -> Result<Vec<Change>, String> {
        let mut stmt = self
            .db
            .prepare(
                "SELECT seq,saved_at,item_id,action,name,draft FROM change_history
             WHERE seq < ?1 ORDER BY seq DESC LIMIT ?2",
            )
            .map_err(db_error)?;
        let mut rows = stmt
            .query(params![
                before.unwrap_or(i64::MAX),
                i64::try_from(limit).unwrap_or(i64::MAX)
            ])
            .map_err(db_error)?;
        let mut changes = Vec::new();
        while let Some(row) = rows.next().map_err(db_error)? {
            let draft: Option<String> = row.get(5).map_err(db_error)?;
            changes.push(Change {
                seq: row.get(0).map_err(db_error)?,
                saved_at: row.get(1).map_err(db_error)?,
                item_id: row.get(2).map_err(db_error)?,
                action: row.get(3).map_err(db_error)?,
                name: row.get(4).map_err(db_error)?,
                request: draft
                    .as_deref()
                    .map(serde_json::from_str)
                    .transpose()
                    .map_err(|_| "Cannot read request history.")?,
            });
        }
        Ok(changes)
    }
}

// VACUUM INTO includes committed pages even when a journal is present. Never
// replace an earlier backup, including one left by an interrupted upgrade.
pub(super) fn backup(db: &Connection, dir: &Path, version: i64) -> Result<(), String> {
    let path =
        database_path(dir).with_file_name(format!("workspace-v{version}-{}.sqlite3", model::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let file = options
        .open(&path)
        .map_err(|e| format!("Cannot create workspace backup: {e}"))?;
    db.execute(
        "VACUUM INTO ?1",
        [path.to_str().ok_or("Invalid workspace backup path.")?],
    )
    .map_err(db_error)?;
    file.sync_all()
        .map_err(|e| format!("Cannot save workspace backup: {e}"))?;
    let copy = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(db_error)?;
    let check: String = copy
        .query_row("PRAGMA quick_check", [], |row| row.get(0))
        .map_err(db_error)?;
    if check != "ok" || schema_version(&copy)? != version {
        return Err("Cannot verify the workspace backup.".into());
    }
    Ok(())
}

pub(super) fn upgrade(db: &Connection, version: i64) -> Result<(), String> {
    db.execute_batch(
        "CREATE TABLE sync_state (
            id INTEGER PRIMARY KEY CHECK(id=1), state TEXT CHECK(state IS NULL OR json_valid(state))
         ) STRICT;
         INSERT INTO sync_state(id,state) VALUES(1,NULL);
         CREATE TABLE change_history (
            seq INTEGER PRIMARY KEY AUTOINCREMENT, saved_at INTEGER NOT NULL DEFAULT (unixepoch()),
            item_type TEXT NOT NULL, item_id TEXT NOT NULL, action TEXT NOT NULL,
            author TEXT NOT NULL DEFAULT 'Local', name TEXT NOT NULL, parent_id TEXT,
            revision INTEGER, draft TEXT CHECK(draft IS NULL OR json_valid(draft)),
            explicit_save INTEGER NOT NULL DEFAULT 0 CHECK(explicit_save IN (0,1))
         ) STRICT;
         CREATE INDEX change_history_item ON change_history(item_id,seq);",
    )
    .map_err(db_error)?;
    let mut expected = 0i64;
    if version == 2 {
        expected = db
            .query_row("SELECT count(*) FROM revisions", [], |row| row.get(0))
            .map_err(db_error)?;
        let mut stmt = db
            .prepare(
                "SELECT request_id,revision,saved_at,draft FROM revisions ORDER BY saved_at,rowid",
            )
            .map_err(db_error)?;
        let mut rows = stmt.query([]).map_err(db_error)?;
        while let Some(row) = rows.next().map_err(db_error)? {
            let json: String = row.get(3).map_err(db_error)?;
            let mut request: Request =
                serde_json::from_str(&json).map_err(|_| "Cannot upgrade request history.")?;
            request.id = row.get(0).map_err(db_error)?;
            request.revision = u64::try_from(row.get::<_, i64>(1).map_err(db_error)?)
                .map_err(|_| "Invalid revision number.")?;
            let saved_at: i64 = row.get(2).map_err(db_error)?;
            Item::request(&request, None, false).insert(db, "Saved", true, Some(saved_at))?;
        }
    }
    if let Some(mut workspace) = read_snapshot(db)? {
        ensure_folder_ids(&mut workspace, None);
        for item in items(&workspace)?.values() {
            if !item.has_history(db)? {
                item.insert(db, "Baseline", false, None)?;
                expected += 1;
            }
        }
        write_snapshot(db, &workspace)?;
    }
    let actual: i64 = db
        .query_row("SELECT count(*) FROM change_history", [], |row| row.get(0))
        .map_err(db_error)?;
    if actual != expected {
        return Err("Cannot verify the workspace history upgrade.".into());
    }
    if version == 2 {
        db.execute_batch("ALTER TABLE revisions RENAME TO revisions_v2;")
            .map_err(db_error)?;
    }
    // Keep the existing request versions query without storing a second copy
    // of every new save. The sequence, not a restored revision, defines order.
    db.execute_batch(
        "CREATE VIEW revisions AS SELECT item_id AS request_id, revision, saved_at, draft, seq
         FROM change_history WHERE explicit_save=1;
         PRAGMA user_version=3;",
    )
    .map_err(db_error)
}

// Early snapshots can omit IDs, even on implicit ancestors of a request.
// Reuse the old ID when a caller still holds such an in-memory snapshot.
pub(super) fn ensure_folder_ids(ws: &mut Workspace, old: Option<&Workspace>) {
    let missing = old.map(|prior| {
        prior
            .folder_ids
            .iter()
            .filter(|(path, _)| ws.folder_ids.get(*path).is_none_or(String::is_empty))
            .collect::<Vec<_>>()
    });
    model::sharing::ensure_ids(ws);
    for (path, id) in missing.into_iter().flatten() {
        if let Some(generated) = ws.folder_ids.get_mut(path) {
            generated.clone_from(id);
        }
    }
    for entry in &mut ws.trash {
        let prior = old.and_then(|w| w.trash.iter().find(|e| e.id == entry.id));
        for p in entry
            .folders
            .iter()
            .chain(&entry.root)
            .chain(entry.folder_details.keys())
            .chain(entry.folder_auth.keys())
        {
            entry.folder_ids.entry(p.clone()).or_insert_with(|| {
                prior
                    .and_then(|e| e.folder_ids.get(p))
                    .or_else(|| old.and_then(|w| w.folder_ids.get(p)))
                    .cloned()
                    .unwrap_or_else(model::id)
            });
        }
    }
}

struct Item<'a> {
    kind: &'static str,
    id: &'a str,
    name: &'a str,
    parent: Option<&'a String>,
    trashed: bool,
    request: Option<&'a Request>,
    details: Option<&'a FolderDetails>,
    auth: Option<&'a FolderAuth>,
}

impl<'a> Item<'a> {
    fn request(r: &'a Request, parent: Option<&'a String>, trashed: bool) -> Self {
        Self {
            kind: "request",
            id: &r.id,
            name: &r.name,
            parent,
            trashed,
            request: Some(r),
            details: None,
            auth: None,
        }
    }

    fn metadata(kind: &'static str, name: &'a str) -> Self {
        Self {
            kind,
            id: kind,
            name,
            parent: None,
            trashed: false,
            request: None,
            details: None,
            auth: None,
        }
    }

    fn has_history(&self, db: &Connection) -> Result<bool, String> {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM change_history WHERE item_id=?1 AND item_type=?2)",
            [self.id, self.kind],
            |row| row.get(0),
        )
        .map_err(db_error)
    }

    fn insert(
        &self,
        db: &Connection,
        action: &str,
        explicit: bool,
        time: Option<i64>,
    ) -> Result<(), String> {
        let mut revision = None;
        let mut draft = None;
        if let Some(r) = self.request {
            revision = Some(i64::try_from(r.revision).map_err(|_| "Invalid revision number.")?);
        }
        if let Some(r) = self.request
            && !matches!(action, "Deleted" | "Purged")
        {
            // Apply the same credential checks to old revisions and new saves.
            let mut safe = r.clone();
            safe.discard_inactive();
            if !safe.unsafe_fields().is_empty() {
                safe = safe.recovery_copy();
                if !safe.unsafe_fields().is_empty() {
                    return Err("Cannot safely store request history.".into());
                }
            }
            draft = Some(
                serde_json::to_string(&safe).map_err(|_| "Cannot serialize request history.")?,
            );
        }
        db.prepare_cached("INSERT INTO change_history(saved_at,item_type,item_id,action,name,parent_id,revision,draft,explicit_save)
            VALUES(coalesce(?1,unixepoch()),?2,?3,?4,?5,?6,?7,?8,?9)").map_err(db_error)?
            .execute(params![time,self.kind,self.id,action,self.name,self.parent,revision,draft,explicit]).map_err(db_error)?;
        Ok(())
    }

    fn action(&self, prior: &Self) -> Option<&'static str> {
        if self.trashed != prior.trashed {
            return Some(if self.trashed { "Deleted" } else { "Restored" });
        }
        if let (Some(r), Some(previous)) = (self.request, prior.request) {
            // A Save can increment revision without changing content. Folder
            // paths also change when an ancestor moves, unlike the parent ID.
            if r != previous {
                let mut normalized = previous.clone();
                normalized.revision = r.revision;
                normalized.name.clone_from(&r.name);
                normalized.folder.clone_from(&r.folder);
                if normalized != *r {
                    return Some("Edited");
                }
            }
        }
        if self.parent != prior.parent {
            return Some("Moved");
        }
        if self.name != prior.name {
            return Some("Renamed");
        }
        if self.auth != prior.auth || self.details != prior.details {
            return Some("Edited");
        }
        None
    }
}

type Items<'a> = BTreeMap<(bool, &'a str), Item<'a>>;

fn items(ws: &Workspace) -> Result<Items<'_>, String> {
    let mut out = BTreeMap::new();
    let mut expected = 0;
    let active = (
        false,
        &ws.folder_ids,
        &ws.folder_details,
        &ws.folder_auth,
        &ws.requests,
    );
    let trash = ws.trash.iter().map(|t| {
        (
            true,
            &t.folder_ids,
            &t.folder_details,
            &t.folder_auth,
            &t.requests,
        )
    });
    for (trashed, ids, details, auth, requests) in std::iter::once(active).chain(trash) {
        expected += ids.len() + requests.len();
        let lookup = |path: &str| ids.get(path).or_else(|| ws.folder_ids.get(path));
        for (path, id) in ids {
            let (parent, name) = path
                .rsplit_once('/')
                .map_or((None, path.as_str()), |(p, n)| (lookup(p), n));
            out.insert(
                (false, id.as_str()),
                Item {
                    kind: if path.contains('/') {
                        "folder"
                    } else {
                        "collection"
                    },
                    id,
                    name,
                    parent,
                    trashed,
                    request: None,
                    details: details.get(path),
                    auth: auth.get(path),
                },
            );
        }
        for r in requests {
            out.insert(
                (true, r.id.as_str()),
                Item::request(r, lookup(&r.folder), trashed),
            );
        }
    }
    if expected != out.len() {
        return Err("Duplicate item IDs in the workspace. Cannot save change history.".into());
    }
    Ok(out)
}

pub(super) fn record(
    db: &Connection,
    old: Option<&Workspace>,
    ws: &Workspace,
    saves: &[String],
) -> Result<(), String> {
    let mut prior = old.map(items).transpose()?.unwrap_or_default();
    let defaults;
    let previous = match old {
        Some(saved) => saved,
        None => {
            defaults = Workspace::default();
            &defaults
        }
    };
    if previous.environments != ws.environments {
        Item::metadata("environment", "Environments and variables")
            .insert(db, "Edited", false, None)?;
    }
    if previous.preferences != ws.preferences
        || previous.remember != ws.remember
        || previous.timeout != ws.timeout
        || previous.selected != ws.selected
    {
        Item::metadata("settings", "Workspace settings").insert(db, "Edited", false, None)?;
    }
    let explicit: HashSet<_> = saves.iter().map(String::as_str).collect();
    for (key, item) in items(ws)? {
        let action = match prior.remove(&key) {
            Some(previous) => item.action(&previous),
            None if item.trashed => Some("Deleted"),
            None if item.has_history(db)? => Some("Restored"),
            None => Some("Created"),
        };
        if let Some(action) = action {
            let version = item.request.is_some()
                && explicit.contains(item.id)
                && matches!(action, "Created" | "Edited" | "Restored");
            item.insert(db, action, version, None)?;
        }
    }
    for item in prior.into_values() {
        let action = if item.trashed { "Purged" } else { "Deleted" };
        item.insert(db, action, false, None)?;
    }
    Ok(())
}
