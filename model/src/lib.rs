#![forbid(unsafe_code)]
pub mod automation;
pub mod csv;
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
        !self.file && sensitive(&self.name) && !self.value.is_empty() && !reference(&self.value)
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
pub struct Workspace {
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
impl Workspace {
    pub fn hidden(&self, id: &str) -> bool {
        self.trash
            .iter()
            .flat_map(|entry| &entry.requests)
            .any(|r| r.id == id)
            || self.pending_purge.iter().any(|p| p == id)
    }

    /// Missing entries inherit. An explicit No auth stops the search.
    pub fn inherited_auth(&self, mut path: &str) -> Option<(&str, &FolderAuth)> {
        loop {
            if let Some((source, auth)) = self.folder_auth.get_key_value(path)
                && auth.scheme != Auth::Inherit
            {
                return Some((source, auth));
            }
            path = path.rsplit_once('/')?.0;
        }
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
fn decode(raw: &str) -> (String, String) {
    url::form_urlencoded::parse(raw.as_bytes())
        .next()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .unwrap_or_default()
}
fn encoded(row: &Row) -> String {
    if let Some(raw) = &row.raw {
        let (k, v) = decode(raw);
        if k == row.key && v == row.value {
            return raw.clone();
        }
    }
    url::form_urlencoded::Serializer::new(String::new())
        .append_pair(&row.key, &row.value)
        .finish()
        .replace("%7B%7B", "{{")
        .replace("%7D%7D", "}}")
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
impl Request {
    pub fn set_url(&mut self, url: String) {
        let query = url
            .split('#')
            .next()
            .unwrap()
            .split_once('?')
            .map(|(_, q)| q)
            .unwrap_or_default();
        self.params = if query.is_empty() {
            vec![]
        } else {
            query
                .split('&')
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
            .split_at(self.url.find('#').unwrap_or(self.url.len()));
        let mut out = base.split('?').next().unwrap().to_owned();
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
        if self.body_kind == Body::Form {
            if self.body.split('&').any(raw_form_secret)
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
        if self.body_kind == Body::Form {
            self.parts.retain(|p| !form_secret(&p.name, &p.value));
            // Keep original octets of every surviving segment, including
            // duplicate keys, flag parameters and the user's choice of escapes.
            self.body = self
                .body
                .split('&')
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
        let mut missing = std::collections::BTreeSet::new();
        let mut check = |s: &str| {
            let _ = substitute(s, |key| {
                if vars.get(key).is_none_or(String::is_empty) {
                    missing.insert(key.to_owned());
                }
                Ok("")
            });
        };
        check(&self.url);
        if self.auth != Auth::None {
            check(&self.auth_value);
            if self.auth != Auth::Bearer {
                check(&self.auth_key)
            }
        }
        if self.body_kind == Body::Multipart {
            for p in self.parts.iter().filter(|p| p.enabled) {
                check(&p.name);
                if !p.file {
                    check(&p.value);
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
fn substitute<T: AsRef<str>>(
    mut text: &str,
    mut lookup: impl FnMut(&str) -> Result<T, String>,
) -> Result<String, String> {
    let mut output = String::new();
    while let Some((before, tail)) = text.split_once("{{") {
        output.push_str(before);
        let (key, rest) = tail.split_once("}}").ok_or("Unclosed variable reference")?;
        output.push_str(lookup(key.trim())?.as_ref());
        text = rest;
    }
    output.push_str(text);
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
