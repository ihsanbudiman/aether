//! OAuth refresh credentials can be stored alongside an access token with explicit consent.
mod callback;
mod refresh;
pub(crate) use refresh::{Binding, Queue, Waiter, ensure, tick};
mod grant;
mod view;

use crate::{State as App, state::Dialog};
use grant::{Code, Form, Grant, Tokens};
use rune::Tx;
use std::sync::mpsc::{self, Receiver, TryRecvError};
pub use view::panel;

#[derive(Default)]
pub struct State {
    form: Form,
    variable: String,
    pending: Option<Pending>,
    ready: Option<Tokens>,
    saved: Option<Session>,
    remember: bool,
    automatic: bool,
    error: String,
}
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Session {
    #[serde(skip)]
    tab: u64,
    // The keyring lookup, never a stored field or a reusable variable name,
    // determines which credential this session belongs to.
    #[serde(skip)]
    id: String,
    environment: String,
    variable: String,
    form: Form,
    refresh: String,
    #[serde(default)]
    automatic: bool,
    #[serde(default)]
    expires_at: Option<u64>,
}
enum Pending {
    Login(callback::Login),
    Exchange(transport::Cancel, Receiver<Result<Tokens, String>>, String),
}

// The keyring holds one record per secret ID. A workspace only knows the
// opaque ID. The normal request and variable paths see the access token alone.
pub(crate) type Accounts = std::collections::BTreeMap<String, Session>;
pub(crate) fn encode(account: &Session, access: &str) -> String {
    serde_json::to_string(&(account, access)).expect("string fields serialize")
}
pub(crate) fn decode(s: &mut App, id: &str, value: String) -> Option<String> {
    if !id.starts_with("oauth-") {
        return Some(value);
    }
    let (mut session, access): (Session, String) = serde_json::from_str(&value).ok()?;
    session.id = id.into();
    s.oauth_accounts.insert(id.into(), session);
    Some(access)
}
impl Session {
    fn matches(&self, s: &App) -> bool {
        let env = &s.ws.environments[s.ws.selected];
        self.tab == s.tab().id
            && self.environment == env.name
            && s.tab().request.auth == model::Auth::Bearer
            && s.tab().request.auth_value == format!("{{{{{}}}}}", self.variable)
            && env
                .variables
                .iter()
                .any(|v| v.secret && v.id == self.id && v.name == self.variable)
    }
}
pub(crate) fn invalidate_replaced_session(s: &mut App) {
    if s.oauth
        .saved
        .as_ref()
        .is_some_and(|saved| !saved.matches(s))
    {
        s.oauth.saved = None;
    }
}
fn current_account(s: &App) -> Option<(&model::Variable, &Session)> {
    let req = &s.tab().request;
    if req.auth != model::Auth::Bearer {
        return None;
    }
    let var = s.ws.environments[s.ws.selected]
        .variables
        .iter()
        .find(|v| v.secret && req.auth_value == format!("{{{{{}}}}}", v.name))?;
    Some((var, s.oauth_accounts.get(&var.id)?))
}
fn forget(s: &mut App) {
    if let Some((var, _)) = current_account(s) {
        let id = var.id.clone();
        s.envs = s.ws.environments.clone();
        s.env_index = s.ws.selected;
        if let Some(var) = s.envs[s.env_index]
            .variables
            .iter_mut()
            .find(|v| v.id == id)
        {
            var.id = model::id();
            s.commit_environments();
        }
    }
    s.oauth = State {
        variable: "oauth_token".into(),
        ..Default::default()
    };
    s.fields.clear();
}

pub fn open(s: &mut App) {
    if s.config().is_some() {
        return s.notify("Select a request before authorizing.");
    }
    s.show(Dialog::OAuth);
    if let Some((var, session)) = current_account(s) {
        let mut session = session.clone();
        session.tab = s.tab().id;
        session.variable = var.name.clone();
        session.environment = s.ws.environments[s.ws.selected].name.clone();
        s.oauth.automatic = session.automatic;
        s.oauth.saved = Some(session);
        s.oauth.remember = true;
    }
    invalidate_replaced_session(s);
    if let Some(session) = &s.oauth.saved {
        s.oauth.form = session.form.clone();
        s.oauth.variable = session.variable.clone();
    } else {
        s.oauth.variable = "oauth_token".into();
    }
}

pub fn dismiss(state: &mut State) {
    if let Some(Pending::Exchange(cancel, _, _)) = state.pending.take() {
        cancel.cancel();
    }
    *state = State {
        saved: state.saved.take(),
        ..Default::default()
    };
}

fn begin(s: &mut App, refresh: bool) -> Result<(), String> {
    if s.oauth.pending.is_some() {
        return Ok(());
    }
    if current_account(s).is_some_and(|(v, _)| s.refreshes.busy(&v.id)) {
        return Err("Automatic refresh is running. Wait for it to finish.".into());
    }
    let form = &s.oauth.form;
    if refresh {
        let saved = s
            .oauth
            .saved
            .as_ref()
            .filter(|saved| saved.form == *form && saved.matches(s))
            .ok_or("Reauthorize after changing client settings.")?;
        exchange(s, None, Some(saved.refresh.clone()))
    } else {
        match form.grant {
            Grant::Pkce => {
                let login = callback::start(form)?;
                s.oauth.pending = Some(Pending::Login(login));
                Ok(())
            }
            Grant::Client => exchange(s, None, None),
            Grant::Refresh => exchange(s, None, Some(form.manual_refresh.clone())),
        }
    }
}

fn exchange(s: &mut App, code: Option<Code>, refresh: Option<String>) -> Result<(), String> {
    let request = s.oauth.form.request(code, refresh.as_deref())?;
    if s.network.is_none() {
        s.network = Some(transport::Client::new()?);
    }
    let (send, receive) = mpsc::channel();
    let client = s.network.as_ref().ok_or("HTTP client is unavailable.")?;
    let cancel = client.send(request, Default::default(), 30, move |r| {
        let _ = send.send(grant::parse(r));
    });
    s.oauth.pending = Some(Pending::Exchange(
        cancel,
        receive,
        refresh.unwrap_or_default(),
    ));
    Ok(())
}

fn update(s: &mut App) -> Result<bool, String> {
    match s.oauth.pending.as_ref() {
        Some(Pending::Login(login)) => {
            let result = match login.result.try_recv() {
                Ok(r) => r,
                Err(TryRecvError::Empty) => return Ok(false),
                Err(_) => Err("Authorization listener stopped."),
            };
            s.oauth.pending = None;
            exchange(s, Some(result?), None)?;
        }
        Some(Pending::Exchange(_, receive, previous)) => {
            let result = match receive.try_recv() {
                Ok(r) => r,
                Err(TryRecvError::Empty) => return Ok(false),
                Err(_) => Err("Token exchange stopped.".into()),
            };
            // Providers need not return a new refresh token on every use.
            let previous = previous.clone();
            s.oauth.pending = None;
            let mut tokens = result?;
            if tokens.refresh.is_empty() {
                tokens.refresh = previous;
            }
            s.oauth.ready = Some(tokens);
            s.fields.clear();
        }
        None => return Ok(false),
    }
    Ok(true)
}

pub fn poll(s: &mut App, now: f64, tx: &mut Tx) -> bool {
    let changed = match update(s) {
        Ok(changed) => changed,
        Err(e) => {
            s.oauth.error = e;
            true
        }
    };
    if s.oauth.pending.is_some() {
        tx.wake_at(now + 0.06);
    }
    changed
}

fn apply(s: &mut App) -> Result<(), String> {
    let name = s.oauth.variable.trim().to_owned();
    if name.is_empty()
        || name.len() > 128
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    {
        return Err(
            "Use a variable name with letters, digits, dots, dashes or underscores.".into(),
        );
    }
    if s.ws.selected == 0
        && s.ws
            .folder_details
            .get(s.tab().request.folder.split('/').next().unwrap_or(""))
            .is_some_and(|details| details.variables.iter().any(|(key, _)| key == &name))
    {
        return Err(
            "A collection variable shadows this workspace name. Choose a different name.".into(),
        );
    }
    let env = &s.ws.environments[s.ws.selected];
    if env.variables.iter().any(|v| v.name == name && !v.secret) {
        return Err("This variable is plain text. Choose a new name for the secret.".into());
    }
    let tokens = s.oauth.ready.take().ok_or("Get a token first.")?;
    let mut form = s.oauth.form.clone();
    if form.grant == Grant::Refresh {
        form.manual_refresh = tokens.refresh.clone();
    }
    let remember = s.oauth.remember && !tokens.refresh.is_empty();
    let id = if remember {
        format!("oauth-{}", model::id())
    } else {
        model::id()
    };
    let session = Session {
        tab: s.tab().id,
        id: id.clone(),
        environment: env.name.clone(),
        variable: name.clone(),
        form,
        automatic: s.oauth.remember && s.oauth.automatic && tokens.expires_at.is_some(),
        expires_at: tokens.expires_at,
        refresh: tokens.refresh,
    };
    s.envs = s.ws.environments.clone();
    s.env_index = s.ws.selected;
    if remember {
        s.oauth_accounts.insert(id.clone(), session.clone());
    }
    let variables = &mut s.envs[s.env_index].variables;
    if let Some(old) = variables.iter_mut().find(|v| v.name == name) {
        old.id = id;
        old.value = tokens.access;
    } else {
        variables.push(model::Variable {
            name: name.clone(),
            secret: true,
            value: tokens.access,
            id,
        });
    }
    s.commit_environments();
    if s.dialog == Dialog::OAuth {
        return Err("Check environment names and variables before applying the token.".into());
    }
    s.oauth.saved = Some(session);
    s.edit(|r| {
        r.auth = model::Auth::Bearer;
        r.auth_value = format!("{{{{{name}}}}}");
        r.auth_key.clear();
    });
    s.tab_mut().section = 1;
    Ok(())
}

pub fn confirm(s: &mut App) {
    s.oauth.error.clear();
    let result = if s.oauth.ready.is_some() {
        apply(s)
    } else {
        begin(s, false)
    };
    if let Err(error) = result {
        s.oauth.error = error;
    }
}

#[cfg(test)]
mod tests;
