//! Timers live with the tab. Only immutable drafts go to the single FIFO writer.
use super::{Dialog, State, Tab};
use model::Request;

const QUIET: f64 = 0.8;
const MAX_WAIT: f64 = 5.;

#[derive(Default)]
pub(super) struct Tracker {
    key: Option<String>,
    last: Option<Request>,
    first: Option<f64>,
    changed: f64,
}

impl Tracker {
    fn observe(&mut self, now: f64, changed: bool) -> Option<f64> {
        if changed {
            self.first.get_or_insert(now);
            self.changed = now;
        }
        let deadline = (self.first? + MAX_WAIT).min(self.changed + QUIET);
        if now >= deadline {
            self.first = None;
        }
        Some(deadline)
    }
}

impl Tab {
    fn matches(&self, before: &Request) -> bool {
        match (&self.grpc, &before.protocol) {
            (Some(g), Some(p)) => {
                self.request.name == before.name
                    && self.request.folder == before.folder
                    && self.request.id == before.id
                    && self.request.revision == before.revision
                    && !g.changed(p)
            }
            _ => self.request == *before,
        }
    }

    pub(super) fn retire(&mut self, clear: &mut Vec<String>) {
        if let Some(key) = std::mem::take(&mut self.recovery).key {
            clear.push(key);
        }
    }
}

impl State {
    pub(super) fn checkpoint_tabs(&mut self, now: f64, tx: &mut rune::Tx) {
        let Some(worker) = &self.worker else { return };
        for tab in &mut self.tabs {
            if !tab.edited() {
                tab.retire(&mut self.clear_checkpoints);
                continue;
            }
            let changed = tab
                .recovery
                .last
                .as_ref()
                .is_none_or(|old| !tab.matches(old));
            if changed {
                tab.recovery.last = Some(tab.draft());
            }
            if let Some(deadline) = tab.recovery.observe(now, changed) {
                if deadline <= now {
                    let key = tab.recovery.key.get_or_insert_with(model::id).clone();
                    let request = tab.recovery.last.as_ref().unwrap();
                    match model::sharing::check_draft(&self.ws, request) {
                        Ok(()) => worker.checkpoint(key, request.clone()),
                        Err(e) => self.storage_error = e,
                    }
                } else {
                    tx.wake_at(deadline);
                }
            }
        }
        if !self.clear_checkpoints.is_empty() {
            self.persist();
        }
    }

    pub(super) fn keep_switch_drafts(&mut self) -> bool {
        let Some(worker) = &self.worker else {
            self.notify("Cannot keep drafts without workspace storage.");
            return false;
        };
        let drafts: Vec<_> = self
            .tabs
            .iter_mut()
            .filter(|t| t.edited())
            .map(|t| {
                let key = t.recovery.key.get_or_insert_with(model::id).clone();
                (key, t.draft())
            })
            .collect();
        for (_, draft) in &drafts {
            if let Err(e) = model::sharing::check_draft(&self.ws, draft) {
                self.notify(&e);
                return false;
            }
        }
        worker.private_drafts(drafts);
        true
    }

    pub(super) fn discard_checkpoints(&mut self) {
        for tab in &mut self.tabs {
            tab.retire(&mut self.clear_checkpoints);
        }
        if !self.clear_checkpoints.is_empty() {
            self.persist();
        }
    }

    pub fn recover(&mut self, restore: bool) {
        let Some(row) = self.recoveries.pop() else {
            return;
        };
        self.dismiss();
        if restore {
            // Always fork. The original may have moved, changed or disappeared.
            let blocked = self.team_flags().request_flagged(&self.ws, &row.request);
            let mut draft = row.request;
            let to = model::id();
            draft.id.clone_from(&to);
            draft.revision = 0;
            draft.name = format!("{} (recovered)", draft.name);
            self.push_private_copy(draft);
            self.tab_mut().recovery.key = Some(row.tab);
            if blocked && self.carry_team_flag(&to) {
                self.write_snapshot(None);
            }
            self.fields.clear();
        } else {
            self.clear_checkpoints.push(row.tab);
            self.persist();
        }
        if !self.recoveries.is_empty() {
            self.show(Dialog::Recovery);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_always_forks_even_when_original_is_missing_or_changed() {
        for has_original in [true, false] {
            let mut s = super::super::tests::workspace();
            let draft = Request {
                revision: 7,
                name: "pending".into(),
                ..Default::default()
            };
            if has_original {
                let mut saved = draft.clone();
                saved.revision = 8;
                saved.name = "newer".into();
                s.ws.requests.push(saved);
            }
            s.recoveries.push(storage::Checkpoint {
                tab: "old".into(),
                request: draft.clone(),
                omitted: false,
            });
            s.recover(true);
            assert_ne!(s.tab().request.id, draft.id);
            assert_eq!(s.tab().request.revision, 0);
            assert!(s.tab().edited());
            assert!(s.tab().running.is_none());
            assert!(s.ws.requests.iter().all(|r| r.name == "newer"));
            s.close(s.active);
            s.discard_and_close();
            assert_eq!(s.clear_checkpoints, ["old"]);
        }
    }

    #[test]
    fn quiet_period_and_continuous_typing_both_checkpoint() {
        let mut t = Tracker::default();
        assert_eq!(t.observe(0., true), Some(QUIET));
        for i in 1..=10 {
            let now = i as f64 / 2.;
            let deadline = t.observe(now, true).unwrap();
            assert_eq!(deadline <= now, i == 10);
        }
        assert_eq!(t.observe(6., false), None);
        t.observe(7., true);
        assert_eq!(t.observe(8., false), Some(7. + QUIET));
        assert_eq!(t.observe(9., false), None);
    }
}
