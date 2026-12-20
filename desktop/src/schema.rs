//! A schema belongs to one tab and one resolved HTTP context, never to disk.
use crate::{
    Dialog, State,
    dialogs::{frame, secondary},
    fields, oauth,
    ui::*,
};
use model::{Body, Request};
use rune::{Key, Tx};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
};

type Vars = BTreeMap<String, String>;
type Fingerprint = [u8; 32];
const INVALID: &str =
    "Schema unavailable. Check introspection permissions or continue editing manually.";
const LIMIT: &str = "Schema exceeds 1 MiB, 1,024 types, 8,192 members or 6 wrappers.";
const STALE: &str = "Endpoint or credentials changed. Fetch the schema again.";

#[derive(Default)]
pub struct Explorer {
    cache: Option<(Fingerprint, Schema)>,
    pending: Option<Pending>,
    pub(crate) cursor: usize,
    index: usize,
    all: bool,
    filter: String,
    error: String,
}
enum Pending {
    Auth(Arc<AtomicBool>, Receiver<Result<String, String>>),
    Fetch(
        Fingerprint,
        transport::Cancel,
        Receiver<Result<Schema, &'static str>>,
    ),
}
impl Explorer {
    pub(crate) fn is_pending(&self) -> bool {
        self.pending.is_some()
    }
    pub fn cancel(&mut self) {
        match self.pending.take() {
            Some(Pending::Auth(flag, _)) => flag.store(true, Ordering::SeqCst),
            Some(Pending::Fetch(_, handle, _)) => handle.cancel(),
            None => (),
        }
    }
}
#[derive(Default)]
struct Schema {
    query: String,
    mutation: String,
    types: BTreeMap<String, Vec<Field>>,
}
struct Field {
    name: String,
    target: String,
    signature: String,
}
fn name(value: &Value) -> Result<&str, &'static str> {
    value["name"]
        .as_str()
        .filter(|n| {
            !n.is_empty()
                && n.len() <= 128
                && n.bytes().enumerate().all(|(i, c)| {
                    c.is_ascii_alphabetic() || c == b'_' || (i > 0 && c.is_ascii_digit())
                })
        })
        .ok_or(INVALID)
}
fn reference(value: &Value, depth: u8) -> Result<(&str, String), &'static str> {
    if depth > 6 {
        return Err(LIMIT);
    }
    match value["kind"].as_str() {
        Some(kind @ ("NON_NULL" | "LIST")) => {
            let (target, label) = reference(&value["ofType"], depth + 1)?;
            Ok((
                target,
                if kind == "LIST" {
                    format!("[{label}]")
                } else {
                    format!("{label}!")
                },
            ))
        }
        _ => {
            let n = name(value)?;
            Ok((n, n.into()))
        }
    }
}
fn parse(body: &str) -> Result<Schema, &'static str> {
    if body.len() > transport::MAX_JSON_BYTES {
        return Err(LIMIT);
    }
    let root: Value = serde_json::from_str(body).map_err(|_| INVALID)?;
    if !root["errors"].is_null() {
        return Err(INVALID);
    }
    let data = &root["data"]["__schema"];
    let mut schema = Schema {
        query: name(&data["queryType"])?.into(),
        mutation: name(&data["mutationType"]).unwrap_or_default().into(),
        ..Default::default()
    };
    let types = data["types"].as_array().ok_or(INVALID)?;
    if types.len() > 1024 {
        return Err(LIMIT);
    }
    let mut remaining = 8192usize;
    for ty in types {
        let owner = name(ty)?;
        if owner.starts_with("__") {
            continue;
        }
        let fields = schema.types.entry(owner.into()).or_default();
        for f in ty["fields"].as_array().into_iter().flatten() {
            let args = f["args"].as_array().map_or(&[][..], Vec::as_slice);
            remaining = remaining.checked_sub(args.len() + 1).ok_or(LIMIT)?;
            let mut params = Vec::new();
            for a in args {
                params.push(format!("{}: {}", name(a)?, reference(&a["type"], 0)?.1));
            }
            let args = if params.is_empty() {
                String::new()
            } else {
                format!("({})", params.join(", "))
            };
            let key = name(f)?;
            let (target, label) = reference(&f["type"], 0)?;
            fields.push(Field {
                name: key.into(),
                target: target.into(),
                signature: format!("{owner}.{key}{args}: {label}"),
            });
        }
    }
    if !schema.types.contains_key(&schema.query) {
        return Err(INVALID);
    }
    Ok(schema)
}

// Follow selection sets while ignoring argument objects, strings and comments.
fn context<'a>(schema: &'a Schema, text: &str) -> Option<&'a str> {
    let mut root = &schema.query;
    let mut directive = false;
    let mut stack = Vec::new();
    let mut token = "";
    let mut parens = 0usize;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match c {
            '#' => {
                if !chars.by_ref().any(|(_, c)| c == '\n') {
                    return None;
                }
            }
            '"' => loop {
                match chars.next()?.1 {
                    '\\' => {
                        chars.next()?;
                    }
                    '"' => break,
                    _ => (),
                }
            },
            '(' => parens += 1,
            ')' => parens = parens.saturating_sub(1),
            _ if parens > 0 => (),
            '@' => directive = true,
            '{' => {
                if stack.len() >= 64 {
                    return None;
                }
                let next = if let Some(owner) = stack.last() {
                    schema
                        .types
                        .get(*owner)?
                        .iter()
                        .find(|f| f.name == token)?
                        .target
                        .as_str()
                } else {
                    root.as_str()
                };
                stack.push(next);
                token = "";
            }
            '}' => {
                stack.pop()?;
                if stack.is_empty() {
                    root = &schema.query;
                }
                token = "";
            }
            c if c == '_' || c.is_ascii_alphabetic() => {
                while chars
                    .peek()
                    .is_some_and(|(_, n)| *n == '_' || n.is_ascii_alphanumeric())
                {
                    chars.next();
                }
                // The directive name must not replace its field as the owner
                // of the following selection set.
                if directive {
                    directive = false;
                    continue;
                }
                let name = &text[at..chars.peek().map_or(text.len(), |p| p.0)];
                if stack.is_empty() && token.is_empty() && name == "mutation" {
                    root = &schema.mutation;
                }
                token = name;
            }
            _ => (),
        }
    }
    if parens != 0 {
        return None;
    }
    stack.last().copied().or(Some(root))
}
fn payload() -> String {
    let mut ty = "kind name".to_string();
    for _ in 0..6 {
        ty = format!("kind name ofType {{ {ty} }}");
    }
    let query = format!(
        "query RuneSchema {{ __schema {{ queryType {{ name }} mutationType {{ name }} types {{ name fields {{ name args {{ name type {{ {ty} }} }} type {{ {ty} }} }} }} }} }}"
    );
    serde_json::json!({"query":query}).to_string()
}
fn snapshot(s: &State) -> (Request, Vars, Fingerprint) {
    let mut r = s.tab().request.clone();
    s.ws.resolve_auth(&mut r);
    r.method = "POST".into();
    r.url = r.url.trim().into();
    r.body_kind = Body::Json;
    r.body = payload();
    r.parts.clear();
    r.file_path.clear();
    r.pre_script.clear();
    r.post_script.clear();
    let vars = s.ws.vars_for(&r.folder);
    let cookies = if r.options.cookies {
        s.network
            .as_ref()
            .and_then(|c| Some(c.cookies_for(&model::expand(&r.url, &vars).ok()?)))
    } else {
        None
    };
    let bytes = serde_json::to_vec(&(
        s.workspace_id(),
        s.tab().id,
        s.ws.selected,
        &r,
        &vars,
        cookies,
    ))
    .unwrap();
    let mut hash = [0; 32];
    hash.copy_from_slice(ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref());
    (r, vars, hash)
}
pub fn open(s: &mut State) {
    let cursor = s
        .fields
        .caret(s.tab().id, "graphql-query")
        .unwrap_or(s.tab().graphql_query.len());
    let key = snapshot(s).2;
    if s.tab().pane == crate::state::Pane::Response {
        s.tab_mut().pane = crate::state::Pane::Split;
    }
    s.tab_mut().section = 3;
    s.show(Dialog::Schema);
    let e = &mut s.tab_mut().schema;
    if e.cache.as_ref().is_some_and(|(k, _)| *k != key) {
        e.cache = None;
    }
    e.cursor = cursor;
    e.index = 0;
    e.all = false;
    e.filter.clear();
    e.error.clear();
}
pub fn fetch(s: &mut State, confirmed: bool) {
    let target = s.tab().request.clone();
    if !s.allow_team_send(&[&target]) {
        return;
    }
    if !confirmed && s.production() {
        s.show(Dialog::ProductionSchema);
        return;
    }
    s.dialog = Dialog::Schema;
    let (r, vars, _) = snapshot(s);
    let e = &mut s.tab_mut().schema;
    e.cancel();
    e.cache = None;
    e.error.clear();
    e.index = 0;
    if r.url.is_empty() || !r.missing(&vars).is_empty() {
        e.error = "Set the endpoint and missing HTTP variables first.".into();
        return;
    }
    if s.network.is_none() {
        s.network = transport::Client::new().ok();
    }
    if let Some(binding) = oauth::Binding::resolve(s, &r) {
        let (tx, rx) = mpsc::channel();
        let flag = Arc::new(AtomicBool::new(false));
        s.tab_mut().schema.pending = Some(Pending::Auth(flag.clone(), rx));
        oauth::ensure(s, binding, oauth::Waiter::Runner(flag, tx));
    } else {
        send(s);
    }
}
fn send(s: &mut State) {
    let target = s.tab().request.clone();
    if !s.allow_team_send(&[&target]) {
        return;
    }
    let (r, vars, key) = snapshot(s);
    let Some(client) = &s.network else {
        s.tab_mut().schema.error = "HTTP client unavailable.".into();
        return;
    };
    let (tx, rx) = mpsc::channel();
    let cancel = client.send_metadata(r, vars, s.ws.timeout, move |response| {
        let result = match response {
            Ok(r) if r.truncated => Err(LIMIT),
            Ok(r) if (200..300).contains(&r.status) => parse(&r.raw),
            _ => Err(INVALID),
        };
        let _ = tx.send(result);
    });
    s.tab_mut().schema.pending = Some(Pending::Fetch(key, cancel, rx));
}
fn update(s: &mut State) -> bool {
    let Some(pending) = s.tab_mut().schema.pending.take() else {
        return false;
    };
    match &pending {
        Pending::Auth(_, rx) => match rx.try_recv() {
            Ok(Ok(_)) => send(s),
            Ok(Err(e)) => s.tab_mut().schema.error = e,
            Err(TryRecvError::Empty) => {
                s.tab_mut().schema.pending = Some(pending);
                return false;
            }
            _ => s.tab_mut().schema.error = INVALID.into(),
        },
        Pending::Fetch(key, _, rx) => match rx.try_recv() {
            Ok(_) if snapshot(s).2 != *key => s.tab_mut().schema.error = STALE.into(),
            Ok(Ok(schema)) => s.tab_mut().schema.cache = Some((*key, schema)),
            Ok(Err(e)) => s.tab_mut().schema.error = e.into(),
            Err(TryRecvError::Empty) => {
                s.tab_mut().schema.pending = Some(pending);
                return false;
            }
            _ => s.tab_mut().schema.error = INVALID.into(),
        },
    }
    true
}
pub fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    if s.tab()
        .schema
        .cache
        .as_ref()
        .is_some_and(|(k, _)| *k != snapshot(s).2)
    {
        let e = &mut s.tab_mut().schema;
        e.cache = None;
        e.error = STALE.into();
        return true;
    }
    let changed = update(s);
    if changed && s.tab().schema.cache.is_some() {
        tx.focus("schema-filter", true);
    }
    if s.tab().schema.pending.is_some() {
        tx.wake_at(now + 0.05);
    }
    changed
}
#[cfg(test)]
pub(crate) fn complete_auth_for_test(s: &mut State, result: Result<String, String>) {
    let (tx, rx) = mpsc::channel();
    let flag = Arc::new(AtomicBool::new(false));
    s.tab_mut().schema.pending = Some(Pending::Auth(flag, rx));
    let _ = tx.send(result);
    update(s);
}
#[cfg(test)]
pub(crate) fn hold_pending_for_test(s: &mut State) {
    let (tx, rx) = mpsc::channel::<Result<String, String>>();
    drop(tx);
    s.tab_mut().schema.pending = Some(Pending::Auth(Arc::new(AtomicBool::new(false)), rx));
}
#[cfg(test)]
mod tests;
fn prefix(text: &str, cursor: usize) -> &str {
    text.get(..cursor)
        .unwrap_or("")
        .rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .next()
        .unwrap_or("")
}
fn choices(s: &State) -> Vec<&Field> {
    let t = s.tab();
    let e = &t.schema;
    let Some((_, schema)) = &e.cache else {
        return vec![];
    };
    let owner = context(schema, t.graphql_query.get(..e.cursor).unwrap_or(""));
    let start = prefix(&t.graphql_query, e.cursor);
    let filter = e.filter.to_ascii_lowercase();
    schema
        .types
        .iter()
        .filter(|(n, _)| e.all || Some(n.as_str()) == owner)
        .flat_map(|(_, fields)| fields)
        .filter(|f| {
            (e.all || f.name.starts_with(start))
                && (filter.is_empty() || f.signature.to_ascii_lowercase().contains(&filter))
        })
        .collect()
}
fn insert(s: &mut State, index: usize) {
    let Some(field) = choices(s).get(index).map(|f| f.name.clone()) else {
        return;
    };
    if !s
        .tab()
        .schema
        .cache
        .as_ref()
        .is_some_and(|(k, _)| *k == snapshot(s).2)
    {
        let e = &mut s.tab_mut().schema;
        e.cache = None;
        e.error = STALE.into();
        return;
    }
    let cursor = s.tab().schema.cursor;
    let query = &mut s.tab_mut().graphql_query;
    if !query.is_char_boundary(cursor) {
        return;
    }
    let start = cursor - prefix(query, cursor).len();
    let end = cursor
        + query[cursor..]
            .bytes()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == b'_')
            .count();
    let next = if query.trim().is_empty() {
        *query = format!("query {{ {field} }}");
        query.len() - 2
    } else {
        query.replace_range(start..end, &field);
        start + field.len()
    };
    s.tab_mut().schema.cursor = next;
    crate::editor::sync_graphql(s);
    s.dismiss();
}
pub fn navigate(s: &mut State, key: Key) {
    let len = choices(s).len();
    let index = s.tab().schema.index;
    match key {
        Key::Enter if s.tab().schema.cache.is_none() && s.tab().schema.pending.is_none() => {
            fetch(s, false)
        }
        Key::Enter => insert(s, index),
        Key::Up => s.tab_mut().schema.index = index.saturating_sub(1),
        Key::Down => s.tab_mut().schema.index = (index + 1).min(len.saturating_sub(1)),
        _ => (),
    }
}
pub fn panel(s: &State) -> El {
    let e = &s.tab().schema;
    let items = choices(s);
    let mut content = col().gap(6.);
    if !e.error.is_empty() {
        content = content.child(label(&e.error, 12., WARNING).wrap_anywhere());
    }
    if e.cache.is_some() {
        content = content.child(
            line(6.)
                .child(
                    fields::input(
                        s,
                        "schema-filter",
                        &e.filter,
                        "Filter types, fields or arguments",
                        |s, v| {
                            s.tab_mut().schema.filter = v;
                            s.tab_mut().schema.index = 0;
                        },
                    )
                    .grow(1.)
                    .autofocus(),
                )
                .child(secondary(
                    if e.all { "At cursor" } else { "All types" },
                    |s| {
                        let e = &mut s.tab_mut().schema;
                        e.all = !e.all;
                        e.index = 0;
                    },
                )),
        );
        for (i, field) in items.iter().enumerate().skip(e.index / 8 * 8).take(8) {
            content = content.child(crate::dialogs::action(
                line(4.)
                    .h(25.)
                    .px(6.)
                    .fill(rgb(if e.index == i { EDGE } else { WELL }))
                    .child(
                        mono(&field.signature, 12., INK)
                            .truncate()
                            .help(&field.signature),
                    ),
                &field.name,
                move |s, _| insert(s, i),
            ));
        }
        content = content.child(label(
            &format!(
                "{} {} · ↑ ↓ select · Enter inserts at cursor",
                items.len(),
                if items.len() == 1 { "field" } else { "fields" }
            ),
            12.,
            MUT,
        ));
    } else {
        content = content.child(
            label(
                if e.pending.is_some() {
                    "Fetching schema… Close to cancel."
                } else {
                    "Press Enter to fetch with current HTTP settings and authorization. No scripts or history."
                },
                12.,
                SOFT,
            )
            .wrap_anywhere(),
        );
    }
    frame(
        "GraphQL schema",
        570.,
        content,
        Some(
            line(8.)
                .child(secondary("Close", State::dismiss))
                .child(spacer())
                .children(
                    e.pending
                        .is_none()
                        .then(|| secondary("Fetch schema", |s| fetch(s, false))),
                ),
        ),
    )
}
