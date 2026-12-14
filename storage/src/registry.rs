//! The list of local workspaces and the one opened last.
//!
//! The original workspace keeps its historical location, the data directory
//! itself, so existing installations open unchanged. Every additional
//! workspace has its own directory under `workspaces/<id>/` with a separate
//! database, writer lock and saved examples. The registry file only holds
//! names; losing it never loses a workspace, because directories found on
//! disk are listed again.

use crate::data_dir;
use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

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

fn dir_in(root: &Path, id: &str) -> Result<PathBuf, String> {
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
        fs::create_dir_all(root).map_err(|e| format!("Cannot create data directory: {e}"))?;
        // Replace atomically so a crash or a second instance never sees a
        // half-written list.
        let temp = root.join(format!(".{REGISTRY}.{}", std::process::id()));
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        options.mode(0o600);
        let written = options
            .open(&temp)
            .and_then(|mut file| file.write_all(&bytes).and_then(|()| file.sync_all()))
            .and_then(|()| fs::rename(&temp, root.join(REGISTRY)));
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

/// Each change re-reads the file so concurrent instances that work in
/// different workspaces do not drop each other's entries.
fn update<T>(
    root: &Path,
    change: impl FnOnce(&mut Registry) -> Result<T, String>,
) -> Result<T, String> {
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
    update(root, |registry| {
        registry.check_unique(&name, "")?;
        let info = WorkspaceInfo {
            id: model::id(),
            name,
        };
        registry.workspaces.push(info.clone());
        Ok(info)
    })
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
    if id == DEFAULT_WORKSPACE {
        return Err("The default workspace can't be deleted.".into());
    }
    let dir = dir_in(root, id)?;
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
    if let Some(lock) = &lock {
        lock.try_lock().map_err(|e| match e {
            fs::TryLockError::WouldBlock => {
                "This workspace is open in another instance.".to_owned()
            }
            fs::TryLockError::Error(error) => format!("Cannot lock the workspace: {error}"),
        })?;
    }
    update(root, |registry| {
        registry.workspaces.retain(|w| w.id != id);
        if registry.last == id {
            registry.last = DEFAULT_WORKSPACE.into();
        }
        Ok(())
    })?;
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
    use crate::Store;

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
