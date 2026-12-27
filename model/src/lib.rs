#![forbid(unsafe_code)]
pub mod automation;
pub mod csv;
pub mod dataset;
pub mod json_body;
pub mod sharing;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub key: String,
    pub value: String,
    pub description: String,
    pub enabled: bool,
    pub raw: Option<String>, // original encoded query segment
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Body {
    #[default]
    None,
    Json,
    Raw,
    Form,
    Multipart,
    Binary,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Part {
    pub name: String,
    pub value: String,
    pub file: bool,
    pub enabled: bool,
    pub content_type: String,
}
impl Part {
    fn literal_secret(&self) -> bool {
        !self.file && form_secret(&self.name, &self.value)
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RequestOptions {
    pub timeout: u64,
    pub follow_redirects: bool,
    pub max_redirects: u8,
    pub cookies: bool,
    pub proxy: String,
    pub ca_path: String,
    pub identity_path: String,
    pub http_version: String,
}
impl Default for RequestOptions {
    fn default() -> Self {
        Self {
            timeout: 0,
            follow_redirects: false,
            max_redirects: 5,
            cookies: false,
            proxy: String::new(),
            ca_path: String::new(),
            identity_path: String::new(),
            http_version: "Auto".into(),
        }
    }
}
impl RequestOptions {
    pub fn valid_proxy(&self) -> bool {
        self.proxy.is_empty()
            || url::Url::parse(&self.proxy).is_ok_and(|u| {
                matches!(u.scheme(), "http" | "https")
                    && u.has_host()
                    && u.username().is_empty()
                    && u.password().is_none()
                    && u.path() == "/"
                    && u.query().is_none()
                    && u.fragment().is_none()
            })
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Auth {
    #[default]
    None,
    Inherit,
    Bearer,
    Basic,
    Header,
    Query,
}
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
pub struct FolderAuth {
    pub scheme: Auth,
    pub key: String,
    pub value: String,
}
impl FolderAuth {
    pub fn valid(&self) -> bool {
        match self.scheme {
            Auth::None | Auth::Inherit => self.key.is_empty() && self.value.is_empty(),
            Auth::Bearer => self.key.is_empty() && reference(&self.value),
            Auth::Basic => reference(&self.key) && reference(&self.value),
            Auth::Header | Auth::Query => !self.key.trim().is_empty() && reference(&self.value),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Request {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol: Option<Protocol>,
    pub pre_script: String,
    pub post_script: String,
    pub options: RequestOptions,
    pub parts: Vec<Part>,
    pub file_path: String,
    pub description: String,
    pub id: String,
    pub revision: u64,
    pub name: String,
    pub folder: String, // slash-separated collection/folders
    pub method: String,
    pub url: String, // full original URL including enabled query
    pub params: Vec<Row>,
    pub headers: Vec<Row>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub graphql: bool,
    pub body_kind: Body,
    pub body: String, // Form is URL-encoded text
    pub auth: Auth,
    pub auth_key: String,   // username or API key name
    pub auth_value: String, // password, token, API key value
}
mod protocol;
pub use protocol::{Protocol, ProtocolKind};
pub const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
// Request::set_url(&mut self, url:String) reparses params
// Request::sync_url(&mut self) applies changed params, detects unchanged raw
// Request::unsafe_fields(&self)->Vec<String>, omit_unsafe(&mut self)
// expand(s:&str,vars:&BTreeMap<String,String>)->Result<String,String>
#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Variable {
    pub name: String,
    pub value: String,
    pub secret: bool,
    pub id: String,
}
#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Environment {
    pub name: String,
    pub variables: Vec<Variable>,
}
#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct History {
    pub time: u64,
    pub request_id: String,
    pub revision: u64,
    pub method: String,
    pub status: String,
    pub elapsed_ms: u64,
    pub bytes: usize,
}
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderDetails {
    #[serde(skip_serializing_if = "automation::Collection::is_empty")]
    pub scripts: automation::Collection,
    pub description: String,
    pub variables: Vec<(String, String)>,
}
#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Trashed {
    pub id: String,
    pub root: Option<String>,
    pub requests: Vec<Request>,
    pub folders: Vec<String>,
    pub folder_ids: BTreeMap<String, String>,
    pub folder_auth: BTreeMap<String, FolderAuth>,
    pub folder_details: BTreeMap<String, FolderDetails>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Preferences {
    pub restore_tabs: bool,
    pub editor_size: u8,
    pub proportional: bool,
    pub roomy: bool,
    pub redirects: bool,
    pub cookies: bool,
    pub http_version: String,
    pub response_format: String,
    pub wrap: bool,
    pub preview_mib: u8,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            restore_tabs: true,
            editor_size: 13,
            proportional: false,
            roomy: false,
            redirects: false,
            cookies: false,
            http_version: "Auto".into(),
            response_format: "Auto".into(),
            wrap: false,
            preview_mib: 10,
        }
    }
}

impl Preferences {
    pub fn new_request(&self) -> Request {
        Request {
            options: RequestOptions {
                follow_redirects: self.redirects,
                cookies: self.cookies,
                http_version: self.http_version.clone(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Workspace {
    pub preferences: Preferences,
    pub trash: Vec<Trashed>,
    pub pending_purge: Vec<String>,
    pub folder_ids: BTreeMap<String, String>,
    pub folder_details: BTreeMap<String, FolderDetails>,
    pub requests: Vec<Request>,
    pub folders: Vec<String>,
    pub folder_auth: BTreeMap<String, FolderAuth>,
    pub environments: Vec<Environment>, // index 0 is workspace defaults
    pub selected: usize,
    pub history: Vec<History>,
    pub remember: bool,
    pub timeout: u64,
    pub tabs: Vec<String>,
    pub active: String,
    pub sidebar: f32,
    pub split: f32,
}

pub fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}
impl Default for Request {
    fn default() -> Self {
        Self {
            protocol: None,
            pre_script: String::new(),
            post_script: String::new(),
            options: Default::default(),
            parts: vec![],
            file_path: String::new(),
            description: String::new(),
            id: id(),
            revision: 0,
            name: "Untitled".into(),
            folder: "My collection".into(),
            method: "GET".into(),
            url: String::new(),
            params: vec![],
            headers: vec![],
            graphql: false,
            body_kind: Body::None,
            body: String::new(),
            auth: Auth::None,
            auth_key: String::new(),
            auth_value: String::new(),
        }
    }
}
impl Default for Workspace {
    fn default() -> Self {
        Self {
            preferences: Preferences::default(),
            trash: vec![],
            pending_purge: vec![],
            requests: vec![],
            folders: vec!["My collection".into()],
            folder_ids: BTreeMap::new(),
            folder_auth: BTreeMap::new(),
            folder_details: BTreeMap::new(),
            environments: ["Workspace defaults", "Local"]
                .map(|name| Environment {
                    name: name.into(),
                    variables: vec![],
                })
                .to_vec(),
            selected: 1,
            history: vec![],
            remember: true,
            timeout: 30,
            tabs: vec![],
            active: String::new(),
            sidebar: 212.,
            split: 0.,
        }
    }
}
fn ancestor_auth<'a>(
    parents: &'a BTreeMap<String, FolderAuth>,
    path: &str,
) -> impl Iterator<Item = (&'a str, &'a FolderAuth)> {
    std::iter::successors(Some(path), |p| p.rsplit_once('/').map(|(parent, _)| parent))
        .filter_map(|p| parents.get_key_value(p))
        .map(|(path, auth)| (path.as_str(), auth))
}

impl Workspace {
    /// Check inherited references without cloning the request body on every frame.
    pub fn missing_for(&self, request: &Request, vars: &BTreeMap<String, String>) -> Vec<String> {
        if request.auth != Auth::Inherit {
            return request.missing(vars);
        }
        let (scheme, key, value) = self
            .inherited_auth(&request.folder)
            .map_or((Auth::None, "", ""), |(_, a)| {
                (a.scheme, a.key.as_str(), a.value.as_str())
            });
        request.missing_with_auth(vars, scheme, key, value)
    }

    pub fn hidden(&self, id: &str) -> bool {
        self.trash
            .iter()
            .flat_map(|entry| &entry.requests)
            .any(|r| r.id == id)
            || self.pending_purge.iter().any(|p| p == id)
    }

    /// Missing entries inherit. An explicit No auth stops the search.
    pub fn inherited_auth(&self, path: &str) -> Option<(&str, &FolderAuth)> {
        ancestor_auth(&self.folder_auth, path).find(|(_, auth)| auth.scheme != Auth::Inherit)
    }

    pub fn resolve_auth(&self, request: &mut Request) {
        if request.auth == Auth::Inherit {
            let auth = self.inherited_auth(&request.folder).map(|(_, a)| a);
            request.auth = auth.map_or(Auth::None, |a| a.scheme);
            request.auth_key = auth.map_or_else(String::new, |a| a.key.clone());
            request.auth_value = auth.map_or_else(String::new, |a| a.value.clone());
        }
    }

    pub fn vars(&self) -> BTreeMap<String, String> {
        self.vars_for("")
    }
    pub fn vars_for(&self, folder: &str) -> BTreeMap<String, String> {
        let mut map = BTreeMap::new();
        if let Some(defaults) = self.environments.first() {
            map.extend(
                defaults
                    .variables
                    .iter()
                    .map(|v| (v.name.clone(), v.value.clone())),
            );
        }
        if let Some(details) = self
            .folder_details
            .get(folder.split('/').next().unwrap_or(""))
        {
            map.extend(details.variables.iter().cloned());
        }
        if self.selected != 0
            && let Some(env) = self.environments.get(self.selected)
        {
            map.extend(
                env.variables
                    .iter()
                    .map(|v| (v.name.clone(), v.value.clone())),
            );
        }
        map
    }
}
// The first brace must begin the closing pair. In particular, a later
// reference cannot close an unfinished one across intervening form fields.
fn variable_tail(tail: &str) -> Option<(&str, &str)> {
    let (name, close) = tail.split_at(tail.find(['{', '}'])?);
    let rest = close.strip_prefix("}}")?;
    (!name.trim().is_empty()).then_some((name, rest))
}

/// Delimiters in variable names are part of the name, not the surrounding URL.
fn separator(text: &str, delimiter: char) -> Option<usize> {
    let mut rest = text;
    while let Some(i) = rest.find([delimiter, '{']) {
        rest = &rest[i..];
        if rest.starts_with(delimiter) {
            return Some(text.len() - rest.len());
        }
        if let Some(tail) = rest.strip_prefix("{{") {
            rest = variable_tail(tail).map_or(tail, |(_, after)| after);
        } else {
            rest = &rest[1..];
        }
    }
    None
}

fn segments(text: &str) -> impl Iterator<Item = &str> {
    let mut next = Some(text);
    std::iter::from_fn(move || {
        let rest = next.take()?;
        if let Some(i) = separator(rest, '&') {
            next = Some(&rest[i + 1..]);
            Some(&rest[..i])
        } else {
            Some(rest)
        }
    })
}

/// Decode the surrounding form text without turning a plus in a variable name
/// into a space or a percent escape in the name into another character.
fn decode(mut raw: &str) -> (String, String) {
    let mut protected = String::new();
    while let Some((literal, tail)) = raw.split_once("{{") {
        protected.push_str(literal);
        protected.push_str("{{");
        let Some((name, rest)) = variable_tail(tail) else {
            raw = tail;
            continue;
        };
        protected.extend(url::form_urlencoded::byte_serialize(name.as_bytes()));
        protected.push_str("}}");
        raw = rest;
    }
    let raw = if protected.is_empty() {
        raw
    } else {
        protected.push_str(raw);
        protected.as_str()
    };
    url::form_urlencoded::parse(raw.as_bytes())
        .next()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .unwrap_or_default()
}

pub fn form_fields(text: &str) -> impl Iterator<Item = (String, String)> {
    segments(text).filter(|s| !s.is_empty()).map(decode)
}
fn encoded(row: &Row) -> String {
    if let Some(raw) = &row.raw {
        let (k, v) = decode(raw);
        if k == row.key && v == row.value {
            return raw.clone();
        }
    }
    format!(
        "{}={}",
        encode_component(&row.key, true),
        encode_component(&row.value, true)
    )
}

/// Encode literal form text while keeping variable references intact until send.
pub fn encode_form_component(text: &str) -> String {
    encode_component(text, false)
}

fn encode_component(mut text: &str, query: bool) -> String {
    let mut out = String::new();
    while let Some((before, tail)) = text.split_once("{{") {
        out.extend(url::form_urlencoded::byte_serialize(before.as_bytes()));
        let Some((name, rest)) = variable_tail(tail) else {
            out.push_str(if query { "{{" } else { "%7B%7B" });
            text = tail;
            continue;
        };
        out.push_str("{{");
        out.push_str(name);
        out.push_str("}}");
        text = rest;
    }
    out.extend(url::form_urlencoded::byte_serialize(text.as_bytes()));
    out
}

fn reference(s: &str) -> bool {
    s.trim()
        .strip_prefix("{{")
        .and_then(|v| v.strip_suffix("}}"))
        .is_some_and(|n| !n.trim().is_empty() && !n.contains(['{', '}']))
}
pub fn sensitive(name: &str) -> bool {
    let n = name.trim().to_ascii_lowercase().replace('_', "-");
    matches!(
        n.as_str(),
        "authorization"
            | "proxy-authorization"
            | "cookie"
            | "set-cookie"
            | "api-key"
            | "apikey"
            | "x-api-key"
            | "x-apikey"
            | "x-auth-token"
            | "password"
            | "secret"
            | "token"
            | "key"
            | "access-token"
            | "client-secret"
    ) || n.ends_with("-token")
        || n.ends_with("-secret")
        || n.ends_with("-api-key")
}
// The wire text and the form editor metadata may be out of sync. Check
// each independently so raw edits and disabled rows receive equal protection.
fn form_secret(name: &str, value: &str) -> bool {
    !value.is_empty() && !reference(value) && (sensitive(name) || name.contains("{{"))
}
fn raw_form_secret(segment: &str) -> bool {
    let (name, value) = decode(segment);
    form_secret(&name, &value)
}
fn literal(row: &Row) -> bool {
    if row.value.is_empty() {
        return false;
    }
    let val = row.value.trim();
    if row.key.contains("{{") {
        return !reference(val);
    }
    if !sensitive(&row.key) {
        return false;
    }
    if row.key.trim().eq_ignore_ascii_case("authorization")
        && let Some((scheme, v)) = val.split_once(' ')
        && ["bearer", "basic"]
            .iter()
            .any(|x| scheme.eq_ignore_ascii_case(x))
    {
        return !reference(v);
    }
    !reference(val)
}
fn form_content_type(value: &str) -> bool {
    value
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .eq_ignore_ascii_case("application/x-www-form-urlencoded")
}

impl Request {
    fn has_form_body(&self) -> bool {
        self.body_kind == Body::Form
            || (self.body_kind == Body::Raw
                && self.headers.iter().any(|row| {
                    row.enabled
                        && row.key.trim().eq_ignore_ascii_case("content-type")
                        && form_content_type(&row.value)
                }))
    }

    pub fn set_url(&mut self, url: String) {
        let base = &url[..separator(&url, '#').unwrap_or(url.len())];
        let query = separator(base, '?')
            .map(|i| &base[i + 1..])
            .unwrap_or_default();
        self.params = if query.is_empty() {
            vec![]
        } else {
            segments(query)
                .map(|s| {
                    let (key, value) = decode(s);
                    Row {
                        key,
                        value,
                        raw: Some(s.into()),
                        enabled: true,
                        ..Default::default()
                    }
                })
                .collect()
        };
        self.url = url;
    }
    pub fn sync_url(&mut self) {
        let (base, hash) = self
            .url
            .split_at(separator(&self.url, '#').unwrap_or(self.url.len()));
        let mut out = base[..separator(base, '?').unwrap_or(base.len())].to_owned();
        let mut sep = '?';
        for row in &mut self.params {
            let segment = encoded(row);
            if row.enabled && (row.raw.is_some() || !row.key.is_empty() || !row.value.is_empty()) {
                out.push(sep);
                out.push_str(&segment);
                sep = '&';
            }
            if row.raw.is_some() {
                row.raw = Some(segment);
            }
        }
        out.push_str(hash);
        self.url = out;
    }
    pub fn discard_inactive(&mut self) {
        if !matches!(self.body_kind, Body::Multipart | Body::Form) {
            self.parts.clear();
        }
        if self.body_kind != Body::Binary {
            self.file_path.clear();
        }
        if matches!(self.body_kind, Body::None | Body::Multipart | Body::Binary) {
            self.body.clear();
        }
        if matches!(self.auth, Auth::None | Auth::Inherit) {
            self.auth_value.clear();
        }
        if matches!(self.auth, Auth::Bearer | Auth::None | Auth::Inherit) {
            self.auth_key.clear();
        }
    }
    /// Lossy projection for unattended recovery. The writer validates again before SQL.
    pub fn recovery_copy(&self) -> Self {
        let mut out = self.clone();
        out.discard_inactive();
        if let Some(p) = &mut out.protocol {
            p.sanitize();
            return out;
        }
        if !protocol::safe_endpoint(&out.url) || out.url.trim_start().starts_with("curl ") {
            out.set_url(String::new());
        }
        out.headers.retain(|row| {
            !row.key.contains(['{', '}', '\r', '\n', ':']) && !row.value.contains(['\r', '\n'])
        });
        out.params.retain(|row| !row.key.contains(['{', '}']));
        out.parts.retain(|part| !part.name.contains(['{', '}']));
        if out.auth_key.contains(['\r', '\n'])
            || (matches!(out.auth, Auth::Header | Auth::Query) && out.auth_key.contains(['{', '}']))
        {
            out.auth = Auth::None;
            out.discard_inactive();
        }
        out.omit_unsafe();
        out
    }
    pub fn search_endpoint(&self) -> &str {
        self.protocol.as_ref().map_or(&self.url, |p| &p.endpoint)
    }
    pub fn unsafe_fields(&self) -> Vec<String> {
        if let Some(p) = &self.protocol {
            return p.validation_errors(self);
        }
        let mut names = vec![];
        if !self.options.valid_proxy() {
            names.push("Proxy credentials or invalid URL".into());
        }
        if self.has_form_body() {
            if segments(&self.body).any(raw_form_secret)
                || self.parts.iter().any(|p| form_secret(&p.name, &p.value))
            {
                names.push("Form credential".into());
            }
        } else if self.parts.iter().any(Part::literal_secret) {
            names.push("Multipart credential".into());
        }
        if self.auth == Auth::Basic && !self.auth_key.is_empty() && !reference(&self.auth_key) {
            names.push("Basic username".into());
        }
        if !self.auth_value.is_empty() && !reference(&self.auth_value) {
            names.push("Authorization".to_string());
        }
        for (kind, rows) in [("header", &self.headers), ("parameter", &self.params)] {
            for r in rows.iter().filter(|r| {
                literal(r)
                    || r.raw.as_deref().is_some_and(|raw| {
                        let (key, value) = decode(raw);
                        literal(&Row {
                            key,
                            value,
                            ..Default::default()
                        })
                    })
            }) {
                names.push(format!("{kind} {}", r.key));
            }
        }
        let mut from_url = Self::default();
        from_url.set_url(self.url.clone());
        if from_url.params.iter().any(literal) {
            names.push("URL credentials".into())
        }
        if url::Url::parse(&self.url)
            .is_ok_and(|u| !u.username().is_empty() || u.password().is_some())
        {
            names.push("URL user information".into())
        }
        names
    }
    pub fn omit_unsafe(&mut self) {
        if !self.options.valid_proxy() {
            self.options.proxy.clear();
        }
        if self.has_form_body() {
            self.parts.retain(|p| !form_secret(&p.name, &p.value));
            // Keep original octets of every surviving segment, including
            // duplicate keys, flag parameters and the user's choice of escapes.
            self.body = segments(&self.body)
                .filter(|segment| !raw_form_secret(segment))
                .collect::<Vec<_>>()
                .join("&");
        } else {
            self.parts.retain(|p| !p.literal_secret());
        }
        self.headers.retain(|r| !literal(r));
        for h in &mut self.headers {
            h.raw = None
        }
        if (!self.auth_value.is_empty() && !reference(&self.auth_value))
            || (self.auth == Auth::Basic && !self.auth_key.is_empty() && !reference(&self.auth_key))
        {
            self.auth = Auth::None;
            self.auth_key.clear();
            self.auth_value.clear();
        }
        self.params.retain(|r| !literal(r));
        self.sync_url();
        if let Ok(mut u) = url::Url::parse(&self.url)
            && (!u.username().is_empty() || u.password().is_some())
        {
            let _ = u.set_password(None);
            let _ = u.set_username("");
            self.url = u.to_string();
        }
    }
    pub fn missing(&self, vars: &BTreeMap<String, String>) -> Vec<String> {
        self.missing_with_auth(vars, self.auth, &self.auth_key, &self.auth_value)
    }

    fn missing_with_auth(
        &self,
        vars: &BTreeMap<String, String>,
        auth: Auth,
        key: &str,
        value: &str,
    ) -> Vec<String> {
        let mut missing = std::collections::BTreeSet::new();
        let mut check = |s: &str| {
            // The editor checks this on every frame. Don't copy the entire body.
            let _ = visit_variables(s, |_, key| {
                if vars.get(key).is_none_or(String::is_empty) {
                    missing.insert(key.to_owned());
                }
                Ok(())
            });
        };
        check(&self.url);
        if auth != Auth::None {
            check(value);
            if auth != Auth::Bearer {
                check(key)
            }
        }
        if self.body_kind == Body::Multipart {
            for p in self.parts.iter().filter(|p| p.enabled) {
                check(&p.name);
                if !p.file {
                    check(&p.value);
                }
            }
        } else if self.body_kind == Body::Json {
            if self.body.contains("{{") {
                for (_, part) in json_body::active_parts(&self.body) {
                    check(part);
                }
            }
        } else if !matches!(self.body_kind, Body::None | Body::Binary) {
            check(&self.body);
        }
        for r in self.headers.iter().filter(|r| r.enabled) {
            check(&r.key);
            check(&r.value);
        }
        missing.into_iter().collect()
    }
}
fn visit_variables(
    mut text: &str,
    mut visit: impl FnMut(&str, &str) -> Result<(), String>,
) -> Result<&str, String> {
    while let Some((before, tail)) = text.split_once("{{") {
        let (key, rest) = variable_tail(tail).ok_or("Invalid variable reference")?;
        visit(before, key.trim())?;
        text = rest;
    }
    Ok(text)
}

fn substitute<T: AsRef<str>>(
    text: &str,
    mut lookup: impl FnMut(&str) -> Result<T, String>,
) -> Result<String, String> {
    let mut output = String::new();
    let rest = visit_variables(text, |before, key| {
        output.push_str(before);
        output.push_str(lookup(key)?.as_ref());
        Ok(())
    })?;
    output.push_str(rest);
    Ok(output)
}
pub fn expand(s: &str, vars: &BTreeMap<String, String>) -> Result<String, String> {
    substitute(s, |k| {
        vars.get(k)
            .filter(|v| !v.is_empty())
            .map(String::as_str)
            .ok_or_else(|| format!("Missing variable {{{{{k}}}}}"))
    })
}
/// Expand URL templates once. A value inserted into the query is data within
/// its parameter. Preserve existing literal escape sequences and bare flags.
pub fn expand_url(s: &str, vars: &BTreeMap<String, String>) -> Result<String, String> {
    let (base, fragment) = s.split_at(separator(s, '#').unwrap_or(s.len()));
    let Some(mark) = separator(base, '?') else {
        return expand(s, vars);
    };
    let mut url = expand(&base[..=mark], vars)?;
    url.push_str(&expand_form(&base[mark + 1..], vars)?);
    url.push_str(&expand(fragment, vars)?);
    Ok(url)
}
/// Encode only substituted bytes. The surrounding form text is already encoded.
pub fn expand_form(s: &str, vars: &BTreeMap<String, String>) -> Result<String, String> {
    substitute(s, |k| {
        vars.get(k)
            .filter(|v| !v.is_empty())
            .map(|v| url::form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>())
            .ok_or_else(|| format!("Missing variable {{{{{k}}}}}"))
    })
}
pub mod interchange;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn proxy_accepts_only_origin_without_credentials() {
        let proxy = |value: &str| {
            let mut options = RequestOptions::default();
            options.proxy = value.into();
            options.valid_proxy()
        };
        assert!(proxy(""));
        assert!(proxy("http://127.0.0.1:8080"));
        assert!(proxy("https://proxy.example.test"));
        assert!(!proxy("ftp://proxy.example.test"));
        assert!(!proxy("http://user:pass@proxy.example.test"));
        assert!(!proxy("http://proxy.example.test/path"));
        assert!(!proxy("http://proxy.example.test?x=1"));
        assert!(!proxy("http://proxy.example.test#frag"));
    }
    #[test]
    fn untouched_query_segments_survive_edits() {
        let mut r = Request::default();
        r.set_url("https://example.test/a?q=a%20b&q=a+b&empty=&flag&encoded=%2f#part".into());
        r.params[1].enabled = false;
        r.params[2].value = "a=b & tea".into();
        r.sync_url();
        assert_eq!(
            r.url,
            "https://example.test/a?q=a%20b&empty=a%3Db+%26+tea&flag&encoded=%2f#part"
        );
        r.params[1].enabled = true;
        r.sync_url();
        assert!(r.url.contains("q=a%20b&q=a+b"));
        r.set_url("https://example.test/new".into());
        assert!(r.params.is_empty());
    }
    #[test]
    fn inactive_fields_and_basic_literals_cannot_be_saved_accidentally() {
        let mut r = Request {
            auth: Auth::Basic,
            auth_key: "private-user".into(),
            auth_value: "{{password}}".into(),
            body: "inactive".into(),
            ..Default::default()
        };
        assert!(!r.unsafe_fields().is_empty());
        r.omit_unsafe();
        r.discard_inactive();
        let stored = serde_json::to_string(&r).unwrap();
        assert!(!stored.contains("private-user") && !stored.contains("inactive"));
        assert_eq!(r.auth, Auth::None);
    }
    #[test]
    fn variables_are_scoped_and_expanded_once() {
        let mut ws = Workspace::default();
        for (i, value) in ["workspace", "{{other}}"].into_iter().enumerate() {
            ws.environments[i].variables.push(Variable {
                name: "token".into(),
                value: value.into(),
                ..Default::default()
            });
        }
        let vars = ws.vars();
        assert_eq!(expand("token={{token}}", &vars).unwrap(), "token={{other}}");
        assert!(expand("{{missing}}", &vars).is_err());
    }

    #[test]
    fn dynamic_multipart_names_protect_literals_and_keep_references() {
        let request = Request {
            body_kind: Body::Multipart,
            parts: ["test-only-value", "{{credential}}"]
                .map(|value| Part {
                    name: "{{field}}".into(),
                    value: value.into(),
                    enabled: true,
                    ..Default::default()
                })
                .into(),
            ..Default::default()
        };
        assert_eq!(request.unsafe_fields(), ["Multipart credential"]);
        let mut safe = request.clone();
        safe.omit_unsafe();
        assert_eq!(safe.parts, [request.parts[1].clone()]);
        assert!(request.recovery_copy().parts.is_empty());
        assert!(!interchange::curl(&request).contains("test-only-value"));
        let mut ws = Workspace::default();
        ws.folder_details
            .entry(request.folder.clone())
            .or_default()
            .variables = vec![("credential".into(), "sensitive-fixture".into())];
        ws.requests.push(request);
        let output = interchange::postman_workspace(&ws, None);
        assert!(!output.contains("test-only-value") && !output.contains("sensitive-fixture"));
        assert!(output.contains("{{credential}}"));
    }

    #[test]
    fn raw_form_scrubs_encoded_credentials_without_rewriting_safe_segments() {
        let mut r = Request {
            body_kind: Body::Form,
            body: "q=a%20b&%70ass%77ord=private%2Bvalue&flag&q=%2f&client%5Fsecret=private2&token={{token}}&api_key=%7B%7Bkey%7D%7D&token=&".into(),
            ..Default::default()
        };
        assert_eq!(r.unsafe_fields(), ["Form credential"]);
        r.omit_unsafe();
        assert_eq!(
            r.body,
            "q=a%20b&flag&q=%2f&token={{token}}&api_key=%7B%7Bkey%7D%7D&token=&"
        );
        assert!(r.unsafe_fields().is_empty());
        assert!(!serde_json::to_string(&r).unwrap().contains("private"));
    }

    #[test]
    fn form_scrubs_wire_and_row_credentials_including_disabled_secrets() {
        let part = |name: &str, value: &str, enabled| Part {
            name: name.into(),
            value: value.into(),
            enabled,
            ..Default::default()
        };
        let mut r = Request {
            body_kind: Body::Form,
            body: "password=private&x=one&token={{token}}".into(),
            parts: vec![
                part("password", "private", true),
                part("x", "one", true),
                part("x", "two", false),
                part("token", "{{token}}", true),
                part("client_secret", "private-disabled", false),
            ],
            ..Default::default()
        };
        assert_eq!(r.unsafe_fields(), ["Form credential"]);
        r.omit_unsafe();
        assert_eq!(r.body, "x=one&token={{token}}");
        assert_eq!(
            r.parts,
            [
                part("x", "one", true),
                part("x", "two", false),
                part("token", "{{token}}", true)
            ]
        );
        assert!(r.unsafe_fields().is_empty());
        assert!(!serde_json::to_string(&r).unwrap().contains("private"));
        r.parts.push(part("token", "stale", false));
        assert_eq!(r.unsafe_fields(), ["Form credential"]);
        r.omit_unsafe();
        assert_eq!(r.parts.len(), 3);
    }
}
