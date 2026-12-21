//! Network jobs work on immutable copies. Only the current owner can accept a reply.
mod backend;
mod panel;
#[cfg(test)]
pub(crate) mod tests;
mod vault;

use super::{Dialog, SavePrompt, State};
pub(crate) use backend::Link;
use backend::{Selection, ServerAccount};
use model::sharing;
use shared::{Assignment, Role, WorkspaceAccess};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};
use sync_client::{Choice, Client, Conflict};

type Completion = Box<dyn FnOnce(&mut State) + Send>;

#[derive(Default)]
pub(crate) struct TeamFlags {
    generation: String,
    flagged: BTreeSet<String>,
    parents: BTreeMap<String, String>,
    trusted_saves: BTreeMap<String, shared::SharedItem>,
}

impl TeamFlags {
    fn is_empty(&self) -> bool {
        self.flagged.is_empty()
    }
    fn chain_ids(&self, start: &str, found: &mut BTreeSet<String>) {
        let mut current = Some(start);
        let mut seen = BTreeSet::new();
        while let Some(id) = current {
            if !seen.insert(id) {
                break;
            }
            if self.flagged.contains(id) {
                found.insert(id.to_owned());
            }
            current = self.parents.get(id).map(String::as_str);
        }
    }
    fn folder_path_ids(
        &self,
        folder_ids: &BTreeMap<String, String>,
        path: &str,
        found: &mut BTreeSet<String>,
    ) {
        if self.is_empty() {
            return;
        }
        let mut prefix = String::new();
        for part in path.split('/').filter(|part| !part.is_empty()) {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            if let Some(id) = folder_ids.get(&prefix) {
                self.chain_ids(id, found);
            }
        }
    }
    pub(crate) fn chain_flagged(&self, start: &str) -> bool {
        let mut found = BTreeSet::new();
        self.chain_ids(start, &mut found);
        !found.is_empty()
    }
    fn folder_path_flagged(&self, folder_ids: &BTreeMap<String, String>, path: &str) -> bool {
        let mut found = BTreeSet::new();
        self.folder_path_ids(folder_ids, path, &mut found);
        !found.is_empty()
    }
    pub(crate) fn request_flagged_ids(
        &self,
        ws: &model::Workspace,
        request: &model::Request,
    ) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        if self.is_empty() {
            return found;
        }
        self.chain_ids(&request.id, &mut found);
        if let Some(trusted) = self.trusted_saves.get(&request.id)
            && sharing::project_request(ws, request)
                .is_ok_and(|item| !sharing::needs_review(trusted, &item))
        {
            found.remove(&request.id);
        }
        self.folder_path_ids(&ws.folder_ids, &request.folder, &mut found);
        found
    }
    pub(crate) fn request_flagged(&self, ws: &model::Workspace, request: &model::Request) -> bool {
        !self.request_flagged_ids(ws, request).is_empty()
    }
    pub(crate) fn folder_flagged(&self, ws: &model::Workspace, path: &str) -> bool {
        self.folder_path_flagged(&ws.folder_ids, path)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum ConnectMode {
    #[default]
    Password,
    ApiKey,
    FirstRunSetup,
    ForcePasswordChange,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SyncTone {
    Ok,
    Busy,
    Warn,
}

pub(crate) struct SyncBadge {
    pub label: String,
    pub detail: String,
    pub tone: SyncTone,
    pub viewer: bool,
}

pub(super) struct PendingDisconnect {
    pub ids: Vec<String>,
    pub account: String,
    pub forget_key: bool,
    pub reopen_connections: bool,
    pub sign_out: bool,
    pub origin: String,
    pub instance_id: String,
    pub token: Option<String>,
    pub session: bool,
}

#[derive(Default)]
pub(super) struct Team {
    links: BTreeMap<String, Link>,
    keys: BTreeMap<String, String>,
    accounts: BTreeMap<String, ServerAccount>,
    available: BTreeMap<String, Vec<Assignment>>,
    account_poll: BTreeMap<String, Instant>,
    account_jobs: BTreeSet<String>,
    jobs: Vec<thread::JoinHandle<Completion>>,
    schedule: BTreeMap<String, Schedule>,
    busy: bool,
    selection: Option<Selection>,
    attempt: u64,
    review: Option<(Conflict, String)>,
    merge: bool,
    trust: Vec<String>,
    trust_cards: Vec<panel::TrustCard>,
    flag_cache: RefCell<Rc<TeamFlags>>,
    pub(super) pending_disconnect: Option<PendingDisconnect>,
    connect_mode: ConnectMode,
    connect_email: String,
    connect_name: String,
    connect_password: String,
    connect_password_confirm: String,
    connect_server_name: String,
    pending_password: String,
    password_account: Option<String>,
    create_account: Option<String>,
    create_default_role: Role,
    access_target: Option<(String, String, String)>,
    access_state: Option<WorkspaceAccess>,
    invite_email: String,
    invite_role: Option<Role>,
    account_keys: BTreeMap<String, Vec<shared::AccountKey>>,
    key_jobs: BTreeSet<String>,
    create_key_account: Option<String>,
    create_key_label: String,
    create_key_days: String,
    created_key: Option<shared::CreatedKey>,
    otp_input: String,
}

#[derive(Default)]
struct Schedule {
    running: bool,
    manual: bool,
    next: Option<Instant>,
    attempted: Option<Instant>,
    error: String,
    failures: u32,
}

impl Schedule {
    fn show_progress(&self, link: &Link) -> bool {
        self.running
            && (self.manual
                || (self.error.is_empty() && link.writable() && link.queue.pending() > 0))
    }
}

impl Team {
    pub(super) fn stage(&mut self, id: &str, ws: &mut model::Workspace) -> Result<(), String> {
        if let Some(link) = self.links.get_mut(id)
            && link.stage(ws)?
        {
            self.schedule.entry(id.to_owned()).or_default().next = None;
        }
        Ok(())
    }

    fn due(&self, now: Instant) -> Vec<String> {
        // Reserve a slot for each waiting origin before retrying a slow host.
        let mut candidates: Vec<_> = self
            .links
            .iter()
            .filter(|(id, l)| {
                !l.detached
                    && !l.locked
                    && self
                        .schedule
                        .get(*id)
                        .is_none_or(|s| !s.running && s.next.is_none_or(|d| d <= now))
            })
            .collect();
        candidates.sort_by_key(|(id, _)| self.schedule.get(*id).and_then(|s| s.attempted));
        let mut occupied: std::collections::BTreeSet<_> = self
            .links
            .iter()
            .filter(|(id, _)| self.schedule.get(*id).is_some_and(|s| s.running))
            .map(|(_, l)| &l.origin)
            .collect();
        candidates
            .into_iter()
            .filter(|(_, l)| occupied.insert(&l.origin))
            .take(4usize.saturating_sub(self.jobs.len()))
            .map(|(id, _)| id.clone())
            .collect()
    }

    fn account_due(&self, now: Instant) -> Vec<String> {
        let mut occupied: BTreeSet<String> = self
            .links
            .iter()
            .filter(|(id, _)| self.schedule.get(*id).is_some_and(|s| s.running))
            .map(|(_, l)| l.origin.clone())
            .collect();
        for key in &self.account_jobs {
            if let Some(account) = self.accounts.get(key) {
                occupied.insert(account.origin.clone());
            }
        }
        let mut candidates: Vec<_> = self
            .accounts
            .iter()
            .filter(|(key, account)| {
                !self
                    .links
                    .values()
                    .any(|l| !l.detached && !l.locked && l.account() == **key)
                    && !self.account_jobs.contains(*key)
                    && self.account_poll.get(*key).is_none_or(|next| *next <= now)
                    && !occupied.contains(&account.origin)
            })
            .map(|(key, _)| key.clone())
            .collect();
        candidates.sort_by_key(|key| self.account_poll.get(key).copied());
        let mut result = Vec::new();
        for key in candidates {
            if result.len() >= 4usize.saturating_sub(self.jobs.len()) {
                break;
            }
            if let Some(account) = self.accounts.get(&key)
                && occupied.insert(account.origin.clone())
            {
                result.push(key);
            }
        }
        result
    }

    pub(super) fn load(&mut self, workspaces: &[storage::WorkspaceInfo]) -> Result<(), String> {
        let mut result = Ok(());
        for info in workspaces {
            let link = storage::workspace_link(&info.id)
                .and_then(|raw| raw.as_deref().map(Link::decode).transpose());
            match link {
                Ok(Some(link)) => self.opened(&info.id, Some(link)),
                Ok(None) => (),
                Err(e) => result = Err(format!("Cannot load {}: {e}", info.name)),
            }
        }
        for account in ServerAccount::load_accounts() {
            self.accounts.insert(account.account_key(), account);
        }
        for link in self.links.values() {
            let key = link.account();
            self.accounts.entry(key).or_insert_with(|| ServerAccount {
                origin: link.origin.clone(),
                instance_id: link.instance_id.clone(),
                server_name: String::new(),
                member_id: link.member_id.clone(),
                member_name: link.member_name.clone(),
                member_email: link.member_email.clone(),
                is_server_admin: false,
                must_change_password: false,
                session: false,
                announced: Vec::new(),
            });
        }
        result
    }

    pub(super) fn opened(&mut self, id: &str, link: Option<Link>) {
        if let Some(link) = link {
            self.links.insert(id.into(), link);
        } else {
            self.links.remove(id);
        }
        self.schedule.entry(id.into()).or_default().next = None;
    }

    pub(super) fn dismiss(&mut self) {
        if self.connect_mode == ConnectMode::ForcePasswordChange
            && let Some(selection) = self.selection.take()
        {
            cleanup_orphaned_selection(&selection, false, None);
        }
        self.attempt += 1;
        self.selection = None;
        self.review = None;
        self.merge = false;
        self.trust.clear();
        self.trust_cards.clear();
        self.connect_mode = ConnectMode::Password;
        self.connect_email.clear();
        self.connect_name.clear();
        self.connect_password.clear();
        self.connect_password_confirm.clear();
        self.connect_server_name.clear();
        self.pending_password.clear();
        self.password_account = None;
        self.create_account = None;
        self.create_default_role = Role::Viewer;
        self.access_target = None;
        self.access_state = None;
        self.invite_email.clear();
        self.invite_role = None;
        self.create_key_account = None;
        self.create_key_label.clear();
        self.create_key_days.clear();
        self.created_key = None;
        self.otp_input.clear();
    }

    pub(super) fn spawn(&mut self, job: impl FnOnce() -> Completion + Send + 'static) {
        self.jobs.push(thread::spawn(job));
    }
}

static ORPHANED_TOKENS: Mutex<BTreeMap<String, BTreeMap<String, Option<String>>>> =
    Mutex::new(BTreeMap::new());

fn orphaned_tokens()
-> std::sync::MutexGuard<'static, BTreeMap<String, BTreeMap<String, Option<String>>>> {
    ORPHANED_TOKENS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(super) fn remember_orphaned(account: &str, token: &str, previous: Option<&str>) {
    orphaned_tokens()
        .entry(account.to_owned())
        .or_default()
        .insert(token.to_owned(), previous.map(str::to_owned));
}

pub(super) fn forget_orphaned(account: &str, token: &str) {
    let mut guard = orphaned_tokens();
    if let Some(tokens) = guard.get_mut(account) {
        tokens.remove(token);
        if tokens.is_empty() {
            guard.remove(account);
        }
    }
}

fn resolve_previous(account: &str, previous: Option<String>) -> Option<String> {
    let guard = orphaned_tokens();
    let Some(tokens) = guard.get(account) else {
        return previous;
    };
    let mut current = previous;
    let mut seen = BTreeSet::new();
    while let Some(token) = current {
        if !seen.insert(token.clone()) {
            return None;
        }
        match tokens.get(&token) {
            Some(previous) => current = previous.clone(),
            None => return Some(token),
        }
    }
    None
}

pub(super) fn store_key_for(account: &str, token: &str) -> (bool, Option<String>) {
    if cfg!(windows) {
        return (false, None);
    }
    match vault::swap(account, token) {
        Ok(previous) => (true, resolve_previous(account, previous)),
        Err(_) => (false, None),
    }
}

pub(super) fn restore_after_orphan(
    account: &str,
    token: &str,
    stored: bool,
    previous: Option<String>,
) {
    if stored && !cfg!(windows) {
        match previous.filter(|previous| previous != token) {
            Some(previous) => {
                let _ = vault::replace_if(account, token, &previous);
            }
            None => {
                let _ = vault::remove_if(account, token);
            }
        }
    }
}

fn cleanup_orphaned_selection(selection: &Selection, stored: bool, previous_token: Option<String>) {
    cleanup_orphaned(selection, stored, previous_token, false);
}

/// Like [`cleanup_orphaned_selection`], for a cancelled forced password change that the
/// server already completed. The change revokes the account's other *sessions* but not
/// its manual API keys, so the previous token is restored only if the server still
/// accepts it.
fn cleanup_orphaned_after_password_change(
    selection: &Selection,
    stored: bool,
    previous_token: Option<String>,
) {
    cleanup_orphaned(selection, stored, previous_token, true);
}

fn cleanup_orphaned(
    selection: &Selection,
    stored: bool,
    previous_token: Option<String>,
    verify_previous: bool,
) {
    let origin = selection.origin.clone();
    let instance_id = selection.instance_id.clone();
    let account = selection.account();
    let token = selection.key.clone();
    remember_orphaned(&account, &token, previous_token.as_deref());
    thread::spawn(move || {
        let previous_token = if verify_previous {
            previous_token.filter(|previous| previous_still_valid(&origin, &instance_id, previous))
        } else {
            previous_token
        };
        restore_after_orphan(&account, &token, stored, previous_token);
        if let Ok(client) = Client::new(&origin, &token, Some(&instance_id)) {
            let _ = client.logout();
        }
        forget_orphaned(&account, &token);
    });
}

/// A previous token is dropped only when the server definitively rejects it (401).
/// Network errors keep it, so an offline check never loses a working key.
fn previous_still_valid(origin: &str, instance_id: &str, previous: &str) -> bool {
    match Client::new(origin, previous, Some(instance_id)) {
        Ok(client) => !matches!(client.memberships(), Err(error) if error.status() == Some(401)),
        // Connecting only reads the public server info, so a failure there says nothing
        // about the token itself.
        Err(_) => true,
    }
}

impl State {
    pub(crate) fn link(&self) -> Option<&Link> {
        self.team.links.get(self.workspace_id())
    }
    pub(crate) fn is_linked(&self) -> bool {
        self.link().is_some()
    }
    pub(crate) fn is_viewer(&self) -> bool {
        self.link().is_some_and(|l| !l.writable())
    }
    pub(crate) fn team_blocked(&self) -> bool {
        self.link().is_some_and(|l| l.locked || l.detached)
    }
    pub(crate) fn team_label(&self, id: &str) -> Option<String> {
        self.team.links.get(id).map(|l| l.label())
    }
    pub(crate) fn sync_now(&mut self, id: &str) {
        if self.team.links.contains_key(id) {
            vault::retry();
            let schedule = self.team.schedule.entry(id.to_owned()).or_default();
            schedule.next = None;
            schedule.manual = true;
            schedule.error.clear();
        }
    }
    pub(crate) fn sync_active_now(&mut self) {
        if !self.is_linked() {
            return;
        }
        let id = self.workspace_id().to_owned();
        self.sync_now(&id);
        let running = self.team.schedule.get(&id).is_some_and(|s| s.running);
        if !running && !self.team.busy && self.team.jobs.len() < 4 {
            self.sync_link(id);
        }
    }
    pub(crate) fn sync_badge(&self) -> Option<SyncBadge> {
        if !self.is_linked() || self.team_blocked() {
            return None;
        }
        let link = self.link()?;
        let schedule = self.team.schedule.get(self.workspace_id());
        let viewer = link.role == shared::Role::Viewer;
        let stamp = chrono::DateTime::from_timestamp(link.last_sync, 0)
            .map(|v| v.with_timezone(&chrono::Local).format("%H:%M").to_string())
            .unwrap_or_default();
        let conflicts = link.queue.conflict_count();
        if conflicts > 0 {
            let label = if conflicts == 1 {
                format!("{conflicts} conflict")
            } else {
                format!("{conflicts} conflicts")
            };
            return Some(SyncBadge {
                label,
                detail: format!("{conflicts} sync conflict(s) · Click to resolve"),
                tone: SyncTone::Warn,
                viewer,
            });
        }
        if schedule.is_some_and(|s| s.show_progress(link)) {
            return Some(SyncBadge {
                label: "Syncing…".into(),
                detail: format!("Syncing with {}", link.origin),
                tone: SyncTone::Busy,
                viewer,
            });
        }
        if let Some(error) = schedule.filter(|s| !s.error.is_empty()) {
            return Some(SyncBadge {
                label: "Sync paused".into(),
                detail: error.error.clone(),
                tone: SyncTone::Warn,
                viewer,
            });
        }
        let pending = link.queue.pending();
        if pending > 0 {
            return Some(SyncBadge {
                label: format!("{pending} pending"),
                detail: format!("{pending} change(s) waiting to sync"),
                tone: SyncTone::Busy,
                viewer,
            });
        }
        Some(SyncBadge {
            label: "Synced".into(),
            detail: if stamp.is_empty() {
                format!("Synced with {}", link.origin)
            } else {
                format!("Synced at {stamp} · Click to manage connections")
            },
            tone: SyncTone::Ok,
            viewer,
        })
    }
    pub(crate) fn workspace_rows(&self) -> Vec<(String, String, String)> {
        let mut counts: BTreeMap<(&str, &str), usize> = BTreeMap::new();
        for link in self.team.links.values().filter(|l| !l.detached) {
            *counts
                .entry((link.origin.as_str(), link.name.as_str()))
                .or_default() += 1;
        }
        let mut rows: Vec<_> = self
            .workspaces
            .iter()
            .filter_map(|w| {
                let Some(link) = self.team.links.get(&w.id) else {
                    return Some((String::new(), w.name.clone(), w.id.clone()));
                };
                if link.detached {
                    return None;
                }
                let status = if link.locked {
                    "Access removed".to_string()
                } else if link.queue.conflict_count() > 0 {
                    format!("{} conflict(s)", link.queue.conflict_count())
                } else if link.queue.pending() > 0 {
                    format!("{} pending", link.queue.pending())
                } else {
                    format!("{:?}", link.role)
                };
                let duplicate = counts
                    .get(&(link.origin.as_str(), link.name.as_str()))
                    .is_some_and(|&count| count > 1);
                let name = if duplicate && !link.member_name.is_empty() {
                    format!("{} ({})", link.name, link.member_name)
                } else {
                    link.name.clone()
                };
                Some((
                    link.origin.clone(),
                    format!("{name} · {status}"),
                    w.id.clone(),
                ))
            })
            .collect();
        for (account_key, assignments) in &self.team.available {
            let Some(account) = self.team.accounts.get(account_key) else {
                continue;
            };
            for assignment in assignments {
                let linked = self
                    .team
                    .links
                    .values()
                    .any(|l| l.account() == *account_key && l.workspace_id == assignment.id);
                if linked {
                    continue;
                }
                let owner = assignment.owner_id.as_deref() == Some(account.member_id.as_str());
                let label = if owner {
                    "Owner"
                } else if account.is_server_admin {
                    "Admin access"
                } else {
                    "Invited"
                };
                rows.push((
                    account.origin.clone(),
                    format!("{} · {:?} · {label}", assignment.name, assignment.role),
                    format!("remote|{account_key}|{}", assignment.id),
                ));
            }
        }
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        rows
    }
    pub(crate) fn team_save_label(&self) -> &'static str {
        "Save"
    }
    pub(crate) fn can_change_team(&mut self) -> bool {
        if self.is_viewer() {
            self.notify(
                "Viewer access is read-only. You can still edit locally and send requests.",
            );
            return false;
        }
        true
    }
    fn team_flagged_ids(&self, targets: &[&model::Request]) -> BTreeSet<String> {
        let flags = self.team_flags();
        let mut flagged = BTreeSet::new();
        for target in targets {
            flagged.extend(flags.request_flagged_ids(&self.ws, target));
        }
        flagged
    }
    pub(crate) fn team_flags(&self) -> Rc<TeamFlags> {
        let mut cache = self.team.flag_cache.borrow_mut();
        let Some(link) = self.link().filter(|l| !l.unreviewed.is_empty()) else {
            if !cache.is_empty() {
                *cache = Rc::default();
            }
            return Rc::clone(&cache);
        };
        // Both tab labels and virtual tree rows use the same immutable saved ancestry.
        // Draft paths are checked separately, since an open tab may be outdated.
        if cache.generation != link.generation {
            let mut parents = BTreeMap::new();
            for (path, id) in &self.ws.folder_ids {
                if let Some((parent, _)) = path.rsplit_once('/')
                    && let Some(parent_id) = self.ws.folder_ids.get(parent)
                {
                    parents.insert(id.clone(), parent_id.clone());
                }
            }
            let mut trusted_saves = BTreeMap::new();
            for request in &self.ws.requests {
                if let Some(parent) = self.ws.folder_ids.get(&request.folder) {
                    parents.insert(request.id.clone(), parent.clone());
                }
                if let Some(Some(trusted)) = link.unreviewed.get(&request.id)
                    && sharing::project_request(&self.ws, request)
                        .is_ok_and(|saved| !sharing::needs_review(trusted, &saved))
                {
                    trusted_saves.insert(request.id.clone(), trusted.clone());
                }
            }
            *cache = Rc::new(TeamFlags {
                generation: link.generation.clone(),
                flagged: link.unreviewed.keys().cloned().collect(),
                parents,
                trusted_saves,
            });
        }
        Rc::clone(&cache)
    }
    fn team_review_count(&self, workspace: &str) -> usize {
        let Some(link) = self
            .team
            .links
            .get(workspace)
            .filter(|l| !l.unreviewed.is_empty())
        else {
            return 0;
        };
        if workspace != self.workspace_id() {
            let items = link.queue.items();
            return link
                .unreviewed
                .keys()
                .filter(|id| items.contains_key(*id))
                .count();
        }
        let flags = self.team_flags();
        link.unreviewed
            .keys()
            .filter(|id| {
                let id = id.as_str();
                if flags.trusted_saves.contains_key(id) {
                    return self.tabs.iter().any(|t| {
                        t.request.id == id
                            && flags.request_flagged_ids(&self.ws, &t.draft()).contains(id)
                    }) || self.recoveries.iter().any(|row| row.request.id == id);
                }
                flags.parents.contains_key(id)
                    || self.ws.folder_ids.values().any(|folder| folder == id)
                    || self.tabs.iter().any(|t| t.request.id == id)
                    || self.ws.trash.iter().any(|entry| {
                        entry.requests.iter().any(|r| r.id == id)
                            || entry.folder_ids.values().any(|folder| folder == id)
                    })
                    || self.recoveries.iter().any(|row| row.request.id == id)
            })
            .count()
    }
    pub(crate) fn team_duplicate_blocked(&self, item: &crate::state::TreeItem) -> bool {
        let flags = self.team_flags();
        if flags.is_empty() {
            return false;
        }
        match item {
            crate::state::TreeItem::Request(id) => {
                match self.ws.requests.iter().find(|r| &r.id == id) {
                    Some(request) => flags.request_flagged(&self.ws, request),
                    None => flags.chain_flagged(id),
                }
            }
            crate::state::TreeItem::Folder(path) => {
                if flags.folder_flagged(&self.ws, path) {
                    return true;
                }
                let under = |p: &str| {
                    p == path
                        || p.strip_prefix(path.as_str())
                            .is_some_and(|tail| tail.starts_with('/'))
                };
                self.ws.requests.iter().any(|request| {
                    under(&request.folder) && flags.request_flagged(&self.ws, request)
                }) || self
                    .ws
                    .folders
                    .iter()
                    .any(|p| under(p) && flags.folder_flagged(&self.ws, p))
                    || self
                        .ws
                        .folder_ids
                        .keys()
                        .any(|p| under(p) && flags.folder_flagged(&self.ws, p))
            }
        }
    }
    pub(crate) fn allow_team_send(&mut self, targets: &[&model::Request]) -> bool {
        if self.team_blocked() {
            self.notify("This workspace link is not active.");
            return false;
        }
        let flagged = self.team_flagged_ids(targets);
        if flagged.is_empty() {
            return true;
        }
        self.show(Dialog::TeamTrust);
        self.team.trust = flagged.into_iter().collect();
        self.team.trust_cards = self.trust_cards(targets);
        false
    }
    pub(crate) fn carry_team_flag(&mut self, to: &str) -> bool {
        if to.is_empty() {
            return false;
        }
        let workspace = self.workspace_id().to_owned();
        let Some(link) = self.team.links.get_mut(&workspace) else {
            return false;
        };
        if link.unreviewed.contains_key(to) {
            return false;
        }
        // A fork has its own identity. The source's old version is not its baseline.
        link.unreviewed.insert(to.to_owned(), None);
        link.changed();
        true
    }
    pub(crate) fn overwrite_outdated(&mut self, tx: &mut rune::Tx) {
        let Some(prompt) = self.save_prompt.take() else {
            return;
        };
        match prompt {
            SavePrompt::BeforeForm { after_save } => {
                let pending = (after_save != Dialog::None).then_some((after_save, tx));
                self.open_save_dialog(pending);
            }
            SavePrompt::ResumeForm => {
                self.dialog = Dialog::Save;
                self.save_request(Some(tx));
            }
        }
    }
    pub(crate) fn reload_outdated(&mut self) {
        self.dismiss();
        self.reload_latest();
    }
    pub(crate) fn reload_latest(&mut self) {
        let id = self.tab().request.id.clone();
        if let Some(r) = self.ws.requests.iter().find(|r| r.id == id).cloned() {
            let tab = self.tab_mut();
            tab.request = r.clone();
            tab.grpc = r
                .protocol
                .as_ref()
                .map(|p| Box::new(crate::protocols::State::restore(p)));
            tab.graphql = r.graphql;
            (tab.graphql_query, tab.graphql_variables) =
                crate::editor::graphql_parts(&r.body).unwrap_or_default();
            tab.dirty = false;
            tab.outdated = false;
            self.fields.clear();
            let workspace = self.workspace_id().to_owned();
            if self.team_flags().trusted_saves.contains_key(&id)
                && !self.recoveries.iter().any(|row| row.request.id == id)
                && let Some(link) = self.team.links.get_mut(&workspace)
            {
                link.unreviewed.remove(&id);
                link.changed();
                self.write_snapshot(None);
            }
            self.notify("Reloaded latest version.");
        } else {
            let tab = self.tab_mut();
            tab.outdated = false;
            tab.request.revision = 0;
            tab.dirty = true;
            self.notify("This request was removed on the server. Kept open as an unsaved draft.");
        }
    }

    pub(super) fn stage_team(&mut self) -> Result<(), String> {
        let id = self.workspace_id().to_owned();
        if let Err(error) = self.team.stage(&id, &mut self.ws) {
            // Do not let a later autosave publish a rejected tree mutation.
            if let Some(link) = self.team.links.get(&id) {
                sharing::apply(&mut self.ws, &link.queue.items())?;
            }
            return Err(error);
        }
        Ok(())
    }

    pub(super) fn poll_team(&mut self, now: f64, tx: &mut rune::Tx) -> bool {
        let mut changed = false;
        for i in (0..self.team.jobs.len()).rev() {
            if self.team.jobs[i].is_finished() {
                changed = true;
                match self.team.jobs.swap_remove(i).join() {
                    Ok(apply) => apply(self),
                    Err(_) => {
                        self.team.busy = false;
                        self.notify("Workspace task stopped. Reopen the workspace to retry.")
                    }
                }
            }
        }
        if !self.team.busy && self.team.jobs.len() < 4 {
            for id in self.team.due(Instant::now()) {
                self.sync_link(id);
                changed = true;
            }
        }
        if !self.team.busy && self.team.jobs.len() < 4 {
            for key in self.team.account_due(Instant::now()) {
                self.poll_account(key);
                changed = true;
            }
        }
        if !self.team.jobs.is_empty() {
            tx.wake_at(now + 0.08)
        } else if !self.team.links.is_empty() || !self.team.accounts.is_empty() {
            tx.wake_at(now + 1.)
        }
        changed
    }

    fn sync_link(&mut self, id: String) {
        let current = id == self.workspace_id();
        let link = &self.team.links[&id];
        let account = link.account();
        let cached = self.team.keys.get(&account).cloned();
        let generation = link.generation.clone();
        let barrier = if current {
            let Some(worker) = self.worker.as_ref() else {
                return;
            };
            Some(worker.committed_link())
        } else {
            None
        };
        let schedule = self.team.schedule.entry(id.clone()).or_default();
        schedule.running = true;
        schedule.attempted = Some(Instant::now());
        self.team.spawn(move || {
            let result = cached
                .map_or_else(|| vault::get(&account), Ok)
                .and_then(|key| {
                    if let Some(rx) = barrier {
                        let mut link = rx.recv().map_err(|_| "Workspace writer stopped.")??;
                        if link.generation != generation
                            || link.account() != account
                            || link.detached
                            || link.locked
                        {
                            return Err("Sync paused. Save local changes first.".into());
                        }
                        let memberships = link.exchange(&key)?;
                        Ok((link, Some(memberships)))
                    } else {
                        // Never hold a workspace lock over a network call. Reopen and
                        // compare the generation before committing to an inactive copy.
                        let store = storage::Store::open(&id)?;
                        let mut live = Link::load(&store)?.ok_or("No workspace link.")?;
                        drop(store);
                        if live.generation != generation
                            || live.account() != account
                            || live.detached
                            || live.locked
                        {
                            return Ok((live, None));
                        }
                        let memberships = live.exchange(&key)?;
                        if live.generation == generation {
                            return Ok((live, Some(memberships)));
                        }
                        let mut store = storage::Store::open(&id)?;
                        let latest = Link::load(&store)?.ok_or("No workspace link.")?;
                        if latest.generation != generation {
                            return Ok((latest, Some(memberships)));
                        }
                        let mut ws = store.load()?;
                        if latest.queue.items() != live.queue.items() {
                            live.apply(&mut ws)?;
                        }
                        store.commit_sync(&ws, &[], &[], &live.encode()?)?;
                        Ok((live, Some(memberships)))
                    }
                });
            Box::new(move |s| s.sync_finished(id, current, &generation, result))
        });
    }

    fn sync_finished(
        &mut self,
        id: String,
        was_active: bool,
        generation: &str,
        result: Result<(Link, Option<shared::Memberships>), String>,
    ) {
        let active = id == self.workspace_id();
        let status = self.team.schedule.entry(id.clone()).or_default();
        status.running = false;
        status.manual = false;
        if was_active != active
            || self
                .team
                .links
                .get(&id)
                .is_none_or(|l| l.generation != generation)
        {
            status.next = None;
            return;
        }
        let outcome = result.and_then(|(link, memberships)| {
            if let Some(memberships) = memberships {
                let key = link.account();
                self.apply_memberships(&key, &memberships, true);
            }
            if link.generation == generation {
                if let Some(current) = self.team.links.get_mut(&id) {
                    current.last_sync = link.last_sync;
                }
            } else if active {
                self.install_remote(link)?;
            } else {
                self.team.links.insert(id.clone(), link);
            }
            Ok(())
        });
        let status = self.team.schedule.entry(id.clone()).or_default();
        let seconds = match outcome {
            Ok(()) => {
                status.failures = 0;
                status.error.clear();
                let link = &self.team.links[&id];
                if link.writable() && !link.queue.ready_batch(1).is_empty() {
                    1
                } else if active {
                    5
                } else {
                    30
                }
            }
            Err(e) => {
                status.error = e;
                status.failures = (status.failures + 1).min(6);
                1 << status.failures
            }
        };
        status.next = Some(Instant::now() + Duration::from_secs(seconds));
    }

    fn install_remote(&mut self, mut link: Link) -> Result<(), String> {
        if link.locked {
            // The locked screen has no request controls. Stop the work now so a
            // pending refresh cannot send later and the user can return to Personal.
            self.dismiss();
            self.close_runner();
            self.refreshes = Default::default();
            for tab in &mut self.tabs {
                if let Some(cancel) = tab.running.take().and_then(|run| run.cancel) {
                    cancel.cancel();
                }
                if let Some(session) = &mut tab.grpc {
                    session.stop("Access removed");
                }
            }
        }
        let items = link.queue.items();
        let old = self.link().ok_or("Workspace closed.")?.queue.items();
        if items != old {
            let mut ws = self.ws.clone();
            if !sharing::apply_request_edits(&mut ws, &old, &items)? {
                Link::apply_items(&mut ws, &items)?;
                self.sync_configs(&ws)?;
            }
            if self.dialog == Dialog::TeamTrust
                && self
                    .team
                    .trust
                    .iter()
                    .any(|id| old.get(id) != items.get(id))
            {
                self.dismiss();
                self.notify("The team changed this request again. Review the latest version before sending.");
            }
            let active = self.active;
            let mut active_outdated = false;
            for (index, t) in self.tabs.iter_mut().enumerate() {
                let id = &t.request.id;
                if old.get(id) == items.get(id)
                    && self.ws.requests.iter().find(|r| &r.id == id)
                        == ws.requests.iter().find(|r| &r.id == id)
                {
                    continue;
                }
                let latest = ws.requests.iter().find(|r| &r.id == id);
                if index == active && matches!(self.dialog, Dialog::Save | Dialog::OutdatedSave(_))
                {
                    // Keep the user's name, destination and omit-credentials choice.
                    // Ask about the newer copy when they confirm, without interrupting typing.
                    if self.dialog == Dialog::Save {
                        self.save_prompt = Some(SavePrompt::ResumeForm);
                    } else {
                        self.dialog = Dialog::OutdatedSave(latest.is_none());
                    }
                    t.outdated = true;
                    continue;
                }
                if t.needs_confirmation()
                    || t.running.is_some()
                    || t.schema.is_pending()
                    || latest.is_none()
                {
                    if index == active && !t.outdated {
                        active_outdated = true;
                    }
                    t.outdated = true;
                    continue;
                }
                if let Some(r) = latest {
                    t.request = r.clone();
                    t.grpc = r
                        .protocol
                        .as_ref()
                        .map(|p| Box::new(crate::protocols::State::restore(p)));
                    t.graphql = r.graphql;
                    (t.graphql_query, t.graphql_variables) =
                        crate::editor::graphql_parts(&r.body).unwrap_or_default();
                    t.outdated = false;
                }
            }
            self.ws = ws;
            self.selection.ids.retain(|id| items.contains_key(id));
            if active_outdated {
                self.notify(
                    "This request changed on the server. Click Reload latest to pull updates.",
                );
            }
        }
        // A peer can undo a change while an edited tab still holds that version.
        // Trust the reverted save, but keep the review for the retained draft.
        if let Some(previous) = self.link() {
            for tab in self.tabs.iter().filter(|tab| tab.outdated) {
                let id = &tab.request.id;
                if !link.unreviewed.contains_key(id)
                    && let Some(Some(trusted)) = previous.unreviewed.get(id)
                    && items
                        .get(id)
                        .is_some_and(|saved| !sharing::needs_review(trusted, saved))
                    && !sharing::project_request(&self.ws, &tab.draft())
                        .is_ok_and(|draft| !sharing::needs_review(trusted, &draft))
                {
                    link.unreviewed.insert(id.clone(), Some(trusted.clone()));
                }
            }
        }
        link.changed();
        let id = self.workspace_id().to_owned();
        self.team.links.insert(id, link);
        self.write_snapshot(None);
        Ok(())
    }

    fn poll_account(&mut self, account_key: String) {
        let Some(account) = self.team.accounts.get(&account_key).cloned() else {
            return;
        };
        let cached = self.team.keys.get(&account_key).cloned();
        self.team.account_jobs.insert(account_key.clone());
        self.team.account_poll.insert(
            account_key.clone(),
            Instant::now() + Duration::from_secs(20),
        );
        self.team.spawn(move || {
            let result = cached
                .map_or_else(|| vault::get(&account_key), Ok)
                .and_then(|token| {
                    let client = Client::new(&account.origin, &token, Some(&account.instance_id))
                        .map_err(|e| e.to_string())?;
                    client.memberships().map_err(|e| e.to_string())
                });
            Box::new(move |s| s.account_poll_finished(&account_key, result))
        });
    }

    fn account_poll_finished(
        &mut self,
        account_key: &str,
        result: Result<shared::Memberships, String>,
    ) {
        self.team.account_jobs.remove(account_key);
        if let Ok(memberships) = result {
            self.apply_memberships(account_key, &memberships, true);
        }
    }

    fn apply_memberships(
        &mut self,
        account_key: &str,
        memberships: &shared::Memberships,
        notify_new: bool,
    ) {
        let old_ids: BTreeSet<String> = self
            .team
            .available
            .get(account_key)
            .map(|list| list.iter().map(|a| a.id.clone()).collect())
            .unwrap_or_default();
        let linked_ids: BTreeSet<String> = self
            .team
            .links
            .values()
            .filter(|link| link.account() == account_key)
            .map(|link| link.workspace_id.clone())
            .collect();
        let account_snapshot = self.team.accounts.get(account_key).cloned();
        let announced: BTreeSet<String> = account_snapshot
            .as_ref()
            .map(|account| account.announced.iter().cloned().collect())
            .unwrap_or_default();
        let is_server_admin = account_snapshot
            .as_ref()
            .is_some_and(|account| account.is_server_admin);
        let fresh: Vec<String> = if notify_new && !is_server_admin {
            memberships
                .workspaces
                .iter()
                .filter(|a| {
                    !old_ids.contains(&a.id)
                        && !linked_ids.contains(&a.id)
                        && !announced.contains(&a.id)
                })
                .map(|a| a.name.clone())
                .collect()
        } else {
            Vec::new()
        };
        self.team
            .available
            .insert(account_key.to_owned(), memberships.workspaces.clone());
        let mut changed_account = false;
        let visible: BTreeSet<&str> = memberships
            .workspaces
            .iter()
            .map(|assignment| assignment.id.as_str())
            .collect();
        if let Some(account) = self.team.accounts.get_mut(account_key) {
            if !memberships.member_name.is_empty() && account.member_name != memberships.member_name
            {
                account.member_name.clone_from(&memberships.member_name);
                changed_account = true;
            }
            if !memberships.member_email.is_empty()
                && account.member_email != memberships.member_email
            {
                account.member_email.clone_from(&memberships.member_email);
                changed_account = true;
            }
            if account.is_server_admin != memberships.is_server_admin {
                account.is_server_admin = memberships.is_server_admin;
                changed_account = true;
            }
            if account.must_change_password != memberships.must_change_password {
                account.must_change_password = memberships.must_change_password;
                changed_account = true;
            }
            let before = account.announced.len();
            account.announced.retain(|id| visible.contains(id.as_str()));
            if account.announced.len() != before {
                changed_account = true;
            }
            for assignment in &memberships.workspaces {
                if !account.announced.contains(&assignment.id) {
                    account.announced.push(assignment.id.clone());
                    changed_account = true;
                }
            }
        }
        if changed_account {
            self.persist_accounts();
        }
        if !fresh.is_empty() {
            self.notify(&format!(
                "New shared collection available: {}",
                fresh.join(", ")
            ));
        }
    }

    pub(crate) fn open_workspace_row(&mut self, row: &str) {
        if let Some(rest) = row.strip_prefix("remote|") {
            if let Some((account_key, workspace_id)) = rest.split_once('|') {
                self.open_remote_collection(account_key, workspace_id);
            }
        } else {
            self.switch_workspace(row);
        }
    }

    pub(crate) fn open_remote_collection(&mut self, account_key: &str, workspace_id: &str) {
        if self.team.busy {
            return self.notify("Another server task is running.");
        }
        let Some(account) = self.team.accounts.get(account_key).cloned() else {
            return self.notify("The server account is no longer connected.");
        };
        let Some(assignment) = self
            .team
            .available
            .get(account_key)
            .and_then(|list| list.iter().find(|a| a.id == workspace_id))
            .cloned()
        else {
            return self.notify("The collection is no longer available.");
        };
        let cached = self.team.keys.get(account_key).cloned();
        let key = account_key.to_owned();
        let workspace_id = workspace_id.to_owned();
        let attempt = self.team.attempt;
        self.team.busy = true;
        self.team.spawn(move || {
            let result = cached
                .map_or_else(|| vault::get(&key), Ok)
                .and_then(|token| account.open_assignment(&token, &assignment, None));
            Box::new(move |s| {
                s.team.busy = false;
                if s.team.attempt != attempt {
                    return;
                }
                match result {
                    Ok((info, link)) => {
                        if let Some(list) = s.team.available.get_mut(&key) {
                            list.retain(|a| a.id != workspace_id);
                        }
                        s.team.opened(&info.id, Some(link));
                        if !s.workspaces.iter().any(|w| w.id == info.id) {
                            s.workspaces.push(info.clone());
                        }
                        s.team.schedule.entry(info.id.clone()).or_default().next = None;
                        s.switch_workspace(&info.id);
                        s.notify("Opened shared collection.");
                    }
                    Err(e) => s.notify(&e),
                }
            })
        });
    }

    fn persist_accounts(&mut self) {
        let generation = backend::next_accounts_generation();
        let accounts: Vec<_> = self.team.accounts.values().cloned().collect();
        self.team.spawn(move || {
            let result = ServerAccount::save_accounts_versioned(generation, &accounts);
            Box::new(move |s| {
                if let Err(error) = result {
                    s.notify(&error);
                }
            })
        });
    }

    pub(crate) fn account_rows(&self) -> Vec<(String, String, String, String)> {
        self.team
            .accounts
            .values()
            .map(|account| {
                (
                    account.account_key(),
                    account.server_name.clone(),
                    account.origin.clone(),
                    account.member_email.clone(),
                )
            })
            .collect()
    }

    pub(crate) fn open_password_dialog(&mut self, account_key: &str) {
        if !self.team.accounts.contains_key(account_key) {
            return;
        }
        self.show(Dialog::TeamPassword);
        self.team.password_account = Some(account_key.to_owned());
        self.detail.clear();
        self.team.connect_password.clear();
        self.team.connect_password_confirm.clear();
        self.team.otp_input.clear();
    }

    pub(crate) fn change_server_password(&mut self) {
        let accounts = self.account_rows();
        match accounts.len() {
            0 => self.notify("Connect a server first."),
            1 => self.open_password_dialog(&accounts[0].0),
            _ => {
                self.settings();
                self.settings_page = crate::settings::Page::Account;
                self.refresh_all_account_keys();
            }
        }
    }

    pub(crate) fn open_create_collection_dialog(&mut self, account_key: Option<String>) {
        if self.team.accounts.is_empty() {
            return self.notify("Connect a server first.");
        }
        self.show(Dialog::TeamCreateCollection);
        let key = account_key
            .filter(|key| self.team.accounts.contains_key(key))
            .or_else(|| self.team.accounts.keys().next().cloned());
        self.team.create_account = key;
        self.team.create_default_role = Role::Viewer;
        self.input.clear();
    }

    pub(crate) fn open_access_dialog(
        &mut self,
        account_key: &str,
        workspace_id: &str,
        workspace_name: &str,
    ) {
        let is_admin = self
            .team
            .links
            .values()
            .find(|link| link.account() == account_key && link.workspace_id == workspace_id)
            .map(|link| link.is_admin)
            .or_else(|| {
                self.team
                    .available
                    .get(account_key)
                    .and_then(|list| list.iter().find(|a| a.id == workspace_id))
                    .map(|a| a.is_admin)
            })
            .unwrap_or(false);
        if !is_admin {
            return self.notify("Only the collection owner or server admin can manage access.");
        }
        self.show(Dialog::TeamAccess);
        self.team.access_target = Some((
            account_key.to_owned(),
            workspace_id.to_owned(),
            workspace_name.to_owned(),
        ));
        self.team.access_state = None;
        self.team.invite_email.clear();
        self.team.invite_role = None;
        self.refresh_access();
    }

    pub(crate) fn open_access_for_active(&mut self) {
        let Some(link) = self.link().cloned() else {
            return self.notify("Open a shared collection first.");
        };
        if !link.is_admin {
            return self.notify("Only the collection owner or server admin can manage access.");
        }
        self.open_access_dialog(&link.account(), &link.workspace_id, &link.name);
    }

    fn refresh_access(&mut self) {
        let Some((account_key, workspace_id, _)) = self.team.access_target.clone() else {
            return;
        };
        let Some(account) = self.team.accounts.get(&account_key).cloned() else {
            return self.notify("The server account is no longer connected.");
        };
        let cached = self.team.keys.get(&account_key).cloned();
        let attempt = self.team.attempt;
        self.team.busy = true;
        self.team.spawn(move || {
            let result = cached
                .map_or_else(|| vault::get(&account_key), Ok)
                .and_then(|token| account.workspace_access(&token, &workspace_id));
            Box::new(move |s| {
                s.team.busy = false;
                if s.team.attempt != attempt || s.dialog != Dialog::TeamAccess {
                    return;
                }
                match result {
                    Ok(access) => s.team.access_state = Some(access),
                    Err(e) => s.notify(&e),
                }
            })
        });
    }

    fn access_job(
        &mut self,
        job: impl FnOnce(&ServerAccount, &str) -> Result<(), String> + Send + 'static,
        apply: impl FnOnce(&mut State) + Send + 'static,
    ) {
        if self.team.busy {
            return;
        }
        let Some((account_key, _, _)) = self.team.access_target.clone() else {
            return;
        };
        let Some(account) = self.team.accounts.get(&account_key).cloned() else {
            return self.notify("The server account is no longer connected.");
        };
        let cached = self.team.keys.get(&account_key).cloned();
        let attempt = self.team.attempt;
        self.team.busy = true;
        self.team.spawn(move || {
            let result = cached
                .map_or_else(|| vault::get(&account_key), Ok)
                .and_then(|token| job(&account, &token));
            Box::new(move |s| {
                s.team.busy = false;
                if s.team.attempt != attempt || s.dialog != Dialog::TeamAccess {
                    return;
                }
                match result {
                    Ok(()) => apply(s),
                    Err(e) => s.notify(&e),
                }
            })
        });
    }

    pub(crate) fn update_access_default_role(&mut self, role: Role) {
        let Some((_, workspace_id, _)) = self.team.access_target.clone() else {
            return;
        };
        let workspace_id_job = workspace_id.clone();
        self.access_job(
            move |account, token| {
                account
                    .update_default_role(token, &workspace_id_job, role)
                    .map(drop)
            },
            move |s| {
                if let Some(state) = &mut s.team.access_state {
                    state.default_role = role;
                }
                let target = s.team.access_target.as_ref().map(|t| t.0.clone());
                if let Some(account_key) = target {
                    for link in s.team.links.values_mut() {
                        if link.account() == account_key && link.workspace_id == workspace_id {
                            link.default_role = role;
                            link.changed();
                        }
                    }
                    if let Some(list) = s.team.available.get_mut(&account_key) {
                        for assignment in list {
                            if assignment.id == workspace_id {
                                assignment.default_role = role;
                            }
                        }
                    }
                }
                s.notify("Default access updated.");
            },
        );
    }

    pub(crate) fn invite_access_member(&mut self) {
        let Some((_, workspace_id, _)) = self.team.access_target.clone() else {
            return;
        };
        let email = self.team.invite_email.trim().to_owned();
        if email.is_empty() {
            return self.notify("Enter the colleague's email address.");
        }
        let role = self.team.invite_role;
        self.access_job(
            move |account, token| {
                account
                    .invite_member(token, &workspace_id, &email, role)
                    .map(drop)
            },
            move |s| {
                s.team.invite_email.clear();
                s.team.invite_role = None;
                s.notify("Invited member.");
                s.refresh_access();
            },
        );
    }

    pub(crate) fn set_access_member_role(&mut self, member_id: String, role: Option<Role>) {
        let Some((_, workspace_id, _)) = self.team.access_target.clone() else {
            return;
        };
        let member_id_job = member_id.clone();
        self.access_job(
            move |account, token| {
                account
                    .update_member_role(token, &workspace_id, &member_id_job, role)
                    .map(drop)
            },
            move |s| {
                let default_role = s
                    .team
                    .access_state
                    .as_ref()
                    .map(|state| state.default_role)
                    .unwrap_or(Role::Viewer);
                if let Some(state) = &mut s.team.access_state
                    && let Some(member) =
                        state.members.iter_mut().find(|m| m.member_id == member_id)
                {
                    member.role_override = role;
                    member.effective_role = role.unwrap_or(default_role);
                }
                s.notify("Access updated.");
            },
        );
    }

    pub(crate) fn remove_access_member(&mut self, member_id: String) {
        let Some((_, workspace_id, _)) = self.team.access_target.clone() else {
            return;
        };
        let member_id_job = member_id.clone();
        self.access_job(
            move |account, token| account.remove_member(token, &workspace_id, &member_id_job),
            move |s| {
                if let Some(state) = &mut s.team.access_state {
                    state.members.retain(|m| m.member_id != member_id);
                }
                s.notify("Removed member access.");
            },
        );
    }

    pub(crate) fn confirm_password_change(&mut self) {
        if self.team.busy {
            return;
        }
        let Some(account_key) = self.team.password_account.clone() else {
            return;
        };
        let Some(account) = self.team.accounts.get(&account_key).cloned() else {
            return self.notify("The server account is no longer connected.");
        };
        let current = self.detail.clone();
        let new = self.team.connect_password.clone();
        let confirm = self.team.connect_password_confirm.clone();
        let otp = self.team.otp_input.trim().to_owned();
        if current.is_empty() {
            return self.notify("Enter your current password.");
        }
        if !(8..=256).contains(&new.len()) {
            return self.notify("New password must be between 8 and 256 characters.");
        }
        if new != confirm {
            return self.notify("New passwords do not match.");
        }
        self.detail.clear();
        self.team.connect_password.clear();
        self.team.connect_password_confirm.clear();
        let cached = self.team.keys.get(&account_key).cloned();
        let attempt = self.team.attempt;
        self.team.busy = true;
        self.team.spawn(move || {
            let result = cached
                .map_or_else(|| vault::get(&account_key), Ok)
                .map_err(backend::AuthError::message)
                .and_then(|token| {
                    account.change_password(
                        &token,
                        &current,
                        &new,
                        (!otp.is_empty()).then_some(otp.as_str()),
                    )
                });
            Box::new(move |s| {
                s.team.busy = false;
                if s.team.attempt != attempt || s.dialog != Dialog::TeamPassword {
                    return;
                }
                match result {
                    Ok(()) => {
                        s.dismiss();
                        s.notify("Password changed.");
                    }
                    Err(error) => {
                        if matches!(
                            error.code,
                            Some("two_factor_required" | "invalid_two_factor")
                        ) {
                            s.detail = current.clone();
                            s.team.connect_password = new.clone();
                            s.team.connect_password_confirm = confirm.clone();
                        }
                        s.notify(&error.message);
                    }
                }
            })
        });
    }

    pub(crate) fn confirm_create_collection(&mut self) {
        if self.team.busy {
            return;
        }
        let Some(account_key) = self.team.create_account.clone() else {
            return self.notify("Choose a connected server.");
        };
        let Some(account) = self.team.accounts.get(&account_key).cloned() else {
            return self.notify("The server account is no longer connected.");
        };
        let name = self.input.trim().to_owned();
        if name.is_empty() || name.chars().count() > 128 || name.chars().any(char::is_control) {
            return self.notify("Use a collection name with 1 to 128 characters.");
        }
        let role = self.team.create_default_role;
        let cached = self.team.keys.get(&account_key).cloned();
        let attempt = self.team.attempt;
        self.input.clear();
        self.team.busy = true;
        self.team.spawn(move || {
            let result = cached
                .map_or_else(|| vault::get(&account_key), Ok)
                .and_then(|token| account.create_collection(&token, &name, role));
            Box::new(move |s| {
                s.team.busy = false;
                if s.team.attempt != attempt {
                    return;
                }
                match result {
                    Ok((info, link, assignment)) => {
                        if let Some(list) = s.team.available.get_mut(&account_key) {
                            list.retain(|a| a.id != assignment.id);
                        }
                        s.team.opened(&info.id, Some(link));
                        if !s.workspaces.iter().any(|w| w.id == info.id) {
                            s.workspaces.push(info.clone());
                        }
                        s.team.schedule.entry(info.id.clone()).or_default().next = None;
                        s.dismiss();
                        s.switch_workspace(&info.id);
                        s.notify("Created shared collection.");
                    }
                    Err(e) => s.notify(&e),
                }
            })
        });
    }

    pub(crate) fn account_keys_list(&self, account_key: &str) -> Vec<shared::AccountKey> {
        self.team
            .account_keys
            .get(account_key)
            .cloned()
            .unwrap_or_default()
    }

    pub(crate) fn refresh_all_account_keys(&mut self) {
        let keys: Vec<_> = self.team.accounts.keys().cloned().collect();
        for key in keys {
            self.refresh_account_keys(&key);
        }
    }

    pub(crate) fn refresh_account_keys(&mut self, account_key: &str) {
        if self.team.key_jobs.contains(account_key) {
            return;
        }
        let Some(account) = self.team.accounts.get(account_key).cloned() else {
            return;
        };
        let cached = self.team.keys.get(account_key).cloned();
        let key = account_key.to_owned();
        self.team.key_jobs.insert(key.clone());
        self.team.spawn(move || {
            let result = cached
                .map_or_else(|| vault::get(&key), Ok)
                .and_then(|token| {
                    account
                        .list_keys(&token)
                        .map(|keys| (keys, token))
                        .map_err(|e| e.to_string())
                });
            Box::new(move |s| {
                s.team.key_jobs.remove(&key);
                match result {
                    Ok((keys, token)) => {
                        s.team.keys.entry(key.clone()).or_insert(token);
                        s.team.account_keys.insert(key, keys);
                    }
                    Err(error) => {
                        if s.settings_page == crate::settings::Page::Account {
                            s.notify(&error);
                        }
                    }
                }
            })
        });
    }

    pub(crate) fn open_create_key_dialog(&mut self, account_key: &str) {
        if !self.team.accounts.contains_key(account_key) {
            return;
        }
        self.show(Dialog::TeamCreateKey);
        self.team.create_key_account = Some(account_key.to_owned());
        self.team.create_key_label.clear();
        self.team.create_key_days.clear();
        self.team.created_key = None;
    }

    pub(crate) fn confirm_create_key(&mut self) {
        if self.team.busy {
            return;
        }
        let Some(account_key) = self.team.create_key_account.clone() else {
            return;
        };
        let Some(account) = self.team.accounts.get(&account_key).cloned() else {
            return self.notify("The server account is no longer connected.");
        };
        let label = {
            let trimmed = self.team.create_key_label.trim().to_owned();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        };
        if label
            .as_ref()
            .is_some_and(|label| label.chars().count() > 128 || label.chars().any(char::is_control))
        {
            return self.notify("Use a label with 1 to 128 characters.");
        }
        let days_text = self.team.create_key_days.trim().to_owned();
        let days = if days_text.is_empty() {
            None
        } else {
            match days_text.parse::<i64>() {
                Ok(days) if (1..=365).contains(&days) => Some(days),
                _ => {
                    return self.notify("Choose 1 to 365 days, or leave empty for no expiry.");
                }
            }
        };
        let cached = self.team.keys.get(&account_key).cloned();
        let attempt = self.team.attempt;
        self.team.busy = true;
        self.team.spawn(move || {
            let result = cached
                .map_or_else(|| vault::get(&account_key), Ok)
                .and_then(|token| account.create_key(&token, label.as_deref(), days));
            Box::new(move |s| {
                s.team.busy = false;
                if s.team.attempt != attempt || s.dialog != Dialog::TeamCreateKey {
                    return;
                }
                match result {
                    Ok(created) => {
                        let entry = shared::AccountKey {
                            id: created.id.clone(),
                            label: created.label.clone(),
                            created_at: created.created_at,
                            expires_at: created.expires_at,
                            last_used_at: None,
                            revoked: false,
                            kind: "api_key".into(),
                            current: false,
                        };
                        let list = s.team.account_keys.entry(account_key.clone()).or_default();
                        list.retain(|key| key.id != entry.id);
                        list.insert(0, entry);
                        s.team.created_key = Some(created);
                    }
                    Err(error) => s.notify(&error),
                }
            })
        });
    }

    pub(crate) fn revoke_account_key(&mut self, account_key: &str, id: &str) {
        let Some(account) = self.team.accounts.get(account_key).cloned() else {
            return self.notify("The server account is no longer connected.");
        };
        let cached = self.team.keys.get(account_key).cloned();
        let account_key = account_key.to_owned();
        let id = id.to_owned();
        let job_key = format!("revoke:{account_key}:{id}");
        if self.team.key_jobs.contains(&job_key) {
            return;
        }
        self.team.key_jobs.insert(job_key.clone());
        self.team.spawn(move || {
            let result = cached
                .map_or_else(|| vault::get(&account_key), Ok)
                .and_then(|token| account.revoke_key(&token, &id));
            Box::new(move |s| {
                s.team.key_jobs.remove(&job_key);
                match result {
                    Ok(()) => {
                        if let Some(list) = s.team.account_keys.get_mut(&account_key) {
                            for key in list {
                                if key.id == id {
                                    key.revoked = true;
                                }
                            }
                        }
                        s.notify("API key revoked.");
                    }
                    Err(error) => s.notify(&error),
                }
            })
        });
    }

    pub(crate) fn refresh_account(&mut self, account_key: &str) {
        if self.team.busy {
            return;
        }
        if !self.team.accounts.contains_key(account_key) {
            return;
        }
        self.team.account_poll.remove(account_key);
        self.poll_account(account_key.to_owned());
    }

    pub(crate) fn sign_out_account(&mut self, account_key: &str) {
        if self.team.busy {
            return self.notify("Another server task is running.");
        }
        let Some(account) = self.team.accounts.get(account_key).cloned() else {
            return;
        };
        let ids: Vec<_> = self
            .team
            .links
            .iter()
            .filter(|(_, l)| l.account() == account_key)
            .map(|(id, _)| id.clone())
            .collect();
        if ids
            .iter()
            .any(|id| self.team.schedule.get(id).is_some_and(|s| s.running))
        {
            return self.notify("Sync in progress. Try again in a moment.");
        }
        let token = self.team.keys.get(account_key).cloned();
        let job = PendingDisconnect {
            ids,
            account: account_key.to_owned(),
            forget_key: true,
            reopen_connections: true,
            sign_out: true,
            origin: account.origin,
            instance_id: account.instance_id,
            token,
            session: account.session,
        };
        if job.ids.iter().any(|id| id == self.workspace_id()) {
            self.team.pending_disconnect = Some(job);
            if !self.switch_workspace(storage::DEFAULT_WORKSPACE) {
                self.team.pending_disconnect = None;
            }
            return;
        }
        self.execute_disconnect(job);
    }

    pub(super) fn fetch_team_history(&mut self, attempt: u64, before: Option<u64>) {
        let Some(link) = self.link().cloned() else {
            return;
        };
        let id = self.workspace_id().to_owned();
        let account = link.account();
        let cached = self.team.keys.get(&account).cloned();
        self.team.spawn(move || {
            let rows = cached
                .map_or_else(|| vault::get(&account), Ok)
                .and_then(|key| link.history(&key, before));
            Box::new(move |s| {
                if id == s.workspace_id() && !s.team_blocked() {
                    s.received_team_history(attempt, rows)
                }
            })
        });
    }
}
