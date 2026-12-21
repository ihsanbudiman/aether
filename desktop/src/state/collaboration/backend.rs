//! One durable queue per local copy. Keys live outside the workspace database.
use model::{Workspace, sharing};
use serde::{Deserialize, Serialize};
use shared::{
    AccountKey, Assignment, CreatedKey, LoginRequest, Role, SetupRequest, SharedItem, SharedScheme,
    WorkspaceAccess, WorkspaceMember,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicU64, Ordering},
};
use sync_client::{Choice, Client, Queue};

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Link {
    pub origin: String,
    pub instance_id: String,
    pub member_id: String,
    #[serde(default)]
    pub member_name: String,
    #[serde(default)]
    pub member_email: String,
    pub workspace_id: String,
    pub name: String,
    pub role: Role,
    #[serde(default = "default_viewer_role")]
    pub default_role: Role,
    #[serde(default)]
    pub is_admin: bool,
    pub queue: Queue,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unreviewed: BTreeMap<String, Option<SharedItem>>,
    pub last_sync: i64,
    pub detached: bool,
    #[serde(default)]
    pub forgotten: bool,
    pub locked: bool,
    pub generation: String,
}

fn default_viewer_role() -> Role {
    Role::Viewer
}

#[derive(Clone, Debug)]
pub(crate) struct AuthError {
    pub message: String,
    pub code: Option<&'static str>,
}

impl AuthError {
    pub fn message(message: String) -> Self {
        Self {
            message,
            code: None,
        }
    }
}

impl From<sync_client::Error> for AuthError {
    fn from(error: sync_client::Error) -> Self {
        Self {
            message: error.to_string(),
            code: error.code(),
        }
    }
}

impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

#[derive(Clone)]
pub(super) struct Selection {
    pub origin: String,
    pub key: String,
    pub instance_id: String,
    pub server_name: String,
    pub member_id: String,
    pub member_name: String,
    pub member_email: String,
    pub is_server_admin: bool,
    pub must_change_password: bool,
    pub session: bool,
    pub workspaces: Vec<Assignment>,
    pub selected: BTreeSet<String>,
}

impl std::fmt::Debug for Selection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Selection")
            .field("origin", &self.origin)
            .field("key", &"<redacted>")
            .field("instance_id", &self.instance_id)
            .field("server_name", &self.server_name)
            .field("member_id", &self.member_id)
            .field("member_name", &self.member_name)
            .field("member_email", &self.member_email)
            .field("is_server_admin", &self.is_server_admin)
            .field("must_change_password", &self.must_change_password)
            .field("session", &self.session)
            .field("workspaces", &self.workspaces)
            .field("selected", &self.selected)
            .finish()
    }
}

fn account(origin: &str, instance: &str, member: &str) -> String {
    use ring::digest::{SHA256, digest};
    let input = format!("{origin}\n{instance}\n{member}");
    let mut id = String::from("server:");
    for byte in digest(&SHA256, input.as_bytes()).as_ref() {
        use std::fmt::Write;
        write!(&mut id, "{byte:02x}").unwrap();
    }
    id
}

impl Selection {
    pub fn account(&self) -> String {
        account(&self.origin, &self.instance_id, &self.member_id)
    }

    pub fn discover(origin: String, key: String, expected: Option<String>) -> Result<Self, String> {
        let client = Client::new(&origin, &key, expected.as_deref()).map_err(|e| e.to_string())?;
        let memberships = client.memberships().map_err(|e| e.to_string())?;
        Ok(Self {
            origin,
            key,
            instance_id: client.info.instance_id,
            server_name: client.info.name.clone(),
            member_id: memberships.member_id,
            member_name: memberships.member_name,
            member_email: memberships.member_email,
            is_server_admin: memberships.is_server_admin,
            must_change_password: memberships.must_change_password,
            session: false,
            selected: memberships
                .workspaces
                .iter()
                .map(|w| w.id.clone())
                .collect(),
            workspaces: memberships.workspaces,
        })
    }

    pub fn login_password(
        origin: String,
        email: String,
        password: String,
        otp: Option<String>,
        expected: Option<String>,
    ) -> Result<Self, AuthError> {
        let req = LoginRequest {
            email,
            password,
            otp,
        };
        let (info, session) = Client::login(&origin, expected.as_deref(), &req)?;
        let client = Client::new(&origin, &session.token, Some(&info.instance_id))
            .map_err(|e| AuthError::message(e.to_string()))?;
        let memberships = client
            .memberships()
            .map_err(|e| AuthError::message(e.to_string()))?;
        let selected = memberships
            .workspaces
            .iter()
            .map(|w| w.id.clone())
            .collect();
        Ok(Self {
            origin,
            key: session.token,
            instance_id: info.instance_id,
            server_name: info.name,
            member_id: memberships.member_id,
            member_name: memberships.member_name,
            member_email: if memberships.member_email.is_empty() {
                session.member_email
            } else {
                memberships.member_email
            },
            is_server_admin: memberships.is_server_admin || session.is_server_admin,
            must_change_password: memberships.must_change_password || session.must_change_password,
            session: true,
            workspaces: memberships.workspaces,
            selected,
        })
    }

    pub fn setup_server(
        origin: String,
        email: String,
        name: Option<String>,
        password: String,
        server_name: Option<String>,
    ) -> Result<Self, String> {
        let req = SetupRequest {
            email,
            name,
            password,
            server_name,
        };
        let (info, session) = Client::setup(&origin, &req).map_err(|e| e.to_string())?;
        let client = Client::new(&origin, &session.token, Some(&info.instance_id))
            .map_err(|e| e.to_string())?;
        let memberships = client.memberships().map_err(|e| e.to_string())?;
        let selected = memberships
            .workspaces
            .iter()
            .map(|w| w.id.clone())
            .collect();
        Ok(Self {
            origin,
            key: session.token,
            instance_id: info.instance_id,
            server_name: info.name,
            member_id: memberships.member_id,
            member_name: memberships.member_name,
            member_email: if memberships.member_email.is_empty() {
                session.member_email
            } else {
                memberships.member_email
            },
            is_server_admin: memberships.is_server_admin || session.is_server_admin,
            must_change_password: memberships.must_change_password || session.must_change_password,
            session: true,
            workspaces: memberships.workspaces,
            selected,
        })
    }

    pub fn change_password(
        &self,
        current: &str,
        new: &str,
        otp: Option<&str>,
    ) -> Result<(), AuthError> {
        let client = Client::new(&self.origin, &self.key, Some(&self.instance_id))
            .map_err(|e| AuthError::message(e.to_string()))?;
        client
            .change_password(current, new, otp)
            .map_err(AuthError::from)
    }

    pub fn account_record(&self) -> ServerAccount {
        ServerAccount {
            origin: self.origin.clone(),
            instance_id: self.instance_id.clone(),
            server_name: self.server_name.clone(),
            member_id: self.member_id.clone(),
            member_name: self.member_name.clone(),
            member_email: self.member_email.clone(),
            is_server_admin: self.is_server_admin,
            must_change_password: self.must_change_password,
            session: self.session,
            announced: self.workspaces.iter().map(|w| w.id.clone()).collect(),
        }
    }

    pub fn add(
        &self,
        assignment: &Assignment,
        existing: Option<&str>,
    ) -> Result<(storage::WorkspaceInfo, Link), String> {
        let client = Client::new(&self.origin, &self.key, Some(&self.instance_id))
            .map_err(|e| e.to_string())?;
        let memberships = client.memberships().map_err(|e| e.to_string())?;
        let current = memberships
            .workspaces
            .iter()
            .find(|a| a.id == assignment.id && memberships.member_id == self.member_id)
            .ok_or("The account or workspace access changed. Connect again.")?;
        if let Some(id) = existing {
            let mut store = storage::Store::open(id)?;
            let mut link = Link::load(&store)?.ok_or("The workspace link is missing.")?;
            if link.account() != self.account() || link.workspace_id != current.id {
                return Err("The workspace link changed. Connect again.".into());
            }
            link.detached = false;
            link.forgotten = false;
            link.locked = false;
            link.role = current.role;
            link.default_role = current.default_role;
            link.is_admin = current.is_admin;
            link.name.clone_from(&current.name);
            link.member_name.clone_from(&memberships.member_name);
            link.member_email.clone_from(&memberships.member_email);
            link.changed();
            let ws = store.load()?;
            store.commit_sync(&ws, &[], &[], &link.encode()?)?;
            return Ok((
                storage::WorkspaceInfo {
                    id: id.into(),
                    name: link.name.clone(),
                },
                link,
            ));
        }
        let snapshot = client.snapshot(&current.id).map_err(|e| e.to_string())?;
        let queue = Queue::from_snapshot(snapshot)?;
        let mut ws = Workspace::default();
        let link = Link {
            origin: self.origin.clone(),
            instance_id: self.instance_id.clone(),
            member_id: self.member_id.clone(),
            member_name: memberships.member_name.clone(),
            member_email: memberships.member_email.clone(),
            workspace_id: current.id.clone(),
            name: current.name.clone(),
            role: current.role,
            default_role: current.default_role,
            is_admin: current.is_admin,
            queue,
            unreviewed: BTreeMap::new(),
            last_sync: chrono::Utc::now().timestamp(),
            detached: false,
            forgotten: false,
            locked: false,
            generation: model::id(),
        };
        link.apply(&mut ws)?;
        let info = storage::create_linked_workspace(&current.name, &ws, &link.encode()?)?;
        Ok((info, link))
    }
}

const SERVERS_FILE: &str = "servers.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ServerAccount {
    pub origin: String,
    pub instance_id: String,
    pub server_name: String,
    pub member_id: String,
    pub member_name: String,
    pub member_email: String,
    pub is_server_admin: bool,
    pub must_change_password: bool,
    #[serde(default)]
    pub session: bool,
    #[serde(default)]
    pub announced: Vec<String>,
}

impl ServerAccount {
    pub fn account_key(&self) -> String {
        account(&self.origin, &self.instance_id, &self.member_id)
    }

    pub fn load_accounts() -> Vec<Self> {
        load_accounts()
    }

    pub fn save_accounts_versioned(generation: u64, accounts: &[Self]) -> Result<(), String> {
        save_accounts_versioned(generation, accounts)
    }

    pub fn open_assignment(
        &self,
        key: &str,
        assignment: &Assignment,
        existing: Option<&str>,
    ) -> Result<(storage::WorkspaceInfo, Link), String> {
        let client =
            Client::new(&self.origin, key, Some(&self.instance_id)).map_err(|e| e.to_string())?;
        let memberships = client.memberships().map_err(|e| e.to_string())?;
        let current = memberships
            .workspaces
            .iter()
            .find(|a| a.id == assignment.id)
            .ok_or("The account or workspace access changed. Connect again.")?;
        if let Some(id) = existing {
            let mut store = storage::Store::open(id)?;
            let mut link = Link::load(&store)?.ok_or("The workspace link is missing.")?;
            if link.account() != self.account_key() || link.workspace_id != current.id {
                return Err("The workspace link changed. Connect again.".into());
            }
            link.detached = false;
            link.forgotten = false;
            link.locked = false;
            link.role = current.role;
            link.default_role = current.default_role;
            link.is_admin = current.is_admin;
            link.name.clone_from(&current.name);
            link.member_name.clone_from(&memberships.member_name);
            link.member_email.clone_from(&memberships.member_email);
            link.changed();
            let ws = store.load()?;
            store.commit_sync(&ws, &[], &[], &link.encode()?)?;
            return Ok((
                storage::WorkspaceInfo {
                    id: id.into(),
                    name: link.name.clone(),
                },
                link,
            ));
        }
        let snapshot = client.snapshot(&current.id).map_err(|e| e.to_string())?;
        let queue = Queue::from_snapshot(snapshot)?;
        let mut ws = Workspace::default();
        let link = Link {
            origin: self.origin.clone(),
            instance_id: self.instance_id.clone(),
            member_id: self.member_id.clone(),
            member_name: memberships.member_name.clone(),
            member_email: memberships.member_email.clone(),
            workspace_id: current.id.clone(),
            name: current.name.clone(),
            role: current.role,
            default_role: current.default_role,
            is_admin: current.is_admin,
            queue,
            unreviewed: BTreeMap::new(),
            last_sync: chrono::Utc::now().timestamp(),
            detached: false,
            forgotten: false,
            locked: false,
            generation: model::id(),
        };
        link.apply(&mut ws)?;
        let info = storage::create_linked_workspace(&current.name, &ws, &link.encode()?)?;
        Ok((info, link))
    }

    pub fn create_collection(
        &self,
        key: &str,
        name: &str,
        default_role: Role,
    ) -> Result<(storage::WorkspaceInfo, Link, Assignment), String> {
        let client =
            Client::new(&self.origin, key, Some(&self.instance_id)).map_err(|e| e.to_string())?;
        let assignment = client
            .create_workspace(name, default_role)
            .map_err(|e| e.to_string())?;
        let (info, link) = self.open_assignment(key, &assignment, None)?;
        Ok((info, link, assignment))
    }

    pub fn list_keys(&self, key: &str) -> Result<Vec<AccountKey>, String> {
        let client =
            Client::new(&self.origin, key, Some(&self.instance_id)).map_err(|e| e.to_string())?;
        client.list_keys().map_err(|e| e.to_string())
    }

    pub fn create_key(
        &self,
        key: &str,
        label: Option<&str>,
        days: Option<i64>,
    ) -> Result<CreatedKey, String> {
        let client =
            Client::new(&self.origin, key, Some(&self.instance_id)).map_err(|e| e.to_string())?;
        client.create_key(label, days).map_err(|e| e.to_string())
    }

    pub fn revoke_key(&self, key: &str, id: &str) -> Result<(), String> {
        let client =
            Client::new(&self.origin, key, Some(&self.instance_id)).map_err(|e| e.to_string())?;
        client.revoke_key(id).map_err(|e| e.to_string())
    }

    pub fn change_password(
        &self,
        key: &str,
        current: &str,
        new: &str,
        otp: Option<&str>,
    ) -> Result<(), AuthError> {
        let client = Client::new(&self.origin, key, Some(&self.instance_id))
            .map_err(|e| AuthError::message(e.to_string()))?;
        client
            .change_password(current, new, otp)
            .map_err(AuthError::from)
    }

    pub fn workspace_access(&self, key: &str, workspace: &str) -> Result<WorkspaceAccess, String> {
        let client =
            Client::new(&self.origin, key, Some(&self.instance_id)).map_err(|e| e.to_string())?;
        client
            .workspace_access(workspace)
            .map_err(|e| e.to_string())
    }

    pub fn update_default_role(
        &self,
        key: &str,
        workspace: &str,
        default_role: Role,
    ) -> Result<Assignment, String> {
        let client =
            Client::new(&self.origin, key, Some(&self.instance_id)).map_err(|e| e.to_string())?;
        client
            .update_workspace(workspace, None, Some(default_role))
            .map_err(|e| e.to_string())
    }

    pub fn invite_member(
        &self,
        key: &str,
        workspace: &str,
        email: &str,
        role: Option<Role>,
    ) -> Result<WorkspaceMember, String> {
        let client =
            Client::new(&self.origin, key, Some(&self.instance_id)).map_err(|e| e.to_string())?;
        client
            .invite_member(workspace, email, role)
            .map_err(|e| e.to_string())
    }

    pub fn update_member_role(
        &self,
        key: &str,
        workspace: &str,
        member_id: &str,
        role: Option<Role>,
    ) -> Result<WorkspaceMember, String> {
        let client =
            Client::new(&self.origin, key, Some(&self.instance_id)).map_err(|e| e.to_string())?;
        client
            .update_member_role(workspace, member_id, role)
            .map_err(|e| e.to_string())
    }

    pub fn remove_member(&self, key: &str, workspace: &str, member_id: &str) -> Result<(), String> {
        let client =
            Client::new(&self.origin, key, Some(&self.instance_id)).map_err(|e| e.to_string())?;
        client
            .remove_member(workspace, member_id)
            .map_err(|e| e.to_string())
    }
}

pub(super) fn load_accounts_in(root: &Path) -> Vec<ServerAccount> {
    std::fs::read(root.join(SERVERS_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub(super) static ACCOUNTS_WRITE_LOCK: Mutex<()> = Mutex::new(());
static ACCOUNTS_GENERATION: AtomicU64 = AtomicU64::new(0);
static ACCOUNTS_WRITTEN: AtomicU64 = AtomicU64::new(0);
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub(super) fn next_accounts_generation() -> u64 {
    ACCOUNTS_GENERATION.fetch_add(1, Ordering::Relaxed) + 1
}

pub(super) fn save_accounts_in(root: &Path, accounts: &[ServerAccount]) -> Result<(), String> {
    std::fs::create_dir_all(root).map_err(|_| "Cannot save connected servers.".to_owned())?;
    let bytes = serde_json::to_vec_pretty(accounts)
        .map_err(|_| "Cannot encode connected servers.".to_owned())?;
    let unique = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temporary = root.join(format!(
        "{SERVERS_FILE}.tmp.{}.{unique}",
        std::process::id()
    ));
    if std::fs::write(&temporary, bytes).is_err() {
        let _ = std::fs::remove_file(&temporary);
        return Err("Cannot save connected servers.".to_owned());
    }
    if std::fs::rename(&temporary, root.join(SERVERS_FILE)).is_err() {
        let _ = std::fs::remove_file(&temporary);
        return Err("Cannot save connected servers.".to_owned());
    }
    Ok(())
}

pub(super) fn load_accounts() -> Vec<ServerAccount> {
    storage::data_dir()
        .map(|dir| load_accounts_in(&dir))
        .unwrap_or_default()
}

pub(super) fn save_accounts_versioned(
    generation: u64,
    accounts: &[ServerAccount],
) -> Result<(), String> {
    let _guard = ACCOUNTS_WRITE_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if generation < ACCOUNTS_WRITTEN.load(Ordering::Relaxed) {
        return Ok(());
    }
    let dir = storage::data_dir()?;
    save_accounts_in(&dir, accounts)?;
    ACCOUNTS_WRITTEN.store(generation, Ordering::Relaxed);
    Ok(())
}

impl Link {
    pub fn decode(raw: &str) -> Result<Self, String> {
        let link: Self = serde_json::from_str(raw)
            .map_err(|_| "Cannot read workspace link. Sync is disabled.")?;
        if sync_client::origin(&link.origin)? != link.origin {
            return Err("Invalid saved server address.".into());
        }
        Ok(link)
    }
    pub fn load(store: &storage::Store) -> Result<Option<Self>, String> {
        store.sync_state()?.as_deref().map(Self::decode).transpose()
    }
    pub fn encode(&self) -> Result<String, String> {
        serde_json::to_string(self).map_err(|_| "Cannot save link and pending changes.".into())
    }
    pub fn account(&self) -> String {
        account(&self.origin, &self.instance_id, &self.member_id)
    }
    pub fn changed(&mut self) {
        self.generation = model::id();
    }
    pub fn label(&self) -> String {
        let host = self
            .origin
            .strip_prefix("https://")
            .or_else(|| self.origin.strip_prefix("http://"))
            .unwrap_or(&self.origin);
        format!("{host} / {}", self.name)
    }
    pub fn writable(&self) -> bool {
        self.role == Role::Editor && !self.detached && !self.locked
    }
    pub fn client(&self, key: &str) -> Result<Client, String> {
        if self.detached {
            return Err("This workspace is disconnected.".into());
        }
        Client::new(&self.origin, key, Some(&self.instance_id)).map_err(|e| e.to_string())
    }

    pub fn apply(&self, ws: &mut Workspace) -> Result<(), String> {
        Self::apply_items(ws, &self.queue.items())
    }

    pub(super) fn apply_items(
        ws: &mut Workspace,
        items: &BTreeMap<String, SharedItem>,
    ) -> Result<(), String> {
        if items.keys().any(|id| ws.pending_purge.contains(id)) {
            return Err("Finish local Trash cleanup before restoring this item.".into());
        }
        sharing::apply(ws, items)?;
        // Do not let a later tab or settings save enqueue a lossy projection.
        if sharing::project(ws)? != *items {
            return Err("Cannot represent the downloaded templates safely.".into());
        }
        Ok(())
    }

    pub fn stage(&mut self, ws: &mut Workspace) -> Result<bool, String> {
        sharing::ensure_ids(ws);
        let desired = sharing::project(ws)?;
        let previous = self.queue.items();
        if desired == previous {
            return Ok(false);
        }
        if !self.writable() {
            return Err("Read-only workspace. Keep changes as a private draft.".into());
        }
        self.queue.enqueue(&desired)?;
        for (id, item) in &desired {
            if previous.get(id) == Some(item) {
                continue;
            }
            let reverted = matches!(
                self.unreviewed.get(id),
                Some(Some(trusted)) if !sharing::needs_review(trusted, item)
            );
            if reverted {
                self.unreviewed.remove(id);
            }
        }
        self.changed();
        Ok(true)
    }

    pub fn review_resolution(
        &mut self,
        id: &str,
        before: Option<&SharedItem>,
        after: Option<&SharedItem>,
        merge: bool,
    ) {
        if merge {
            self.unreviewed.remove(id);
        } else {
            review_change(&mut self.unreviewed, id, before, after);
        }
    }

    pub fn history(&self, key: &str, before: Option<u64>) -> Result<Vec<shared::Revision>, String> {
        let client = self.client(key)?;
        let m = client.memberships().map_err(|e| e.to_string())?;
        if m.member_id != self.member_id || !m.workspaces.iter().any(|a| a.id == self.workspace_id)
        {
            return Err("Workspace access has changed.".into());
        }
        client
            .revisions(&self.workspace_id, before)
            .map_err(|e| e.to_string())
    }

    /// Refresh access and this item's precondition without sending a write or
    /// replacing the base of unrelated pending saves.
    pub fn review_current(
        &self,
        key: &str,
        id: &str,
        version: Option<u64>,
    ) -> Result<bool, String> {
        let client = self.client(key)?;
        let m = client.memberships().map_err(|e| e.to_string())?;
        if m.member_id != self.member_id
            || !m
                .workspaces
                .iter()
                .any(|a| a.id == self.workspace_id && a.role == self.role)
        {
            return Ok(false);
        }
        match client.item(&self.workspace_id, id) {
            Ok(entry) => Ok(version == Some(entry.version)),
            Err(e) if e.status() == Some(404) && version.is_none() => {
                // A never-created item and a missing workspace can both return 404.
                let snapshot = client
                    .snapshot(&self.workspace_id)
                    .map_err(|e| e.to_string())?;
                Ok(!snapshot.items.iter().any(|i| i.id == id))
            }
            Err(e) if matches!(e.status(), Some(403 | 404)) => Ok(false),
            Err(e) => Err(e.to_string()),
        }
    }

    /// The caller commits this copy only if its original generation still owns the queue.
    pub fn exchange(&mut self, key: &str) -> Result<shared::Memberships, String> {
        let client = self.client(key)?;
        let m = client.memberships().map_err(|e| e.to_string())?;
        let Some(access) = m
            .workspaces
            .iter()
            .find(|a| a.id == self.workspace_id && m.member_id == self.member_id)
        else {
            self.locked = true;
            self.changed();
            self.member_name.clone_from(&m.member_name);
            self.member_email.clone_from(&m.member_email);
            return Ok(m);
        };
        let access_changed = self.locked
            || self.role != access.role
            || self.name != access.name
            || self.member_name != m.member_name
            || self.member_email != m.member_email
            || self.is_admin != access.is_admin
            || self.default_role != access.default_role;
        self.locked = false;
        self.role = access.role;
        self.default_role = access.default_role;
        self.is_admin = access.is_admin;
        self.name.clone_from(&access.name);
        self.member_name.clone_from(&m.member_name);
        self.member_email.clone_from(&m.member_email);
        let mut before = None;
        // A receipt can unblock a child folder or the next explicit save of
        // the same request. Keep the per-exchange limit across all rounds.
        let mut remaining = 32;
        while self.writable() && remaining > 0 {
            let ready = self.queue.ready_batch(remaining);
            if ready.is_empty() {
                break;
            }
            before.get_or_insert_with(|| self.queue.items());
            remaining -= ready.len();
            for op in ready {
                match client.send(&self.workspace_id, &op) {
                    Ok(receipt) => self.queue.acknowledge(&op, receipt)?,
                    Err(e) if matches!(e.status(), Some(409 | 413 | 422 | 400)) => {
                        self.queue.blocked(&op)?;
                    }
                    Err(e) if e.status() == Some(412) => {
                        match client.item(&self.workspace_id, &op.id) {
                            Ok(latest) => self.queue.conflict(&op, latest)?,
                            Err(e) if e.status() == Some(404) => self.queue.blocked(&op)?,
                            Err(e) => return Err(e.to_string()),
                        }
                    }
                    Err(e) if e.status() == Some(403) => {
                        self.role = Role::Viewer;
                        break;
                    }
                    Err(e) if e.status() == Some(404) => {
                        self.locked = true;
                        self.changed();
                        return Ok(m);
                    }
                    Err(e) => return Err(e.to_string()),
                }
            }
        }
        let known = self.queue.pulled();
        match client.snapshot_if_changed(&self.workspace_id, known) {
            Ok(Some(snapshot)) => {
                before.get_or_insert_with(|| self.queue.items());
                self.queue.pull(snapshot)?;
            }
            Ok(None) => (),
            Err(e) if matches!(e.status(), Some(403 | 404)) => {
                self.locked = true;
                self.changed();
                return Ok(m);
            }
            Err(e) => return Err(e.to_string()),
        }
        // A conditional poll with no edits or access changes only updates the
        // in-memory timestamp. Keep the committed generation and any open reviews.
        if let Some(before) = before {
            review_between(&mut self.unreviewed, &before, &self.queue.items());
            self.changed();
        } else if access_changed {
            self.changed();
        }
        self.last_sync = chrono::Utc::now().timestamp();
        Ok(m)
    }

    pub fn resolve_reviewed(&mut self, id: &str, choice: Choice) -> Result<(), String> {
        let before = self.queue.items().get(id).cloned();
        let merge = matches!(&choice, Choice::Merge(_));
        self.queue.resolve(id, choice)?;
        let after = self.queue.items().get(id).cloned();
        self.review_resolution(id, before.as_ref(), after.as_ref(), merge);
        Ok(())
    }
}

fn review_change(
    unreviewed: &mut BTreeMap<String, Option<SharedItem>>,
    id: &str,
    before: Option<&SharedItem>,
    after: Option<&SharedItem>,
) {
    if let Some(trusted) = unreviewed.get(id) {
        let clear = matches!(
            (trusted, after),
            (Some(trusted), Some(current)) if !sharing::needs_review(trusted, current)
        );
        if clear {
            unreviewed.remove(id);
        }
        return;
    }
    let Some(after) = after else {
        return;
    };
    match before {
        Some(before) if sharing::needs_review(before, after) => {
            unreviewed.insert(id.to_owned(), Some(before.clone()));
        }
        None if !after.is_folder() || after.auth.scheme != SharedScheme::Inherit => {
            unreviewed.insert(id.to_owned(), None);
        }
        _ => (),
    }
}

pub(super) fn review_between(
    unreviewed: &mut BTreeMap<String, Option<SharedItem>>,
    before: &BTreeMap<String, SharedItem>,
    after: &BTreeMap<String, SharedItem>,
) {
    for (id, current) in after {
        review_change(unreviewed, id, before.get(id), Some(current));
    }
    // Trash and recovery can still reopen a deleted ID. Keep its block without
    // retaining a second copy of the old request body in every future snapshot.
    for (id, baseline) in unreviewed {
        if !after.contains_key(id) {
            *baseline = None;
        }
    }
}
