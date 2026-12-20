//! One durable queue per local copy. Keys live outside the workspace database.
use model::{Workspace, sharing};
use serde::{Deserialize, Serialize};
use shared::{Assignment, Role, SharedItem, SharedScheme};
use std::collections::{BTreeMap, BTreeSet};
use sync_client::{Choice, Client, Queue};

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Link {
    pub origin: String,
    pub instance_id: String,
    pub member_id: String,
    #[serde(default)]
    pub member_name: String,
    pub workspace_id: String,
    pub name: String,
    pub role: Role,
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

pub(super) struct Selection {
    pub origin: String,
    pub key: String,
    pub instance_id: String,
    pub member_id: String,
    pub member_name: String,
    pub workspaces: Vec<Assignment>,
    pub selected: BTreeSet<String>,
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
            member_id: memberships.member_id,
            member_name: memberships.member_name,
            selected: memberships
                .workspaces
                .iter()
                .map(|w| w.id.clone())
                .collect(),
            workspaces: memberships.workspaces,
        })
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
            link.role = current.role.clone();
            link.name.clone_from(&current.name);
            link.member_name.clone_from(&memberships.member_name);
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
            workspace_id: current.id.clone(),
            name: current.name.clone(),
            role: current.role.clone(),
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
    pub fn exchange(&mut self, key: &str) -> Result<(), String> {
        let client = self.client(key)?;
        let m = client.memberships().map_err(|e| e.to_string())?;
        let Some(access) = m
            .workspaces
            .iter()
            .find(|a| a.id == self.workspace_id && m.member_id == self.member_id)
        else {
            self.locked = true;
            self.changed();
            return Ok(());
        };
        let access_changed = self.locked
            || self.role != access.role
            || self.name != access.name
            || self.member_name != m.member_name;
        self.locked = false;
        self.role = access.role.clone();
        self.name.clone_from(&access.name);
        self.member_name.clone_from(&m.member_name);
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
                        return Ok(());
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
                return Ok(());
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
        Ok(())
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
