//! Network jobs work on immutable copies. Only the current owner can accept a reply.
mod backend;
mod panel;
#[cfg(test)]
pub(crate) mod tests;
mod vault;

use super::{Dialog, SavePrompt, State};
pub(crate) use backend::Link;
use backend::Selection;
use model::sharing;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    thread,
    time::{Duration, Instant},
};
use sync_client::{Choice, Conflict};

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
}

#[derive(Default)]
pub(super) struct Team {
    links: BTreeMap<String, Link>,
    keys: BTreeMap<String, String>,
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
        self.attempt += 1;
        self.selection = None;
        self.review = None;
        self.merge = false;
        self.trust.clear();
        self.trust_cards.clear();
    }

    pub(super) fn spawn(&mut self, job: impl FnOnce() -> Completion + Send + 'static) {
        self.jobs.push(thread::spawn(job));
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
        if !self.team.jobs.is_empty() {
            tx.wake_at(now + 0.08)
        } else if !self.team.links.is_empty() {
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
                        link.exchange(&key)?;
                        Ok(link)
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
                            return Ok(live);
                        }
                        live.exchange(&key)?;
                        if live.generation == generation {
                            return Ok(live);
                        }
                        let mut store = storage::Store::open(&id)?;
                        let latest = Link::load(&store)?.ok_or("No workspace link.")?;
                        if latest.generation != generation {
                            return Ok(latest);
                        }
                        let mut ws = store.load()?;
                        if latest.queue.items() != live.queue.items() {
                            live.apply(&mut ws)?;
                        }
                        store.commit_sync(&ws, &[], &[], &live.encode()?)?;
                        Ok(live)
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
        result: Result<Link, String>,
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
        let outcome = result.and_then(|link| {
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
