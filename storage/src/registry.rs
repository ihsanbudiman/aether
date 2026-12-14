//! The list of local workspaces and the one opened last.
//!
//! The original workspace keeps its historical location, the data directory
//! itself, so existing installations open unchanged. Every additional
//! workspace has its own directory under `workspaces/<id>/` with a separate
//! database, writer lock and saved examples. The registry file only holds
//! names; losing it never loses a workspace, because directories found on
//! disk are listed again.

use crate::{Store, data_dir};
use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

pub const DEFAULT_WORKSPACE: &str = "default";
const DEFAULT_NAME: &str = "Personal workspace";
const REGISTRY: &str = "workspaces.json";
const SUBDIR: &str = "workspaces";
const NAME_LIMIT: usize = 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceInfo {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registry {
    /// The default workspace is always first.
    pub workspaces: Vec<WorkspaceInfo>,
    /// The workspace to open at startup.
    pub last: String,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            workspaces: vec![WorkspaceInfo {
                id: DEFAULT_WORKSPACE.into(),
                name: DEFAULT_NAME.into(),
            }],
            last: DEFAULT_WORKSPACE.into(),
        }
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Trimmed display name, or an error a dialog can show as is.
pub fn workspace_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > NAME_LIMIT || name.contains(char::is_control) {
        return Err(format!(
            "Enter a workspace name between 1 and {NAME_LIMIT} characters."
        ));
    }
    Ok(name.to_owned())
}

/// The directory that holds one workspace's database and examples.
pub fn workspace_dir(id: &str) -> Result<PathBuf, String> {
    dir_in(&data_dir()?, id)
}

pub(super) fn dir_in(root: &Path, id: &str) -> Result<PathBuf, String> {
    if id == DEFAULT_WORKSPACE {
        Ok(root.to_owned())
    } else if valid_id(id) {
        Ok(root.join(SUBDIR).join(id))
    } else {
        Err("Invalid workspace reference.".into())
    }
}

/// Keyring item for a secret variable. The default workspace keeps the bare
/// variable ID so entries saved before workspaces existed still resolve;
/// others are scoped, so the same imported variable in two workspaces never
/// shares, overwrites or deletes the other's value.
pub fn secret_key(workspace: &str, id: &str) -> String {
    if workspace == DEFAULT_WORKSPACE {
        id.to_owned()
    } else {
        format!("{workspace}/{id}")
    }
}

impl Registry {
    pub fn load() -> Result<Self, String> {
        Ok(Self::load_in(&data_dir()?))
    }

    fn load_in(root: &Path) -> Self {
        let mut registry = Self::default();
        let parsed = fs::read(root.join(REGISTRY))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
        if let Some(value) = &parsed {
            for entry in value["workspaces"].as_array().into_iter().flatten() {
                let (Some(id), Some(name)) = (entry["id"].as_str(), entry["name"].as_str()) else {
                    continue;
                };
                let Ok(name) = workspace_name(name) else {
                    continue;
                };
                if id == DEFAULT_WORKSPACE {
                    registry.workspaces[0].name = name;
                } else if valid_id(id) && registry.get(id).is_none() {
                    registry.workspaces.push(WorkspaceInfo {
                        id: id.into(),
                        name,
                    });
                }
            }
        }
        // A missing or damaged registry must not hide existing workspaces.
        let mut found: Vec<String> = fs::read_dir(root.join(SUBDIR))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|id| valid_id(id) && id != DEFAULT_WORKSPACE)
            .collect();
        found.sort();
        for id in found {
            if registry.get(&id).is_none() {
                let short: String = id.chars().take(8).collect();
                registry.workspaces.push(WorkspaceInfo {
                    name: format!("Workspace {short}"),
                    id,
                });
            }
        }
        if let Some(last) = parsed.as_ref().and_then(|v| v["last"].as_str())
            && registry.get(last).is_some()
        {
            registry.last = last.into();
        }
        registry
    }

    pub fn get(&self, id: &str) -> Option<&WorkspaceInfo> {
        self.workspaces.iter().find(|w| w.id == id)
    }

    pub fn name(&self, id: &str) -> String {
        self.get(id)
            .map_or_else(|| DEFAULT_NAME.to_owned(), |w| w.name.clone())
    }

    fn save_in(&self, root: &Path) -> Result<(), String> {
        let value = json!({
            "version": 1,
            "last": self.last,
            "workspaces": self
                .workspaces
                .iter()
                .map(|w| json!({ "id": w.id, "name": w.name }))
                .collect::<Vec<_>>(),
        });
        let bytes = serde_json::to_vec_pretty(&value).map_err(|_| "Cannot save workspaces.")?;
        // Replace atomically so a crash or a second instance never sees a
        // half-written list.
        let temp = root.join(format!(".{REGISTRY}.{}", model::id()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options
            .open(&temp)
            .map_err(|e| format!("Cannot save workspaces: {e}"))?;
        let written = file.write_all(&bytes).and_then(|()| file.sync_all());
        drop(file);
        let written = written.and_then(|()| fs::rename(&temp, root.join(REGISTRY)));
        if let Err(e) = written {
            let _ = fs::remove_file(&temp);
            return Err(format!("Cannot save workspaces: {e}"));
        }
        Ok(())
    }

    fn check_unique(&self, name: &str, except: &str) -> Result<(), String> {
        if self
            .workspaces
            .iter()
            .any(|w| w.id != except && w.name.to_lowercase() == name.to_lowercase())
        {
            return Err(format!("A workspace named \"{name}\" already exists."));
        }
        Ok(())
    }
}

// The registry itself is replaced by rename. Lock a stable sibling for the
// entire read-modify-write so separate app instances cannot lose updates.
fn lock_registry(root: &Path, timeout: Duration) -> Result<crate::WriterLock, String> {
    crate::create_private_dir(root)?;
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("workspaces.lock"))
        .map_err(|e| format!("Cannot open workspace registry lock: {e}"))?;
    // Allow short overlapping writes to finish, but never wait indefinitely
    // for another instance (e.g. while it removes a large workspace).
    let deadline = Instant::now() + timeout;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(crate::WriterLock(file)),
            Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(fs::TryLockError::WouldBlock) => {
                return Err("The workspace list is busy. Try again.".into());
            }
            Err(fs::TryLockError::Error(e)) => {
                return Err(format!("Cannot lock workspace registry: {e}"));
            }
        }
    }
}

pub(super) fn lock_member(root: &Path, id: &str) -> Result<(crate::WriterLock, Registry), String> {
    let lock = lock_registry(root, Duration::from_millis(50))?;
    let registry = Registry::load_in(root);
    if registry.get(id).is_none() {
        return Err("This workspace no longer exists.".into());
    }
    Ok((lock, registry))
}

fn update<T>(
    root: &Path,
    change: impl FnOnce(&mut Registry) -> Result<T, String>,
) -> Result<T, String> {
    // Several creates/renames may each have to sync a registry replacement.
    let _lock = lock_registry(root, Duration::from_secs(1))?;
    let mut registry = Registry::load_in(root);
    let out = change(&mut registry)?;
    registry.save_in(root)?;
    Ok(out)
}

pub fn create_workspace(name: &str) -> Result<WorkspaceInfo, String> {
    create_in(&data_dir()?, name)
}

fn create_in(root: &Path, name: &str) -> Result<WorkspaceInfo, String> {
    let name = workspace_name(name)?;
    update(root, |registry| register(registry, name))
}

fn register(registry: &mut Registry, name: String) -> Result<WorkspaceInfo, String> {
    registry.check_unique(&name, "")?;
    let info = WorkspaceInfo {
        id: model::id(),
        name,
    };
    registry.workspaces.push(info.clone());
    Ok(info)
}

/// Create the startup workspace and return its writer and initial snapshot.
/// Publish the name and startup selection together only once both are ready.
pub fn create_and_open_workspace(
    name: &str,
) -> Result<(WorkspaceInfo, (Store, model::Workspace)), String> {
    create_and_open_in(&data_dir()?, name)
}

fn create_and_open_in(
    root: &Path,
    name: &str,
) -> Result<(WorkspaceInfo, (Store, model::Workspace)), String> {
    let name = workspace_name(name)?;
    let _lock = lock_registry(root, Duration::from_secs(1))?;
    let mut registry = Registry::load_in(root);
    let info = register(&mut registry, name)?;
    registry.last.clone_from(&info.id);
    let dir = dir_in(root, &info.id)?;
    crate::create_private_dir(&root.join(SUBDIR))?;
    // Only roll back a directory we exclusively created. Recovery treats
    // every valid directory as a workspace, even without a registry entry.
    #[cfg(unix)]
    let created = fs::DirBuilder::new().mode(0o700).create(&dir);
    #[cfg(not(unix))]
    let created = fs::create_dir(&dir);
    created.map_err(|e| format!("Cannot create workspace directory: {e}"))?;
    let result = (|| {
        let store = Store::open_in(&dir)?;
        let snapshot = store.load()?;
        registry.save_in(root)?;
        Ok((info, (store, snapshot)))
    })();
    if let Err(error) = &result
        && let Err(cleanup) = fs::remove_dir_all(&dir)
    {
        return Err(format!(
            "{error} Cannot remove unfinished workspace: {cleanup}"
        ));
    }
    result
}

pub fn rename_workspace(id: &str, name: &str) -> Result<String, String> {
    rename_in(&data_dir()?, id, name)
}

fn rename_in(root: &Path, id: &str, name: &str) -> Result<String, String> {
    let name = workspace_name(name)?;
    update(root, |registry| {
        registry.check_unique(&name, id)?;
        let entry = registry
            .workspaces
            .iter_mut()
            .find(|w| w.id == id)
            .ok_or("This workspace no longer exists.")?;
        entry.name.clone_from(&name);
        Ok(name)
    })
}

/// Remember the workspace to open at the next start.
pub fn set_last_workspace(id: &str) -> Result<(), String> {
    let root = data_dir()?;
    update(&root, |registry| {
        if registry.get(id).is_some() {
            registry.last = id.into();
        }
        Ok(())
    })
}

/// Permanently delete an additional workspace's directory. The caller must
/// have closed it; the default workspace can't be deleted this way.
pub fn remove_workspace(id: &str) -> Result<(), String> {
    remove_in(&data_dir()?, id)
}

fn remove_in(root: &Path, id: &str) -> Result<(), String> {
    remove_after_close_in(root, id, None::<fn()>)
}

/// Switch to the default workspace under the registry lock so no other
/// instance can edit this workspace between writer shutdown and removal.
/// The callback must not attempt another registry operation.
pub fn remove_workspace_after_close(id: &str, close: impl FnOnce()) -> Result<(), String> {
    remove_after_close_in(&data_dir()?, id, Some(close))
}

fn remove_after_close_in(
    root: &Path,
    id: &str,
    close: Option<impl FnOnce()>,
) -> Result<(), String> {
    if id == DEFAULT_WORKSPACE {
        return Err("The default workspace can't be deleted.".into());
    }
    let dir = dir_in(root, id)?;
    let (_registry_lock, original) = lock_member(root, id)?;
    // Hold its writer lock while deleting, so a workspace open in another
    // instance is refused instead of being removed underneath it.
    let lock = match OpenOptions::new()
        .write(true)
        .open(dir.join("workspace.lock"))
    {
        Ok(lock) => Some(lock),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(format!("Cannot open workspace lock: {e}")),
    };
    let claim_writer = || {
        let Some(lock) = &lock else {
            return Ok(());
        };
        lock.try_lock().map_err(|e| match e {
            fs::TryLockError::WouldBlock => {
                "This workspace is open in another instance.".to_owned()
            }
            fs::TryLockError::Error(error) => format!("Cannot lock the workspace: {error}"),
        })
    };
    // Ordinary removal has no writer to hand off. Refuse a competing
    // instance before changing the registry.
    if close.is_none() {
        claim_writer()?;
    }
    let mut registry = original.clone();
    registry.workspaces.retain(|w| w.id != id);
    if close.is_some() || registry.last == id {
        registry.last = DEFAULT_WORKSPACE.into();
    }
    registry.save_in(root)?;
    if let Some(close) = close {
        // The caller still owns the writer until the replacement succeeds.
        // The registry lock excludes registered opens across this handoff.
        close();
        if let Err(error) = claim_writer() {
            original
                .save_in(root)
                .map_err(|restore| format!("{error} {restore}"))?;
            return Err(error);
        }
    }
    match fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(format!(
            "Workspace removed from the list, but its files remain: {e}"
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_workspace_keeps_the_original_location_and_keyring_ids() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(dir_in(root.path(), DEFAULT_WORKSPACE).unwrap(), root.path());
        assert_eq!(secret_key(DEFAULT_WORKSPACE, "abc"), "abc");
        assert_eq!(secret_key("w1", "abc"), "w1/abc");
        assert_eq!(Registry::load_in(root.path()), Registry::default());
    }

    #[test]
    fn workspace_references_cannot_escape_the_data_directory() {
        let root = tempfile::tempdir().unwrap();
        for id in ["", "..", "../x", "a/b", "a b", ".hidden"] {
            assert!(dir_in(root.path(), id).is_err(), "{id:?}");
        }
        assert!(remove_in(root.path(), DEFAULT_WORKSPACE).is_err());
    }

    #[test]
    fn create_rename_and_remove_workspaces() {
        let root = tempfile::tempdir().unwrap();
        let work = create_in(root.path(), "  Work  ").unwrap();
        assert_eq!(work.name, "Work");
        assert!(create_in(root.path(), "work").is_err());
        assert!(create_in(root.path(), "").is_err());
        assert!(create_in(root.path(), &"x".repeat(61)).is_err());
        assert!(rename_in(root.path(), &work.id, "Personal Workspace").is_err());
        assert_eq!(
            rename_in(root.path(), &work.id, "Client").unwrap(),
            "Client"
        );
        assert_eq!(
            rename_in(root.path(), DEFAULT_WORKSPACE, "Mine").unwrap(),
            "Mine"
        );

        let registry = Registry::load_in(root.path());
        assert_eq!(registry.workspaces.len(), 2);
        assert_eq!(registry.name(DEFAULT_WORKSPACE), "Mine");
        assert_eq!(registry.name(&work.id), "Client");

        // Workspaces hold separate databases and locks.
        let dir = dir_in(root.path(), &work.id).unwrap();
        let mut one = Store::open_in(&dir).unwrap();
        let other = Store::open_in(root.path()).unwrap();
        let ws = model::Workspace {
            timeout: 7,
            ..Default::default()
        };
        one.save(&ws).unwrap();
        assert_ne!(other.load().unwrap().timeout, 7);

        // An open workspace is never deleted underneath its writer.
        assert!(remove_in(root.path(), &work.id).is_err());
        drop(one);
        remove_in(root.path(), &work.id).unwrap();
        assert!(!dir.exists());
        assert_eq!(Registry::load_in(root.path()).workspaces.len(), 1);
    }

    #[test]
    fn failed_create_does_not_reserve_the_name_or_leave_a_recovered_workspace() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let dirs = root.join(SUBDIR);
        fs::write(&dirs, b"unrelated").unwrap();
        let error = create_and_open_in(root, "Work").err().unwrap();
        assert!(error.contains("Cannot create workspace directory"));
        assert_eq!(fs::read(&dirs).unwrap(), b"unrelated");
        assert_eq!(Registry::load_in(root), Registry::default());
        fs::remove_file(&dirs).unwrap();

        // Fail the final rename after SQLite has initialized the directory.
        fs::create_dir(root.join(REGISTRY)).unwrap();
        let error = create_and_open_in(root, "Work").err().unwrap();
        assert!(error.contains("Cannot save workspaces"));
        assert_eq!(fs::read_dir(&dirs).unwrap().count(), 0);
        assert_eq!(Registry::load_in(root), Registry::default());
        fs::remove_dir(root.join(REGISTRY)).unwrap();

        let (info, (writer, snapshot)) = create_and_open_in(root, " Work ").unwrap();
        let registry = Registry::load_in(root);
        assert_eq!(registry.last, info.id);
        assert_eq!(registry.name(&info.id), "Work");
        assert_eq!(snapshot.timeout, writer.load().unwrap().timeout);
        assert!(
            Store::open_registered(root, &info.id)
                .err()
                .unwrap()
                .contains("another instance")
        );
        assert!(create_and_open_in(root, "work").is_err());
        assert_eq!(Registry::load_in(root), registry);
    }

    #[test]
    fn failed_registry_replacement_keeps_the_original_writer() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let (info, (mut writer, snapshot)) = create_and_open_in(root, "Work").unwrap();
        let path = root.join(REGISTRY);
        let backup = root.join("backup");
        fs::rename(&path, &backup).unwrap();
        fs::create_dir(&path).unwrap();
        let error =
            remove_after_close_in(root, &info.id, Some(|| panic!("premature close"))).unwrap_err();
        assert!(error.contains("Cannot save workspaces"));
        fs::remove_dir(&path).unwrap();
        fs::rename(&backup, &path).unwrap();
        assert_eq!(Registry::load_in(root).last, info.id);
        assert!(
            Store::open_registered(root, &info.id)
                .err()
                .unwrap()
                .contains("another instance")
        );
        writer.save(&snapshot).unwrap();
    }

    #[test]
    fn competing_writer_preserves_registration_and_startup_selection() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let (info, (_writer, _)) = create_and_open_in(root, "Work").unwrap();
        let before = fs::read(root.join(REGISTRY)).unwrap();
        assert!(
            remove_in(root, &info.id)
                .unwrap_err()
                .contains("another instance")
        );
        assert_eq!(fs::read(root.join(REGISTRY)).unwrap(), before);
        // Even a caller that fails to release the writer cannot remove it.
        assert!(
            remove_after_close_in(root, &info.id, Some(|| {}))
                .unwrap_err()
                .contains("another instance")
        );
        assert_eq!(fs::read(root.join(REGISTRY)).unwrap(), before);
        assert!(dir_in(root, &info.id).unwrap().is_dir());
    }

    #[test]
    fn simultaneous_workspace_creations_preserve_every_name() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let start = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            for i in 0..8 {
                let start = &start;
                scope.spawn(move || {
                    start.wait();
                    let name = format!("Project {i}");
                    if i % 2 == 0 {
                        create_in(root, &name).unwrap();
                    } else {
                        create_and_open_in(root, &name).unwrap();
                    }
                });
            }
        });
        let registry = Registry::load_in(root);
        assert_eq!(registry.workspaces.len(), 9);
        for i in 0..8 {
            let name = format!("Project {i}");
            assert!(registry.workspaces.iter().any(|w| w.name == name));
        }
    }

    #[test]
    fn concurrent_rename_and_create_preserve_both_updates() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let work = create_in(root, "Work").unwrap();
        let start = std::sync::Barrier::new(2);
        let other = std::thread::scope(|scope| {
            scope.spawn(|| {
                start.wait();
                rename_in(root, &work.id, "Renamed").unwrap();
            });
            start.wait();
            create_in(root, "Other").unwrap()
        });
        let registry = Registry::load_in(root);
        assert_eq!(registry.name(&work.id), "Renamed");
        assert_eq!(registry.name(&other.id), "Other");
    }

    #[test]
    fn busy_registry_refuses_an_update_before_the_other_instance_releases_it() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let lock = lock_registry(root, Duration::ZERO).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                let _ = tx.send(create_in(root, "Busy"));
            });
            // Release even if a regression reintroduces an unbounded wait.
            let result = rx.recv_timeout(Duration::from_secs(2));
            drop(lock);
            assert!(result.unwrap().unwrap_err().contains("busy"));
        });
        assert_eq!(Registry::load_in(root), Registry::default());
        create_in(root, "Try again").unwrap();
    }

    #[test]
    fn deletion_excludes_open_from_writer_close_until_files_are_gone() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let id = create_in(root, "Work").unwrap().id;
        let writer = Store::open_registered(root, &id).unwrap();
        remove_after_close_in(
            root,
            &id,
            Some(|| {
                drop(writer);
                let error = Store::open_registered(root, &id).err().unwrap();
                assert!(error.contains("busy"));
            }),
        )
        .unwrap();
        let error = Store::open_registered(root, &id).err().unwrap();
        assert!(error.contains("no longer exists"));
        assert!(!dir_in(root, &id).unwrap().exists());
        assert!(Registry::load_in(root).get(&id).is_none());
    }

    #[test]
    fn workspaces_on_disk_survive_a_lost_registry() {
        let root = tempfile::tempdir().unwrap();
        let work = create_in(root.path(), "Work").unwrap();
        drop(Store::open_in(&dir_in(root.path(), &work.id).unwrap()).unwrap());
        fs::write(root.path().join(REGISTRY), b"{ not json").unwrap();
        let registry = Registry::load_in(root.path());
        assert_eq!(registry.workspaces.len(), 2);
        assert!(registry.name(&work.id).starts_with("Workspace "));
        assert_eq!(registry.last, DEFAULT_WORKSPACE);
    }
}
