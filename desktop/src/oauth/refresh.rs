//! UI-owned single flight per immutable keyring ID. No worker ever mutates a workspace.
use super::*;
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

const FAILED: &str = "OAuth refresh failed. Open OAuth 2.0 and authorize again.";
pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Clone, PartialEq)]
pub(crate) struct Binding {
    workspace: String,
    environment: String,
    id: String,
    pub name: String,
}
impl Binding {
    pub fn resolve(s: &App, r: &model::Request) -> Option<Self> {
        if r.auth != model::Auth::Bearer {
            return None;
        }
        let name = r
            .auth_value
            .trim()
            .strip_prefix("{{")?
            .strip_suffix("}}")?
            .trim();
        let find = |index: usize| {
            s.ws.environments[index]
                .variables
                .iter()
                .find(|v| v.name == name)
        };
        let (env, v) = if s.ws.selected != 0
            && let Some(v) = find(s.ws.selected)
        {
            (s.ws.selected, v)
        } else {
            if s.ws
                .folder_details
                .get(r.folder.split('/').next()?)
                .is_some_and(|d| d.variables.iter().any(|(k, _)| k == name))
            {
                return None;
            }
            (0, find(0)?)
        };
        if !v.secret || !s.oauth_accounts.get(&v.id)?.automatic {
            return None;
        }
        Some(Self {
            workspace: s.workspace_id().into(),
            environment: s.ws.environments[env].name.clone(),
            id: v.id.clone(),
            name: name.into(),
        })
    }
    fn current<'a>(&self, s: &'a App) -> Option<(&'a Session, &'a str)> {
        if s.workspace_id() != self.workspace {
            return None;
        }
        let v =
            s.ws.environments
                .iter()
                .find(|e| e.name == self.environment)?
                .variables
                .iter()
                .find(|v| v.secret && v.id == self.id && v.name == self.name)?;
        let session = s.oauth_accounts.get(&self.id)?;
        session.automatic.then_some((session, &v.value))
    }
}

pub(crate) enum Waiter {
    Tab(u64, u64),
    Runner(Arc<AtomicBool>, mpsc::Sender<Result<String, String>>),
}
impl Waiter {
    fn live(&self, s: &App) -> bool {
        match self {
            Self::Tab(id, num) => s.waiting(*id, *num),
            Self::Runner(flag, _) => !flag.load(Ordering::SeqCst),
        }
    }
    fn finish(self, s: &mut App, result: Result<String, String>) {
        if !self.live(s) {
            return;
        }
        match self {
            Self::Tab(id, num) => s.dispatch(id, num, result),
            Self::Runner(_, reply) => {
                let _ = reply.send(result);
            }
        }
    }
}
#[derive(Default)]
pub(crate) struct Queue(BTreeMap<String, Flight>);
impl Queue {
    pub fn active(&self) -> bool {
        !self.0.is_empty()
    }
    pub(super) fn busy(&self, id: &str) -> bool {
        self.0.contains_key(id)
    }
}
struct Flight {
    binding: Binding,
    original: (Session, String),
    waiters: Vec<Waiter>,
    cancel: transport::Cancel,
    rx: Receiver<Result<Tokens, String>>,
}

pub(crate) fn ensure(s: &mut App, binding: Binding, waiter: Waiter) {
    if !waiter.live(s) {
        return;
    }
    let fail = |s: &mut App, w: Waiter| w.finish(s, Err(FAILED.into()));
    let Some((session, access)) = binding.current(s) else {
        return fail(s, waiter);
    };
    if session.expires_at.is_some_and(|end| end > now() + 30) {
        return waiter.finish(s, Ok(access.to_owned()));
    }
    if s.dialog == Dialog::OAuth
        && (s.oauth.pending.is_some() || s.oauth.ready.is_some())
        && s.oauth
            .saved
            .as_ref()
            .is_some_and(|saved| saved.refresh == session.refresh && saved.form == session.form)
    {
        return fail(s, waiter);
    }
    let original = (session.clone(), access.to_owned());
    // A cancel and a fresh Send can arrive before the next poll. Don't attach
    // the replacement attempt to a flight with no remaining consumers.
    if s.refreshes
        .0
        .get(&binding.id)
        .is_some_and(|f| !f.waiters.iter().any(|w| w.live(s)))
        && let Some(abandoned) = s.refreshes.0.remove(&binding.id)
    {
        abandoned.cancel.cancel();
    }
    if let Some(flight) = s.refreshes.0.get_mut(&binding.id) {
        if flight.binding != binding || flight.original != original {
            return fail(s, waiter);
        }
        flight.waiters.push(waiter);
        return;
    }
    let session = &original.0;
    let Ok(request) = session.form.request(None, Some(&session.refresh)) else {
        return fail(s, waiter);
    };
    let Some(client) = &s.network else {
        return fail(s, waiter);
    };
    let (tx, rx) = mpsc::channel();
    let cancel = client.send(request, Default::default(), 30, move |r| {
        let _ = tx.send(grant::parse(r));
    });
    s.refreshes.0.insert(
        binding.id.clone(),
        Flight {
            binding,
            original,
            waiters: vec![waiter],
            cancel,
            rx,
        },
    );
}

pub(crate) fn tick(s: &mut App) -> bool {
    for (id, mut flight) in std::mem::take(&mut s.refreshes.0) {
        flight.waiters.retain(|w| w.live(s));
        let current = flight.binding.current(s).is_some_and(|(session, access)| {
            session == &flight.original.0 && access == flight.original.1
        });
        let result = if !current || flight.waiters.is_empty() {
            flight.cancel.cancel();
            Err(FAILED.into())
        } else {
            match flight.rx.try_recv() {
                Err(TryRecvError::Empty) => {
                    s.refreshes.0.insert(id, flight);
                    continue;
                }
                Ok(Ok(tokens)) => rotate(s, &id, tokens),
                _ => Err(FAILED.into()),
            }
        };
        for waiter in flight.waiters {
            waiter.finish(s, result.clone());
        }
    }
    !s.refreshes.0.is_empty()
}

fn rotate(s: &mut App, id: &str, tokens: Tokens) -> Result<String, String> {
    let session = s.oauth_accounts.get_mut(id).ok_or(FAILED)?;
    let old = session.clone();
    if !tokens.refresh.is_empty() {
        session.refresh = tokens.refresh;
        if session.form.grant == Grant::Refresh {
            session.form.manual_refresh.clone_from(&session.refresh);
        }
    }
    session.expires_at = tokens.expires_at;
    if let Some(saved) = &mut s.oauth.saved
        && saved.refresh == old.refresh
        && saved.form == old.form
        && saved.environment == old.environment
        && saved.variable == old.variable
    {
        saved.refresh.clone_from(&session.refresh);
        saved.expires_at = session.expires_at;
        if s.oauth.form == saved.form {
            s.oauth.form = session.form.clone();
        }
        saved.form = session.form.clone();
    }
    let mut previous = String::new();
    for v in
        s.ws.environments
            .iter_mut()
            .flat_map(|e| &mut e.variables)
            .filter(|v| v.id == id && v.secret)
    {
        previous = std::mem::replace(&mut v.value, tokens.access.clone());
    }
    for v in s
        .envs
        .iter_mut()
        .flat_map(|e| &mut e.variables)
        .filter(|v| v.id == id && v.secret && v.value == previous)
    {
        v.value.clone_from(&tokens.access);
    }
    let record = encode(session, &tokens.access);
    s.persist_rotation(id, record);
    if tokens.expires_at.is_some_and(|end| end <= now()) {
        return Err(FAILED.into());
    }
    Ok(tokens.access)
}
