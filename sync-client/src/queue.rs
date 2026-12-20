use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};
use shared::{Action, Mutation, Receipt, SharedItem, Snapshot, VersionedItem};
use uuid::Uuid;

use crate::{check_entry, check_item, delta::rebase};

#[derive(Clone)]
pub struct Operation {
    pub id: String,
    pub mutation: Mutation,
    pub version: Option<u64>,
}

#[derive(Clone)]
pub struct Conflict {
    operation_id: String,
    pub id: String,
    pub base: Option<SharedItem>,
    /// The proposed result of this save alone, including unrelated team edits.
    pub local: Option<SharedItem>,
    pub server: Option<SharedItem>,
    pub remaining: usize,
    pub server_version: Option<u64>,
    pub author: String,
    pub saved_at: i64,
    pub saves: Vec<PendingSave>,
}

#[derive(Clone)]
pub struct PendingSave {
    pub saved_at: i64,
    pub base: Option<SharedItem>,
    pub item: Option<SharedItem>,
}

pub enum Choice {
    Server,
    Mine,
    Merge(Box<SharedItem>),
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Queue {
    revision: u64,
    server: BTreeMap<String, VersionedItem>,
    order: u64,
    pending: BTreeMap<String, VecDeque<Save>>,
    #[serde(default)]
    pulled: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Save {
    operation_id: String,
    #[serde(default)]
    saved_at: i64,
    order: u64,
    base: Option<SharedItem>,
    item: Option<SharedItem>,
    state: State,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
enum State {
    Pending,
    Review,
    // New saves must still wait for review until this choice is acknowledged.
    Approved,
}

#[derive(PartialEq)]
enum Dependency {
    Ready,
    Waiting,
    Blocked,
}

impl Queue {
    pub fn from_snapshot(snapshot: Snapshot) -> Result<Self, String> {
        let mut queue = Self::default();
        queue.pull(snapshot)?;
        Ok(queue)
    }

    fn current(&self, id: &str) -> Option<&SharedItem> {
        self.server.get(id)?.item.as_ref()
    }

    fn confirmed(&self) -> BTreeMap<String, SharedItem> {
        self.server
            .iter()
            .filter_map(|(id, entry)| entry.item.as_ref().map(|item| (id.clone(), item.clone())))
            .collect()
    }

    pub fn items(&self) -> BTreeMap<String, SharedItem> {
        let mut items = self.confirmed();
        for (id, saves) in &self.pending {
            let mut result = items.remove(id);
            for save in saves {
                result = if save.state == State::Review {
                    rebase(save.base.as_ref(), save.item.as_ref(), result.as_ref())
                        .unwrap_or_else(|_| save.item.clone())
                } else {
                    save.item.clone()
                };
            }
            if let Some(item) = result {
                items.insert(id.clone(), item);
            }
        }
        if check_tree(items.values()).is_ok() {
            return items;
        }
        // An orphan, cycle or name collision must not hide unrelated work. Fall back to
        // the confirmed tree and project only safe edits. The lane retains every save.
        let mut visible = self.confirmed();
        if check_tree(visible.values()).is_err() {
            // A single-item conflict read can precede the full snapshot of its parents.
            visible.clear();
        }
        let mut changes: BTreeSet<_> = items
            .keys()
            .chain(visible.keys())
            .filter(|id| items.get(*id) != visible.get(*id))
            .cloned()
            .collect();
        loop {
            let count = changes.len();
            changes.retain(|id| {
                let old = visible.remove(id);
                if let Some(item) = items.get(id) {
                    visible.insert(id.clone(), item.clone());
                }
                if check_tree(visible.values()).is_ok() {
                    return false;
                }
                visible.remove(id);
                if let Some(old) = old {
                    visible.insert(id.clone(), old);
                }
                true
            });
            if changes.len() == count || changes.is_empty() {
                return visible;
            }
        }
    }

    /// One local save. Validate the whole change before adding any part of it.
    pub fn enqueue(&mut self, desired: &BTreeMap<String, SharedItem>) -> Result<(), String> {
        let previous = self.items();
        for (id, item) in desired {
            if previous.get(id) != Some(item) {
                check_item(id, item)?;
                check_kind(previous.get(id), item)?;
            }
        }
        check_tree(desired.values())?;
        let order = self
            .order
            .checked_add(1)
            .ok_or("Too many workspace changes.")?;
        let removed = previous.keys().filter(|id| !desired.contains_key(*id));
        for id in desired.keys().chain(removed) {
            let item = desired.get(id);
            if previous.get(id) == item {
                continue;
            }
            let lane = self.pending.entry(id.clone()).or_default();
            let review = lane.front().is_some_and(|s| s.state != State::Pending);
            lane.push_back(Save {
                saved_at: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs() as i64,
                operation_id: Uuid::new_v4().to_string(),
                order,
                base: previous.get(id).cloned(),
                item: item.cloned(),
                state: if review {
                    State::Review
                } else {
                    State::Pending
                },
            });
            self.order = order;
        }
        Ok(())
    }

    /// The worker retries eligible writes before pulling, so a lost receipt can be replayed.
    pub fn pull(&mut self, snapshot: Snapshot) -> Result<(), String> {
        check_snapshot(&snapshot)?;
        let next: BTreeMap<_, _> = snapshot
            .items
            .into_iter()
            .map(|e| (e.id.clone(), e))
            .collect();
        if snapshot.revision < self.revision
            || self
                .server
                .iter()
                .any(|(id, old)| next.get(id).is_none_or(|new| stale(old, new)))
        {
            return Err("The workspace snapshot is incomplete or out of date.".into());
        }
        for (id, lane) in &mut self.pending {
            if self.server.get(id).map(|e| e.version) != next.get(id).map(|e| e.version) {
                for save in lane {
                    save.state = State::Review;
                }
            }
        }
        self.revision = snapshot.revision;
        self.pulled = Some(snapshot.revision);
        self.server = next;
        self.check_dependencies();
        Ok(())
    }

    pub fn pulled(&self) -> Option<u64> {
        self.pulled
    }

    pub fn pending(&self) -> usize {
        self.pending.values().map(VecDeque::len).sum()
    }

    pub fn status(&self, id: &str) -> Option<&'static str> {
        let save = self.pending.get(id)?.front()?;
        Some(if save.state == State::Review {
            "Conflict"
        } else {
            "Pending"
        })
    }

    pub fn ready(&self) -> Vec<Operation> {
        self.ready_batch(usize::MAX)
    }

    pub fn ready_batch(&self, limit: usize) -> Vec<Operation> {
        self.pending
            .iter()
            .filter_map(|(id, lane)| {
                let save = lane.front()?;
                if save.state == State::Review || self.dependency(id, save) != Dependency::Ready {
                    return None;
                }
                Some(self.operation(id, save))
            })
            .take(limit)
            .collect()
    }

    fn operation(&self, id: &str, save: &Save) -> Operation {
        // A version belongs to one item, including a tombstone. Never use the workspace revision.
        let previous = self.server.get(id);
        let action = match (previous, &save.item) {
            (_, None) => Action::Delete,
            (None, Some(_)) => Action::Create,
            (Some(entry), Some(_)) if entry.item.is_none() => Action::Restore,
            _ => Action::Update,
        };
        Operation {
            id: id.into(),
            mutation: Mutation {
                operation_id: save.operation_id.clone(),
                action,
                item: save.item.clone(),
            },
            version: previous.map(|entry| entry.version),
        }
    }

    fn check_reply(&self, op: &Operation) -> Result<(), String> {
        let stale = "This reply does not match the pending save.";
        let head = self
            .pending
            .get(&op.id)
            .and_then(VecDeque::front)
            .ok_or(stale)?;
        let expected = self.operation(&op.id, head);
        if head.state == State::Review
            || op.version != expected.version
            || op.mutation.operation_id != expected.mutation.operation_id
            || op.mutation.action != expected.mutation.action
            || op.mutation.item != expected.mutation.item
        {
            return Err(stale.into());
        }
        Ok(())
    }

    pub fn acknowledge(&mut self, op: &Operation, receipt: Receipt) -> Result<(), String> {
        self.check_reply(op)?;
        if receipt.revision == 0
            || receipt.version == 0
            || receipt.version < op.version.unwrap_or(0)
            || (Some(receipt.version) == op.version
                && self.current(&op.id) != op.mutation.item.as_ref())
        {
            return Err("Invalid workspace save receipt.".into());
        }
        self.server.insert(
            op.id.clone(),
            VersionedItem {
                id: op.id.clone(),
                author: String::new(),
                saved_at: 0,
                version: receipt.version,
                item: op.mutation.item.clone(),
            },
        );
        self.revision = self.revision.max(receipt.revision);
        self.finish(&op.id);
        Ok(())
    }

    /// A structural 409 can block a create before the server has an item to fetch.
    pub fn blocked(&mut self, op: &Operation) -> Result<(), String> {
        self.check_reply(op)?;
        self.review(&op.id);
        Ok(())
    }

    /// Call after a failed item precondition, never for access or transport errors.
    pub fn conflict(&mut self, op: &Operation, latest: VersionedItem) -> Result<(), String> {
        self.check_reply(op)?;
        check_entry(&latest)?;
        if latest.id != op.id
            || self
                .server
                .get(&op.id)
                .is_some_and(|old| stale(old, &latest))
        {
            return Err("This item does not match the requested version.".into());
        }
        let identical = latest.item == op.mutation.item;
        self.server.insert(op.id.clone(), latest);
        if identical {
            self.finish(&op.id);
        } else {
            self.review(&op.id);
        }
        Ok(())
    }

    fn finish(&mut self, id: &str) {
        if let Some(lane) = self.pending.get_mut(id) {
            lane.pop_front();
            if lane.is_empty() {
                self.pending.remove(id);
            }
        }
    }

    fn review(&mut self, id: &str) {
        if let Some(lane) = self.pending.get_mut(id) {
            for save in lane {
                save.state = State::Review;
            }
        }
    }

    /// An unrelated background sync must not invalidate an open merge editor.
    pub fn same_review(&self, conflict: &Conflict) -> bool {
        self.server.get(&conflict.id).map(|e| e.version) == conflict.server_version
            && self
                .pending
                .get(&conflict.id)
                .and_then(VecDeque::front)
                .is_some_and(|head| {
                    head.state == State::Review && head.operation_id == conflict.operation_id
                })
    }

    pub fn conflict_count(&self) -> usize {
        self.pending
            .values()
            .filter(|lane| lane.front().is_some_and(|s| s.state == State::Review))
            .count()
    }

    pub fn conflicts(&self) -> Vec<Conflict> {
        self.pending
            .iter()
            .filter_map(|(id, lane)| {
                let save = lane.front()?;
                if save.state != State::Review {
                    return None;
                }
                let server = self.current(id);
                Some(Conflict {
                    operation_id: save.operation_id.clone(),
                    id: id.clone(),
                    base: save.base.clone(),
                    local: rebase(save.base.as_ref(), save.item.as_ref(), server)
                        .unwrap_or_else(|_| save.item.clone()),
                    server: server.cloned(),
                    remaining: lane.len(),
                    server_version: self.server.get(id).map(|e| e.version),
                    author: self
                        .server
                        .get(id)
                        .map(|e| e.author.clone())
                        .unwrap_or_default(),
                    saved_at: self.server.get(id).map_or(0, |e| e.saved_at),
                    saves: lane
                        .iter()
                        .map(|s| PendingSave {
                            saved_at: s.saved_at,
                            base: s.base.clone(),
                            item: s.item.clone(),
                        })
                        .collect(),
                })
            })
            .collect()
    }

    pub fn approved(&self, id: &str) -> Option<&SharedItem> {
        self.pending
            .get(id)?
            .front()
            .filter(|s| s.state == State::Approved)?
            .item
            .as_ref()
    }

    pub fn resolve(&mut self, id: &str, choice: Choice) -> Result<(), String> {
        let head = self
            .pending
            .get(id)
            .and_then(VecDeque::front)
            .filter(|s| s.state == State::Review)
            .ok_or("No save awaits review for this item.")?;
        let server = self.current(id);
        let item = match choice {
            Choice::Server => server.cloned(),
            Choice::Mine => rebase(head.base.as_ref(), head.item.as_ref(), server)?,
            Choice::Merge(item) => Some(*item),
        };
        if item.as_ref() == server {
            self.finish(id);
            self.check_dependencies();
            return Ok(());
        }
        if let Some(item) = &item {
            check_item(id, item)?;
            check_kind(server.or(head.base.as_ref()).or(head.item.as_ref()), item)?;
        }
        let replacement = Save {
            base: server.cloned(),
            item,
            state: State::Approved,
            order: head.order,
            saved_at: head.saved_at,
            operation_id: Uuid::new_v4().to_string(),
        };
        if self.dependency(id, &replacement) == Dependency::Blocked {
            return Err("Check the parent and any child items before saving this change.".into());
        }
        if let Some(head) = self.pending.get_mut(id).and_then(VecDeque::front_mut) {
            *head = replacement;
        }
        Ok(())
    }

    fn check_dependencies(&mut self) {
        let blocked: Vec<_> = self
            .pending
            .iter()
            .filter(|(id, lane)| {
                lane.front()
                    .is_some_and(|head| self.dependency(id, head) == Dependency::Blocked)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in blocked {
            self.review(&id);
        }
    }

    fn dependency(&self, id: &str, save: &Save) -> Dependency {
        let Some(item) = &save.item else {
            if !self.current(id).is_some_and(SharedItem::is_folder) {
                return Dependency::Ready;
            }
            // A child can be created and then deleted offline, before either save reached the team.
            for lane in self.pending.values() {
                if lane
                    .iter()
                    .any(|s| s.order < save.order && parent(s.item.as_ref()) == Some(id))
                {
                    return Dependency::Waiting;
                }
            }
            let mut state = Dependency::Ready;
            for entry in self
                .server
                .values()
                .filter(|e| parent(e.item.as_ref()) == Some(id))
            {
                if !self
                    .pending
                    .get(&entry.id)
                    .is_some_and(|lane| lane.iter().any(|s| parent(s.item.as_ref()) != Some(id)))
                {
                    return Dependency::Blocked;
                }
                state = Dependency::Waiting;
            }
            return state;
        };
        let same_folder = |other: &SharedItem| {
            other.is_folder() && other.parent_id == item.parent_id && other.name == item.name
        };
        if item.is_folder()
            && let Some(sibling) = self
                .server
                .values()
                .find(|entry| entry.id != id && entry.item.as_ref().is_some_and(same_folder))
        {
            return if self.pending.get(&sibling.id).is_some_and(|lane| {
                lane.iter()
                    .any(|s| !s.item.as_ref().is_some_and(same_folder))
            }) {
                Dependency::Waiting
            } else {
                Dependency::Blocked
            };
        }
        let mut ancestor = item.parent_id.as_deref();
        let mut moving = false;
        let mut seen = BTreeSet::new();
        while let Some(p) = ancestor {
            if p == id || !seen.insert(p) {
                return if moving {
                    Dependency::Waiting
                } else {
                    Dependency::Blocked
                };
            }
            let queued = self.pending.get(p);
            let Some(folder) = self.current(p).filter(|item| item.is_folder()) else {
                return if queued.is_some_and(|lane| {
                    lane.iter()
                        .any(|s| s.item.as_ref().is_some_and(SharedItem::is_folder))
                }) {
                    Dependency::Waiting
                } else {
                    Dependency::Blocked
                };
            };
            if let Some(lane) = queued {
                if lane
                    .iter()
                    .any(|s| s.order < save.order && s.item.is_none())
                {
                    return Dependency::Waiting;
                }
                moving |= lane
                    .iter()
                    .any(|s| parent(s.item.as_ref()) != folder.parent_id.as_deref());
            }
            ancestor = folder.parent_id.as_deref();
        }
        Dependency::Ready
    }
}

fn check_kind(previous: Option<&SharedItem>, next: &SharedItem) -> Result<(), String> {
    if previous
        .is_some_and(|old| std::mem::discriminant(&old.kind) != std::mem::discriminant(&next.kind))
    {
        return Err("Keep the original shared item type and protocol.".into());
    }
    Ok(())
}

fn parent(item: Option<&SharedItem>) -> Option<&str> {
    item.and_then(|item| item.parent_id.as_deref())
}

fn stale(old: &VersionedItem, next: &VersionedItem) -> bool {
    old.version > next.version || (old.version == next.version && old.item != next.item)
}

pub(super) fn check_snapshot(snapshot: &Snapshot) -> Result<(), String> {
    let mut ids = BTreeSet::new();
    for entry in &snapshot.items {
        check_entry(entry)?;
        if !ids.insert(&entry.id) {
            return Err("The server sent a duplicate workspace item ID.".into());
        }
    }
    check_tree(
        snapshot
            .items
            .iter()
            .filter_map(|entry| entry.item.as_ref()),
    )
}

fn check_tree<'a>(items: impl Iterator<Item = &'a SharedItem>) -> Result<(), String> {
    let index: BTreeMap<_, _> = items.map(|item| (item.id.as_str(), item)).collect();
    let mut paths = BTreeSet::new();
    for &item in index.values() {
        if item.is_folder() && !paths.insert((&item.parent_id, &item.name)) {
            return Err("Two shared folders have the same path.".into());
        }
        let mut node = item;
        let mut depth = usize::from(item.is_folder());
        while let Some(parent) = node.parent_id.as_deref() {
            if depth == 32 {
                return Err("A folder cycle or more than 32 shared folder levels.".into());
            }
            node = index
                .get(parent)
                .filter(|p| p.is_folder())
                .ok_or("Missing workspace folder.")?;
            depth += 1;
        }
    }
    Ok(())
}
