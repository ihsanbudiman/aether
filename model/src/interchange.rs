use crate::encode_form_component;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

mod collection;
mod environment;
mod openapi;
pub use collection::{ExportScope, curl_for_workspace, postman_with_examples, postman_workspace};
pub use environment::postman_environment;

#[derive(Default)]
pub struct Preview {
    pub environment: Option<crate::Environment>,
    pub requests: Vec<crate::Request>,
    pub warnings: Vec<String>,
    pub folders: Vec<String>,
    pub folder_auth: BTreeMap<String, crate::FolderAuth>,
    pub folder_ids: BTreeMap<String, String>,
    pub folder_details: BTreeMap<String, crate::FolderDetails>,
    /// Captured responses keyed by imported request ID. No embedded request or cookies.
    pub examples: BTreeMap<String, Vec<Value>>,
}

// Avoid logging arbitrary collection contents (including example bodies).
impl std::fmt::Debug for Preview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Preview")
            .field("requests", &self.requests.len())
            .field("folders", &self.folders.len())
            .field("warnings", &self.warnings.len())
            .finish_non_exhaustive()
    }
}

pub fn parse(input: &str) -> Result<Preview, String> {
    let trimmed = input.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err(
            "empty input: expected a curl command, Postman JSON or OpenAPI 3.x JSON".into(),
        );
    }
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        parse_json(trimmed)
    } else if trimmed.starts_with("openapi:") || trimmed.starts_with("swagger:") {
        Err("OpenAPI import requires a 3.x JSON document. YAML is unsupported.".into())
    } else {
        parse_curl(trimmed)
    }
}

fn reference_whole(s: &str) -> bool {
    let t = s.trim();
    t.strip_prefix("{{")
        .and_then(|v| v.strip_suffix("}}"))
        .is_some_and(|n| !n.trim().is_empty() && !n.contains(['{', '}']))
}

fn first_word(s: &str) -> (&str, &str) {
    let t = s.trim();
    match t.find(|c: char| c.is_whitespace()) {
        Some(p) => (t[..p].trim(), t[p..].trim()),
        None => (t, ""),
    }
}

fn is_safe_sensitive_value(key: &str, value: &str) -> bool {
    if value.trim().is_empty() || reference_whole(value) {
        return true;
    }
    if key.trim().eq_ignore_ascii_case("authorization") {
        let (scheme, rest) = first_word(value);
        if (scheme.eq_ignore_ascii_case("bearer") || scheme.eq_ignore_ascii_case("basic"))
            && reference_whole(rest)
        {
            return true;
        }
    }
    false
}

fn safe_label(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if cleaned.trim().is_empty() {
        return "untitled request".into();
    }
    let mut out: String = cleaned.chars().take(60).collect();
    if cleaned.chars().count() > 60 {
        out.push('…');
    }
    out.trim().to_string()
}

fn sanitize_field_name(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let out: String = cleaned.trim().chars().take(80).collect();
    if out.is_empty() {
        "credential".into()
    } else {
        out
    }
}

fn dedup(items: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    items
        .into_iter()
        .filter(|item| seen.insert(item.clone()))
        .collect()
}

/// Managed API keys belong in the auth block. Remove duplicate rows,
/// including literal credentials stored under custom header or query names.
fn drop_duplicate_auth(r: &mut crate::Request) -> bool {
    if r.auth_key.is_empty() {
        return false;
    }
    let key = &r.auth_key;
    match r.auth {
        crate::Auth::Header => {
            let before = r.headers.len();
            r.headers
                .retain(|h| !h.key.trim().eq_ignore_ascii_case(key.trim()));
            before != r.headers.len()
        }
        crate::Auth::Query => {
            let before = r.params.len();
            r.params.retain(|p| p.key != *key);
            before != r.params.len()
        }
        _ => false,
    }
}

/// Strip credential literals left in a parsed draft. The model's
/// `omit_unsafe` is authoritative; the extra pass only removes literals it
/// may have left (it never replaces values with references here).
// The raw form text is authoritative. Filtering only the grid metadata
// would leave literal credentials in the data sent or exported.
fn redact_form(r: &mut crate::Request) -> bool {
    if r.body_kind != crate::Body::Form {
        return false;
    }
    r.parts.retain(|p| !p.file);
    let mut removed = false;
    let kept: Vec<_> = crate::segments(&r.body)
        .filter(|part| {
            let (name, value) = crate::decode(part);
            let keep = !crate::sensitive(&name) || value.is_empty() || reference_whole(&value);
            removed |= !keep;
            keep
        })
        .collect();
    if removed {
        r.body = kept.join("&");
    }
    removed
}

fn sanitize_parsed(r: &mut crate::Request, label: &str, warnings: &mut Vec<String>) {
    if redact_form(r) {
        warnings.push(format!("{label}: a literal form credential was omitted"));
    }
    let unsafe_before = r.unsafe_fields();
    if drop_duplicate_auth(r) {
        warnings.push(format!(
            "{label}: duplicate API key fields were omitted; the auth setting takes precedence"
        ));
    }
    r.omit_unsafe();
    let mut changed = false;
    if r.auth != crate::Auth::None && !r.auth_value.is_empty() && !reference_whole(&r.auth_value) {
        r.auth_value.clear();
        changed = true;
    }
    let before = r.headers.len();
    r.headers
        .retain(|row| !crate::sensitive(&row.key) || is_safe_sensitive_value(&row.key, &row.value));
    changed |= r.headers.len() != before;
    let before = r.params.len();
    r.params
        .retain(|row| !crate::sensitive(&row.key) || is_safe_sensitive_value(&row.key, &row.value));
    if r.params.len() != before {
        changed = true;
        r.sync_url();
    }
    if !unsafe_before.is_empty() || changed {
        let mut fields = dedup(
            unsafe_before
                .iter()
                .map(|f| sanitize_field_name(f))
                .collect(),
        );
        if fields.is_empty() {
            fields.push("credential".into());
        }
        warnings.push(format!(
            "{label}: stripped literal credential field(s): {}",
            fields.join(", ")
        ));
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| -> Option<u8> {
                match b {
                    b'0'..=b'9' => Some(b - b'0'),
                    b'a'..=b'f' => Some(b - b'a' + 10),
                    b'A'..=b'F' => Some(b - b'A' + 10),
                    _ => None,
                }
            };
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn split_outside_braces(s: &str, sep: char) -> (String, String) {
    let mut depth = 0i32;
    for (i, c) in s.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ if c == sep && depth == 0 => {
                return (s[..i].to_string(), s[i + c.len_utf8()..].to_string());
            }
            _ => {}
        }
    }
    (s.to_string(), String::new())
}

/// Remove userinfo from a URL, returning the decoded `user:password` pair.
/// Templates in the URL are left alone apart from the split, which skips
/// braces; callers ignore the result when a templated value has no meaning.
fn strip_url_userinfo(url: &str) -> (String, Option<(String, String)>) {
    let prefix = if let Some(p) = url.find("://") {
        p + 3
    } else if url.starts_with("//") {
        2
    } else {
        return (url.to_string(), None);
    };
    let rest = &url[prefix..];
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if let Some(at) = authority.rfind('@') {
        let (user, pass) = split_outside_braces(&authority[..at], ':');
        let cleaned = format!("{}{}{}", &url[..prefix], &authority[at + 1..], &rest[end..]);
        return (
            cleaned,
            Some((percent_decode(&user), percent_decode(&pass))),
        );
    }
    (url.to_string(), None)
}

fn encode_pair(key: &str, value: &str) -> String {
    format!(
        "{}={}",
        encode_form_component(key),
        encode_form_component(value)
    )
}

fn append_query(url: &str, payload: &str) -> String {
    if payload.is_empty() {
        return url.to_string();
    }
    let (base, frag) = match crate::separator(url, '#') {
        Some(p) => (&url[..p], &url[p..]),
        None => (url, ""),
    };
    let sep = if base.ends_with('?') || base.ends_with('&') {
        ""
    } else if crate::separator(base, '?').is_some() {
        "&"
    } else {
        "?"
    };
    format!("{base}{sep}{payload}{frag}")
}

fn looks_like_json(s: &str) -> bool {
    let t = s.trim();
    (t.starts_with('{') || t.starts_with('[')) && serde_json::from_str::<Value>(t).is_ok()
}

fn content_type(headers: &[crate::Row]) -> Option<String> {
    headers
        .iter()
        .filter(|r| r.enabled)
        .find(|r| r.key.trim().eq_ignore_ascii_case("content-type"))
        .map(|r| r.value.to_ascii_lowercase())
}

fn determine_body_kind(
    joined: &str,
    json_flag: bool,
    raw_flag: bool,
    ct: Option<&str>,
) -> crate::Body {
    if json_flag {
        return crate::Body::Json;
    }
    if let Some(ct) = ct {
        if ct.contains("json") {
            return crate::Body::Json;
        }
        if ct.contains("application/x-www-form-urlencoded") {
            return crate::Body::Form;
        }
    }
    if looks_like_json(joined) {
        crate::Body::Json
    } else if raw_flag {
        crate::Body::Raw
    } else {
        crate::Body::Form
    }
}

fn normalize_method(raw: &str, label: &str, warnings: &mut Vec<String>) -> String {
    if let Some(method) = method_token(raw) {
        return method.to_owned();
    }
    warnings.push(format!("{label}: invalid method was replaced with GET"));
    "GET".into()
}

fn decode_base64(s: &str) -> Option<Vec<u8>> {
    let mut vals: Vec<u32> = Vec::new();
    let mut padding = 0usize;
    for ch in s.chars() {
        if ch.is_whitespace() {
            continue;
        }
        if ch == '=' {
            padding += 1;
            continue;
        }
        if padding > 0 {
            return None;
        }
        let v = match ch {
            'A'..='Z' => ch as u32 - 'A' as u32,
            'a'..='z' => ch as u32 - 'a' as u32 + 26,
            '0'..='9' => ch as u32 - '0' as u32 + 52,
            '+' => 62,
            '/' => 63,
            _ => return None,
        };
        vals.push(v);
    }
    if padding > 2 || vals.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < vals.len() {
        let rem = vals.len() - i;
        if rem >= 4 {
            let n = (vals[i] << 18) | (vals[i + 1] << 12) | (vals[i + 2] << 6) | vals[i + 3];
            out.push((n >> 16) as u8);
            out.push((n >> 8) as u8);
            out.push(n as u8);
            i += 4;
        } else if rem == 3 {
            let n = (vals[i] << 18) | (vals[i + 1] << 12) | (vals[i + 2] << 6);
            out.push((n >> 16) as u8);
            out.push((n >> 8) as u8);
            break;
        } else if rem == 2 {
            let n = (vals[i] << 18) | (vals[i + 1] << 12);
            out.push((n >> 16) as u8);
            break;
        } else {
            return None;
        }
    }
    Some(out)
}

fn parse_header_line(line: &str) -> Option<crate::Row> {
    let t = line.trim();
    if t.is_empty() {
        return None;
    }
    if let Some((k, v)) = t.split_once(':') {
        let key = k.trim();
        if key.is_empty() {
            return None;
        }
        return Some(crate::Row {
            key: key.to_string(),
            value: v.trim().to_string(),
            description: String::new(),
            enabled: true,
            raw: None,
        });
    }
    if let Some(k) = t.strip_suffix(';') {
        let key = k.trim();
        if !key.is_empty() {
            return Some(crate::Row {
                key: key.to_string(),
                value: String::new(),
                description: String::new(),
                enabled: true,
                raw: None,
            });
        }
    }
    None
}

type AuthTuple = (crate::Auth, String, String);

fn extract_authorization_headers(
    headers: Vec<crate::Row>,
    existing: Option<AuthTuple>,
    label: &str,
    warnings: &mut Vec<String>,
) -> (Vec<crate::Row>, Option<AuthTuple>) {
    let mut existing = existing;
    let mut out = Vec::new();
    for row in headers {
        if row.enabled && row.key.trim().eq_ignore_ascii_case("authorization") {
            let v = row.value.trim().to_string();
            if v.is_empty() {
                continue;
            }
            if existing.is_some() {
                warnings.push(format!(
                    "{label}: conflicting manual Authorization header was dropped; the auth setting wins"
                ));
                continue;
            }
            let (scheme, rest) = first_word(&v);
            // A whole header reference or pre-encoded Basic value cannot be
            // reconstructed from a username/password pair or a Bearer token.
            if reference_whole(&v)
                || (scheme.eq_ignore_ascii_case("basic") && reference_whole(rest))
            {
                existing = Some((crate::Auth::None, String::new(), String::new()));
                out.push(row);
                continue;
            }
            match scheme.to_ascii_lowercase().as_str() {
                "bearer" => {
                    existing = Some((crate::Auth::Bearer, String::new(), rest.to_string()));
                }
                "basic" => {
                    if let Some(bytes) = decode_base64(rest) {
                        match String::from_utf8(bytes) {
                            Ok(text) => {
                                let (u, p) = split_outside_braces(&text, ':');
                                existing = Some((crate::Auth::Basic, u, p));
                            }
                            Err(_) => {
                                warnings.push(format!(
                                    "{label}: could not decode the Basic Authorization value; credentials were dropped"
                                ));
                                existing = Some((crate::Auth::Basic, String::new(), String::new()));
                            }
                        }
                    } else {
                        warnings.push(format!(
                            "{label}: could not decode the Basic Authorization value; credentials were dropped"
                        ));
                        existing = Some((crate::Auth::Basic, String::new(), String::new()));
                    }
                }
                _ if rest.is_empty() => {
                    // Treat a bare literal as a credential for redaction.
                    existing = Some((crate::Auth::Bearer, String::new(), scheme.to_string()));
                }
                _ => {
                    warnings.push(format!(
                        "{label}: unsupported Authorization scheme was dropped"
                    ));
                }
            }
            continue;
        }
        out.push(row);
    }
    (out, existing)
}

fn scalar_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

fn description_to_string(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Object(o)) => o.get("content").map(scalar_to_string).unwrap_or_default(),
        _ => String::new(),
    }
}

fn rows_from_array<'a>(arr: impl IntoIterator<Item = &'a Value>) -> Vec<crate::Row> {
    let mut out = Vec::new();
    for el in arr {
        match el {
            Value::Object(o) => {
                out.push(crate::Row {
                    key: o.get("key").map(scalar_to_string).unwrap_or_default(),
                    value: o.get("value").map(scalar_to_string).unwrap_or_default(),
                    description: description_to_string(o.get("description")),
                    enabled: o.get("disabled").and_then(Value::as_bool) != Some(true),
                    raw: None,
                });
            }
            Value::String(s) => {
                if let Some(row) = parse_header_line(s) {
                    out.push(row);
                }
            }
            _ => {}
        }
    }
    out
}

fn rows_from_value(v: Option<&Value>) -> Vec<crate::Row> {
    match v {
        Some(Value::Array(a)) => rows_from_array(a),
        Some(Value::String(s)) => s.lines().filter_map(parse_header_line).collect(),
        _ => Vec::new(),
    }
}

fn string_array(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().map(scalar_to_string).collect(),
        Value::String(s) => vec![s.clone()],
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------- cURL

#[derive(Default)]
struct CurlState {
    method: Option<String>,
    headers: Vec<crate::Row>,
    data_segments: Vec<String>,
    json_data: bool,
    raw_data: bool,
    form: Vec<crate::Part>,
    urls: Vec<String>,
    get: bool,
    head: bool,
    user: Option<String>,
    oauth_bearer: Option<String>,
    digest: bool,
    warnings: Vec<String>,
}

impl CurlState {
    fn value_flag(&mut self, kind: &str, val: &str) -> Result<(), String> {
        match kind {
            "request" => self.method = Some(val.to_string()),
            "proto" => {
                if val != "=http,https" {
                    self.warnings.push(
                        "custom --proto policy ignored; only HTTP and HTTPS are supported".into(),
                    );
                }
            }
            "header" if val.trim_start().starts_with('@') => {
                return Err("header files are not supported; pass literal headers only".into());
            }
            "url" => self.urls.push(val.to_string()),
            "header" => match parse_header_line(val) {
                Some(row) => self.headers.push(row),
                None => self
                    .warnings
                    .push("malformed --header value was ignored".into()),
            },
            "data" | "json" | "data-raw" => {
                if kind != "data-raw" && val.starts_with('@') {
                    return Err(
                        "file inputs such as @path are not supported; pass literal data only"
                            .into(),
                    );
                }
                if kind == "json" {
                    self.json_data = true;
                }
                if kind == "data-raw" {
                    self.raw_data = true;
                }
                self.data_segments.push(val.to_string());
            }
            "data-urlencode" => {
                let seg = encode_data_urlencode(val)?;
                self.data_segments.push(seg);
            }
            "form" | "form-string" => {
                if kind == "form" && is_file_form_value(val) {
                    return Err(
                        "file inputs in form fields are not supported; no files were read".into(),
                    );
                }
                let (name, value) = val
                    .split_once('=')
                    .ok_or("expected name=value in multipart field")?;
                if kind == "form" && value.contains(';') {
                    return Err("Multipart field options are not supported. Use --form-string for literal values.".into());
                }
                self.form.push(crate::Part {
                    name: name.into(),
                    value: value.into(),
                    enabled: true,
                    ..Default::default()
                });
            }
            "user" => self.user = Some(val.to_string()),
            "oauth2-bearer" => self.oauth_bearer = Some(val.to_string()),
            "cookie" => {
                if val.starts_with('@') {
                    return Err("cookie files are not supported; no files were read".into());
                }
                self.warnings
                    .push("unsupported --cookie value was ignored".into());
            }
            _ => {}
        }
        Ok(())
    }
}

fn is_file_form_value(val: &str) -> bool {
    if val.starts_with('@') || val.starts_with('<') || val.contains(";filename=") {
        return true;
    }
    if let Some(eq) = val.find('=') {
        let after = &val[eq + 1..];
        return after.starts_with('@') || after.starts_with('<') || after.contains(";filename=");
    }
    if let Some(at) = val.find('@') {
        let before = &val[..at];
        return !before.is_empty() && !before.contains(' ');
    }
    false
}

fn encode_data_urlencode(val: &str) -> Result<String, String> {
    let file_err =
        || "file inputs such as @path are not supported; pass literal data only".to_string();
    if let Some(content) = val.strip_prefix('=') {
        return Ok(encode_form_component(content));
    }
    if val.starts_with('@') {
        return Err(file_err());
    }
    match val.find('=') {
        Some(eq) => {
            if val[..eq].contains('@') {
                return Err(file_err());
            }
            Ok(format!(
                "{}={}",
                encode_form_component(&val[..eq]),
                encode_form_component(&val[eq + 1..])
            ))
        }
        None => {
            if val.contains('@') {
                return Err(file_err());
            }
            Ok(encode_form_component(val))
        }
    }
}

fn has_shell_substitution(input: &str) -> bool {
    input.contains("$(")
        || input.contains("`")
        || input.contains("${")
        || input.contains("<(")
        || input.contains(">(")
        || input.contains("$'")
}

fn is_shell_operator(token: &str) -> bool {
    matches!(
        token,
        ";" | "&&" | "||" | "|" | ">" | ">>" | "<" | "<<" | ">&"
    ) || token.starts_with('>')
}

fn is_safe_flag_name(name: &str) -> bool {
    name.len() <= 40
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

const UNSUPPORTED_VALUE_LONGS: &[&str] = &[
    "--user-agent",
    "--referer",
    "--proxy",
    "--proxy-user",
    "--noproxy",
    "--max-time",
    "--connect-timeout",
    "--retry",
    "--retry-delay",
    "--retry-max-time",
    "--limit-rate",
    "--max-redirs",
    "--write-out",
    "--resolve",
    "--connect-to",
    "--interface",
    "--local-port",
    "--speed-limit",
    "--speed-time",
    "--cert-type",
    "--key-type",
    "--ciphers",
    "--engine",
    "--range",
    "--keepalive-time",
    "--dns-servers",
    "--dns-interface",
    "--dns-ipv4-addr",
    "--dns-ipv6-addr",
    "--unix-socket",
    "--abstract-unix-socket",
    "--telnet-options",
];

const FILE_LONGS: &[&str] = &[
    "--config",
    "--output",
    "--remote-name",
    "--remote-header-name",
    "--dump-header",
    "--cookie-jar",
    "--cert",
    "--key",
    "--cacert",
    "--capath",
    "--upload-file",
    "--trace",
    "--trace-ascii",
    "--alt-svc",
    "--hsts",
    "--etag-save",
    "--etag-compare",
];

fn parse_curl(input: &str) -> Result<Preview, String> {
    if input.contains('\0') {
        return Err("curl command contains a NUL byte".into());
    }
    if has_shell_substitution(input) {
        return Err("shell substitutions are not supported; pass literal values only".into());
    }
    let normalized = input
        .replace("\\\r\n", " ")
        .replace("\\\n", " ")
        .replace("\\\r", " ");
    let tokens = shell_words::split(&normalized)
        .map_err(|_| "could not parse the curl command".to_string())?;
    if tokens.is_empty() {
        return Err("empty curl command".into());
    }
    let first = &tokens[0];
    if !(first == "curl" || first.ends_with("/curl")) {
        return Err("expected a curl command or Postman collection or environment JSON".into());
    }

    let mut state = CurlState::default();
    let mut i = 1usize;
    let mut eoo = false;
    while i < tokens.len() {
        let token = tokens[i].clone();
        if !eoo {
            if token == "--" {
                eoo = true;
                i += 1;
                continue;
            }
            if token == "curl"
                || ((token.starts_with('/') || token.starts_with('.')) && token.ends_with("/curl"))
            {
                return Err("multiple shell commands are not supported".into());
            }
            if is_shell_operator(&token) {
                return Err("shell operators are not supported".into());
            }
            if token.starts_with("--") {
                let (name, inline) = match token.split_once('=') {
                    Some((n, v)) => (n.to_string(), Some(v.to_string())),
                    None => (token.clone(), None),
                };
                let kind = match name.as_str() {
                    "--request" => Some("request"),
                    "--url" => Some("url"),
                    "--header" => Some("header"),
                    "--data" | "--data-ascii" | "--data-binary" => Some("data"),
                    "--json" => Some("json"),
                    "--data-raw" => Some("data-raw"),
                    "--data-urlencode" => Some("data-urlencode"),
                    "--form" => Some("form"),
                    "--form-string" => Some("form-string"),
                    "--user" => Some("user"),
                    "--oauth2-bearer" => Some("oauth2-bearer"),
                    "--cookie" => Some("cookie"),
                    "--proto" => Some("proto"),
                    _ => None,
                };
                if let Some(kind) = kind {
                    let value = if let Some(v) = inline {
                        v
                    } else {
                        i += 1;
                        if i >= tokens.len() {
                            return Err(format!("{name} requires a value"));
                        }
                        tokens[i].clone()
                    };
                    state.value_flag(kind, &value)?;
                } else if FILE_LONGS.contains(&name.as_str()) {
                    return Err(format!("{name} reads or writes files and is not supported"));
                } else if UNSUPPORTED_VALUE_LONGS.contains(&name.as_str()) {
                    if inline.is_none() && i + 1 < tokens.len() {
                        i += 1;
                    }
                    state
                        .warnings
                        .push(format!("unsupported flag {name} was ignored"));
                } else {
                    match name.as_str() {
                        "--head" => state.head = true,
                        "--get" => state.get = true,
                        "--basic" | "--globoff" => {}
                        "--digest" | "--ntlm" => {
                            state.digest = true;
                            state.warnings.push(format!("unsupported auth type {name} was ignored"));
                        }
                        "--insecure" => state
                            .warnings
                            .push("unsupported flag --insecure was ignored; TLS certificates are still verified".into()),
                        _ => {
                            if is_safe_flag_name(&name) {
                                state.warnings.push(format!("unsupported flag {name} was ignored"));
                            } else {
                                state.warnings.push("an unsupported flag was ignored".into());
                            }
                        }
                    }
                }
                i += 1;
                continue;
            }
            if token.starts_with('-') && token.len() > 1 {
                let body = token[1..].to_string();
                let chars: Vec<(usize, char)> = body.char_indices().collect();
                let mut j = 0usize;
                while j < chars.len() {
                    let (pos, ch) = chars[j];
                    if matches!(ch, 'o' | 'O' | 'D' | 'c' | 'K' | 'E' | 'T') {
                        return Err(format!("-{ch} reads or writes files and is not supported"));
                    }
                    let kind = match ch {
                        'X' => Some("request"),
                        'H' => Some("header"),
                        'd' => Some("data"),
                        'u' => Some("user"),
                        'F' => Some("form"),
                        'b' => Some("cookie"),
                        _ => None,
                    };
                    let unsupported_value = matches!(
                        ch,
                        'A' | 'e'
                            | 'm'
                            | 'w'
                            | 'x'
                            | 'U'
                            | 'y'
                            | 'z'
                            | 'Y'
                            | 'r'
                            | 'P'
                            | 'C'
                            | 'Q'
                            | 't'
                    );
                    if kind.is_some() || unsupported_value {
                        let rest = &body[pos + ch.len_utf8()..];
                        let value = if !rest.is_empty() {
                            rest.to_string()
                        } else {
                            i += 1;
                            if i >= tokens.len() {
                                return Err(format!("flag -{ch} requires a value"));
                            }
                            tokens[i].clone()
                        };
                        if let Some(kind) = kind {
                            state.value_flag(kind, &value)?;
                        } else if ch.is_ascii_alphanumeric() {
                            state
                                .warnings
                                .push(format!("unsupported flag -{ch} was ignored"));
                        } else {
                            state
                                .warnings
                                .push("an unsupported flag was ignored".into());
                        }
                        break;
                    }
                    match ch {
                        'I' => state.head = true,
                        'G' => state.get = true,
                        'k' => state.warnings.push(
                            "unsupported flag -k was ignored; TLS certificates are still verified"
                                .into(),
                        ),
                        _ => {
                            if ch.is_ascii_alphanumeric() || ch == '#' {
                                state
                                    .warnings
                                    .push(format!("unsupported flag -{ch} was ignored"));
                            } else {
                                state
                                    .warnings
                                    .push("an unsupported flag was ignored".into());
                            }
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
        }
        state.urls.push(token);
        i += 1;
    }

    if state.urls.is_empty() {
        return Err("curl command has no URL".into());
    }

    if !state.form.is_empty() && (!state.data_segments.is_empty() || state.get || state.head) {
        return Err("Multipart fields cannot be combined with data, --get or --head.".into());
    }
    let label = "curl request";
    let urls = state.urls.clone();
    let mut requests = Vec::new();
    for url in urls {
        let mut r = crate::Request::default();
        let method_raw = if let Some(m) = &state.method {
            m.clone()
        } else if state.head {
            "HEAD".into()
        } else if state.get {
            "GET".into()
        } else if !state.data_segments.is_empty() || !state.form.is_empty() {
            "POST".into()
        } else {
            "GET".into()
        };
        r.method = normalize_method(&method_raw, label, &mut state.warnings);

        let (clean_url, userinfo) = strip_url_userinfo(&url);
        let joined = state.data_segments.join("&");
        let ct = content_type(&state.headers);

        let mut existing: Option<AuthTuple> = None;
        if state.digest && state.user.is_some() {
            state
                .warnings
                .push(format!("{label}: unsupported digest auth was ignored"));
        } else if let Some(u) = &state.user {
            let (user, pass) = split_outside_braces(u, ':');
            existing = Some((crate::Auth::Basic, user, pass));
        } else if let Some(t) = &state.oauth_bearer {
            existing = Some((crate::Auth::Bearer, String::new(), t.clone()));
        }
        if existing.is_none() {
            if let Some((user, pass)) = userinfo.clone() {
                existing = Some((crate::Auth::Basic, user, pass));
            }
        } else if userinfo.is_some() {
            state.warnings.push(format!(
                "{label}: URL user information was ignored because explicit auth is set"
            ));
        }

        let (remaining, existing) = extract_authorization_headers(
            state.headers.clone(),
            existing,
            label,
            &mut state.warnings,
        );
        if let Some((auth, key, value)) = existing {
            r.auth = auth;
            r.auth_key = key;
            r.auth_value = value;
        }
        r.headers = remaining;

        if state.get {
            let final_url = if joined.is_empty() {
                clean_url.clone()
            } else {
                append_query(&clean_url, &joined)
            };
            r.set_url(final_url);
        } else {
            r.set_url(clean_url);
            if !state.form.is_empty() {
                r.body_kind = crate::Body::Multipart;
                r.parts = state.form.clone();
            } else if !state.data_segments.is_empty() {
                r.body_kind =
                    determine_body_kind(&joined, state.json_data, state.raw_data, ct.as_deref());
                r.body = joined.clone();
            }
        }
        sanitize_parsed(&mut r, label, &mut state.warnings);
        requests.push(r);
    }

    Ok(Preview {
        requests,
        warnings: dedup(state.warnings),
        ..Preview::default()
    })
}

// ------------------------------------------------------------- Postman

fn query_columns(segment: &str) -> (&str, &str) {
    crate::separator(segment, '=').map_or((segment, ""), |i| (&segment[..i], &segment[i + 1..]))
}

// Raw URLs may include some or all disabled rows. Reserve a segment for each
// enabled row and match optional rows only when the raw URL has room for them.
fn reconcile_query(rows: &mut [crate::Row], mut raw: &[crate::Row], managed: &[&str]) {
    let mut enabled = rows.iter().filter(|row| row.enabled).count();
    let total = rows.len();
    let mut next_enabled = 0;
    for index in 0..total {
        // Scan each run of disabled rows once, even for repeated keys.
        next_enabled = next_enabled.max(index);
        while next_enabled < total && !rows[next_enabled].enabled {
            next_enabled += 1;
        }
        let row = &rows[index];
        if let Some((original, rest)) = raw.split_first()
            && (row.enabled || raw.len() > enabled)
        {
            let (key, value) = query_columns(original.raw.as_deref().unwrap_or_default());
            let same_key = row.key == key || row.key == original.key;
            let same_value = row.value == value || row.value == original.value;
            // A disabled row can have an edited value. Match its key when
            // there is room, but prefer a full match on the next enabled row.
            let next_matches = rows.get(next_enabled).is_some_and(|next| {
                (next.key == key || next.key == original.key)
                    && (next.value == value || next.value == original.value)
            });
            let repeated = rest.first().is_some_and(|other| other.raw == original.raw);
            let consume = row.enabled
                || raw.len() == total - index
                || (same_key && (!next_matches || repeated));
            if consume {
                raw = rest;
            }
            if row.enabled {
                enabled -= 1;
            }
            if consume && same_key {
                let row = &mut rows[index];
                // An edited value still has a confirmed key. Never adopt a
                // stale value or turn a structured template into literal braces.
                let template_key = encoded_template(&row.key, key);
                let template_value = encoded_template(&row.value, value);
                row.key.clone_from(&original.key);
                if same_value {
                    row.value.clone_from(&original.value);
                }
                if same_value && !template_key && !template_value {
                    row.raw.clone_from(&original.raw);
                } else {
                    // Rebuild only the changed column. Re-encoding both would
                    // activate literal escaped braces in the other column.
                    let mut segment = if template_key {
                        crate::encode_component(&row.key, true)
                    } else {
                        key.to_owned()
                    };
                    if !same_value || original.raw.as_deref() != Some(key) {
                        segment.push('=');
                        if !same_value || template_value {
                            segment.push_str(&crate::encode_component(&row.value, true));
                        } else {
                            segment.push_str(value);
                        }
                    }
                    row.raw = Some(segment);
                }
                continue;
            }
        }
        let row = &mut rows[index];
        // Missing or stale raw data cannot exempt an encoded credential key
        // from filtering. Leave other unconfirmed escapes as literal user data.
        if row.key.contains('%') {
            let decoded = percent_decode(&row.key);
            if crate::sensitive(&decoded) || managed.contains(&decoded.as_str()) {
                row.key = decoded;
            }
        }
    }
}

// A template explicitly present in structured data must remain expandable.
// When both spellings are escaped, the braces are literal data.
fn encoded_template(structured: &str, raw: &str) -> bool {
    structured.matches("{{").count() > raw.matches("{{").count()
}

#[derive(Default)]
struct PostmanWalker {
    out: Preview,
    ids: BTreeSet<String>,
    next_folder_suffix: BTreeMap<String, usize>,
    credential_vars: BTreeMap<String, BTreeSet<String>>,
    // Keep names of blocked managed keys for sanitizing child rows. Never store their values.
    managed: BTreeMap<String, crate::FolderAuth>,
    saw_script: bool,
}
impl PostmanWalker {
    fn parse_request(&mut self, item: &Value, name: &str, folder: &str) {
        let label = safe_label(name);
        let req_val = item.get("request").expect("request checked by caller");
        let req_obj = req_val.as_object();

        let mut r = crate::Request::default();
        if !name.trim().is_empty() {
            r.name = name.to_string();
        }
        r.folder = folder.to_owned();
        r.description = description_to_string(
            req_obj
                .and_then(|o| o.get("description"))
                .or_else(|| item.get("description")),
        );
        r.id = self.import_id(item.get("id"));

        let method_raw = req_obj
            .and_then(|o| o.get("method"))
            .and_then(Value::as_str)
            .unwrap_or("GET");
        r.method = normalize_method(method_raw, &label, &mut self.out.warnings);

        let headers_all = rows_from_value(req_obj.and_then(|o| o.get("header")));
        let ct = content_type(&headers_all);

        let explicit = req_obj.and_then(|o| o.get("auth")).filter(|a| !a.is_null());
        let root = folder.split('/').next().unwrap_or_default();
        let mut existing = explicit.and_then(|a| self.parse_auth(a, &label, root));
        // Even an unsupported manual override must block parent credentials.
        // Remember references before conflicting or unsupported headers are removed.
        let mut manual = false;
        for header in headers_all
            .iter()
            .filter(|h| h.enabled && h.key.trim().eq_ignore_ascii_case("authorization"))
        {
            manual = true;
            collection::note_reference(
                &header.value,
                self.credential_vars.entry(root.into()).or_default(),
            );
        }
        if explicit.is_none() && !manual {
            r.auth = crate::Auth::Inherit;
        }

        let query_key = match &existing {
            Some((crate::Auth::Query, key, _)) => key.as_str(),
            _ => "",
        };
        let userinfo = self.apply_url(&mut r, query_key, req_val, &label);
        if existing.is_none() {
            if let Some((user, pass)) = userinfo {
                existing = Some((crate::Auth::Basic, user, pass));
            }
        } else if let Some((user, pass)) = userinfo {
            let names = self.credential_vars.entry(root.into()).or_default();
            collection::note_reference(&user, names);
            collection::note_reference(&pass, names);
            self.out.warnings.push(format!(
                "{label}: URL user information was ignored because explicit auth is set"
            ));
        }

        let (remaining, existing) =
            extract_authorization_headers(headers_all, existing, &label, &mut self.out.warnings);
        if let Some((auth, key, value)) = existing {
            r.auth = auth;
            r.auth_key = key;
            r.auth_value = value;
        }
        r.headers = remaining;

        if let Some(obj) = req_obj {
            if obj.contains_key("event") {
                self.saw_script = true;
            }
            let (kind, body) = self.parse_body(obj, ct.as_deref(), &label, &mut r.parts);
            r.body_kind = kind;
            r.body = body;
        }

        collection::record_credentials(
            &r,
            &self.managed,
            self.credential_vars.entry(root.into()).or_default(),
        );
        // A manual Authorization header changes inheritance, but a copy of
        // the parent's managed key is still credential material.
        if collection::drop_inherited_duplicate(&mut r, &self.managed) {
            self.out.warnings.push(format!(
                "{label}: duplicate managed API key fields were omitted"
            ));
        }
        if let Some(responses) = item.get("response").and_then(Value::as_array) {
            let examples = collection::clean_examples(responses, &mut self.out.warnings);
            if !examples.is_empty() {
                self.out.examples.insert(r.id.clone(), examples);
            }
        }
        sanitize_parsed(&mut r, &label, &mut self.out.warnings);
        self.out.requests.push(r);
    }

    fn apply_url(
        &mut self,
        r: &mut crate::Request,
        query_key: &str,
        req_val: &Value,
        label: &str,
    ) -> Option<(String, String)> {
        let url_val: Option<&Value> = match req_val {
            Value::String(_) => Some(req_val),
            Value::Object(o) => o.get("url"),
            _ => None,
        };
        match url_val {
            Some(Value::String(s)) => {
                if s.trim().is_empty() {
                    self.out
                        .warnings
                        .push(format!("{label}: request has no URL"));
                    return None;
                }
                let (clean, ui) = strip_url_userinfo(s);
                r.set_url(clean);
                ui
            }
            Some(Value::Object(u)) => {
                let mut userinfo = None;
                match u.get("raw").and_then(Value::as_str) {
                    Some(raw) => {
                        let (clean, ui) = strip_url_userinfo(raw);
                        userinfo = ui;
                        r.set_url(clean);
                    }
                    None => {
                        let base = build_base_url(u);
                        if base.is_empty() {
                            self.out
                                .warnings
                                .push(format!("{label}: request has no URL"));
                        } else {
                            let (clean, ui) = strip_url_userinfo(&base);
                            userinfo = ui;
                            r.set_url(clean);
                        }
                    }
                }
                if let Some(q) = u.get("query") {
                    if q.is_array() {
                        let raw = std::mem::take(&mut r.params);
                        r.params = rows_from_value(Some(q));
                        let mut keys =
                            collection::managed_keys(&self.managed, &r.folder, crate::Auth::Query);
                        keys.push(query_key);
                        reconcile_query(&mut r.params, &raw, &keys);
                    } else {
                        self.out
                            .warnings
                            .push(format!("{label}: unsupported URL query format was ignored"));
                    }
                }
                let has_variable = match u.get("variable") {
                    Some(Value::Array(a)) => !a.is_empty(),
                    Some(_) => true,
                    None => false,
                };
                if has_variable {
                    self.out
                        .warnings
                        .push(format!("{label}: unsupported URL variables were ignored"));
                }
                userinfo
            }
            Some(_) => {
                self.out
                    .warnings
                    .push(format!("{label}: unsupported URL format was ignored"));
                None
            }
            None => {
                self.out
                    .warnings
                    .push(format!("{label}: request has no URL"));
                None
            }
        }
    }

    fn parse_auth(&mut self, auth_val: &Value, label: &str, root: &str) -> Option<AuthTuple> {
        fn attr_pairs(v: &Value) -> Vec<(String, String)> {
            match v {
                Value::Array(a) => a
                    .iter()
                    .filter_map(|el| {
                        let o = el.as_object()?;
                        Some((
                            o.get("key").map(scalar_to_string).unwrap_or_default(),
                            o.get("value").map(scalar_to_string).unwrap_or_default(),
                        ))
                    })
                    .collect(),
                Value::Object(o) => o
                    .iter()
                    .map(|(k, val)| {
                        let value = val
                            .as_object()
                            .and_then(|inner| inner.get("value"))
                            .map(scalar_to_string)
                            .unwrap_or_else(|| scalar_to_string(val));
                        (k.clone(), value)
                    })
                    .collect(),
                Value::String(s) => vec![(String::new(), s.clone())],
                _ => Vec::new(),
            }
        }
        fn attr_get<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
            pairs
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v.as_str())
        }

        let (ty, pairs): (String, Vec<(String, String)>) = match auth_val {
            Value::String(s) => (s.to_ascii_lowercase(), Vec::new()),
            Value::Object(o) => {
                let ty = o
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let source = o.get(&ty).or_else(|| o.get("auth"));
                (ty, source.map(attr_pairs).unwrap_or_default())
            }
            _ => {
                self.out
                    .warnings
                    .push(format!("{label}: malformed auth was ignored"));
                return None;
            }
        };

        match ty.as_str() {
            "" => {
                self.out
                    .warnings
                    .push(format!("{label}: malformed auth was ignored"));
                None
            }
            "noauth" => None,
            "bearer" => {
                let token = attr_get(&pairs, "token")
                    .or_else(|| pairs.first().map(|(_, v)| v.as_str()))
                    .unwrap_or("")
                    .to_string();
                Some((crate::Auth::Bearer, String::new(), token))
            }
            "basic" => {
                let user = attr_get(&pairs, "username")
                    .or_else(|| attr_get(&pairs, "user"))
                    .unwrap_or("")
                    .to_string();
                let pass = attr_get(&pairs, "password")
                    .or_else(|| attr_get(&pairs, "pass"))
                    .unwrap_or("")
                    .to_string();
                Some((crate::Auth::Basic, user, pass))
            }
            "apikey" => {
                let key = attr_get(&pairs, "key").unwrap_or("").to_string();
                let value = attr_get(&pairs, "value").unwrap_or("").to_string();
                let loc = attr_get(&pairs, "in")
                    .unwrap_or("header")
                    .to_ascii_lowercase();
                if loc.contains("query") {
                    Some((crate::Auth::Query, key, value))
                } else {
                    if !loc.contains("header") {
                        self.out.warnings.push(format!(
                            "{label}: unsupported API key location was treated as a header"
                        ));
                    }
                    Some((crate::Auth::Header, key, value))
                }
            }
            _ => {
                // Keep public settings such as OAuth scopes and endpoint URLs.
                for (key, value) in &pairs {
                    if collection::credential_field(key) {
                        collection::note_reference(
                            value,
                            self.credential_vars.entry(root.into()).or_default(),
                        );
                    }
                }
                self.out
                    .warnings
                    .push(format!("{label}: unsupported auth type was ignored"));
                None
            }
        }
    }

    fn parse_body(
        &mut self,
        obj: &Map<String, Value>,
        ct: Option<&str>,
        label: &str,
        parts: &mut Vec<crate::Part>,
    ) -> (crate::Body, String) {
        let Some(body_val) = obj.get("body") else {
            return (crate::Body::None, String::new());
        };
        match body_val {
            Value::String(s) => (determine_raw_kind(s, ct, false), s.clone()),
            Value::Object(b) => {
                if b.get("disabled").and_then(Value::as_bool) == Some(true) {
                    self.out
                        .warnings
                        .push(format!("{label}: disabled request body was omitted"));
                    return (crate::Body::None, String::new());
                }
                let mode = b
                    .get("mode")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if mode.is_empty() && b.contains_key("raw") {
                    let raw = b.get("raw").map(scalar_to_string).unwrap_or_default();
                    return (determine_raw_kind(&raw, ct, false), raw);
                }
                match mode.as_str() {
                    "raw" => {
                        let raw = b.get("raw").map(scalar_to_string).unwrap_or_default();
                        let lang_json = b
                            .get("options")
                            .and_then(|o| o.get("raw"))
                            .and_then(|o| o.get("language"))
                            .and_then(Value::as_str)
                            .is_some_and(|l| l.eq_ignore_ascii_case("json"));
                        (determine_raw_kind(&raw, ct, lang_json), raw)
                    }
                    "urlencoded" => {
                        let Some(fields) = b.get("urlencoded").and_then(Value::as_array) else {
                            self.out
                                .warnings
                                .push(format!("{label}: invalid URL-encoded fields omitted"));
                            return (crate::Body::None, String::new());
                        };
                        let fields = fields.iter().filter(|f| {
                            if f["type"] == "file" || f.get("src").is_some() {
                                self.out
                                    .warnings
                                    .push(format!("{label}: skipped file in URL-encoded fields"));
                                return false;
                            }
                            true
                        });
                        // Keep mixed literal/template credentials until record_credentials
                        // has withheld their variables. sanitize_parsed removes literals.
                        let rows = rows_from_array(fields);
                        parts.extend(rows.iter().map(|row| crate::Part {
                            name: row.key.clone(),
                            value: row.value.clone(),
                            enabled: row.enabled,
                            file: false,
                            content_type: String::new(),
                        }));
                        if rows.iter().any(|r| !r.enabled) {
                            self.out.warnings.push(format!(
                                "{label}: disabled URL-encoded fields are kept as metadata until body edits"
                            ));
                        }
                        let body = rows
                            .iter()
                            .filter(|r| r.enabled)
                            .map(|r| encode_pair(&r.key, &r.value))
                            .collect::<Vec<_>>()
                            .join("&");
                        (crate::Body::Form, body)
                    }
                    "formdata" => {
                        if let Some(fields) = b.get("formdata").and_then(Value::as_array) {
                            for field in fields {
                                let name = field["key"].as_str().unwrap_or_default().to_string();
                                let file = field["type"] == "file"
                                    || field.get("src").is_some()
                                    || field.get("file").is_some();
                                let value = if file {
                                    self.out.warnings.push(format!("{label}: file fields disabled. Choose local files before sending."));
                                    String::new()
                                } else {
                                    scalar_to_string(&field["value"])
                                };
                                parts.push(crate::Part {
                                    name,
                                    value,
                                    file,
                                    enabled: !file && field["disabled"] != true,
                                    content_type: field["contentType"]
                                        .as_str()
                                        .unwrap_or_default()
                                        .to_string(),
                                })
                            }
                        } else {
                            self.out
                                .warnings
                                .push(format!("{label}: invalid multipart fields omitted"));
                        }
                        (crate::Body::Multipart, String::new())
                    }
                    "graphql" => {
                        self.out
                            .warnings
                            .push(format!("{label}: unsupported GraphQL body was ignored"));
                        (crate::Body::None, String::new())
                    }
                    "file" => {
                        self.out.warnings.push(format!(
                            "{label}: binary file path removed. Choose a local file before sending."
                        ));
                        (crate::Body::Binary, String::new())
                    }
                    _ => {
                        self.out
                            .warnings
                            .push(format!("{label}: unsupported body mode was ignored"));
                        (crate::Body::None, String::new())
                    }
                }
            }
            _ => {
                self.out
                    .warnings
                    .push(format!("{label}: unsupported body format was ignored"));
                (crate::Body::None, String::new())
            }
        }
    }
}

fn determine_raw_kind(text: &str, ct: Option<&str>, language_json: bool) -> crate::Body {
    if ct.is_some_and(crate::form_content_type) {
        crate::Body::Form
    } else if language_json || ct.is_some_and(|ct| ct.contains("json")) || looks_like_json(text) {
        crate::Body::Json
    } else {
        crate::Body::Raw
    }
}

fn build_base_url(u: &Map<String, Value>) -> String {
    let protocol = u
        .get("protocol")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let host: Vec<String> = match u.get("host") {
        Some(v) => string_array(v)
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect(),
        None => Vec::new(),
    };
    let path: String = match u.get("path") {
        Some(Value::Array(_)) => {
            let segs = string_array(u.get("path").expect("array checked"));
            if segs.is_empty() {
                String::new()
            } else {
                format!("/{}", segs.join("/"))
            }
        }
        Some(Value::String(s)) => {
            if s.is_empty() {
                String::new()
            } else if s.starts_with('/') {
                s.clone()
            } else {
                format!("/{s}")
            }
        }
        _ => String::new(),
    };
    if host.is_empty() {
        return path;
    }
    let mut base = if !protocol.is_empty() {
        format!("{protocol}://")
    } else if host[0].starts_with("{{") {
        String::new()
    } else {
        "https://".into()
    };
    base.push_str(&host.join("."));
    if let Some(port) = u
        .get("port")
        .map(scalar_to_string)
        .filter(|p| !p.is_empty())
    {
        base.push(':');
        base.push_str(&port);
    }
    base.push_str(&path);
    if let Some(hash) = u.get("hash").and_then(Value::as_str) {
        base.push('#');
        base.push_str(hash);
    }
    base
}

fn parse_json(input: &str) -> Result<Preview, String> {
    let value: Value = serde_json::from_str(input)
        .map_err(|_| "Invalid JSON. Choose a Postman or OpenAPI 3.x JSON file.".to_string())?;
    let obj = value
        .as_object()
        .ok_or_else(|| "Expected a Postman or OpenAPI 3.x JSON object.".to_string())?;
    // The CLI checks for an item array before calling this shared parser.
    // Never interpret a Postman collection's extra metadata as runnable operations.
    if !obj.contains_key("item") {
        if obj.contains_key("values") || obj.contains_key("_postman_variable_scope") {
            return environment::parse(&value);
        }
        if obj.contains_key("openapi") || obj.contains_key("swagger") {
            return openapi::parse(&value);
        }
    }
    let items = obj
        .get("item")
        .and_then(Value::as_array)
        .ok_or_else(|| "not a Postman Collection v2.1 JSON: missing items".to_string())?;

    let mut warnings: Vec<String> = Vec::new();
    if let Some(schema) = obj
        .get("info")
        .and_then(|i| i.get("schema"))
        .and_then(Value::as_str)
        && !schema.contains("v2.1")
    {
        warnings
            .push("unsupported Postman schema version; imported only supported v2.1 fields".into());
    }
    let mut walker = PostmanWalker::default();
    walker.out.warnings = warnings;
    walker.saw_script = obj.contains_key("event");
    let root = if value["info"]["_rune_workspace"] == true {
        String::new()
    } else {
        walker.enter_folder(&value, "", true)?
    };
    walker.walk(items, &root)?;
    if walker.saw_script {
        walker
            .out
            .warnings
            .push("Postman scripts (events) were not imported".into());
    }
    walker.finish()
}

// -------------------------------------------------------------- export

/// Clone with credential literals replaced by explicit placeholders, then
/// run the model's own filter (placeholders are references, so they stay).
fn sanitize_for_export(r: &crate::Request) -> crate::Request {
    let mut c = r.clone();
    c.discard_inactive();
    redact_form(&mut c);
    match c.auth {
        crate::Auth::Bearer => {
            if !reference_whole(&c.auth_value) {
                c.auth_value = "{{api_token}}".into();
            }
        }
        crate::Auth::Basic => {
            if !reference_whole(&c.auth_value) {
                c.auth_value = "{{password}}".into();
            }
            if !reference_whole(&c.auth_key) {
                c.auth_key = "{{username}}".into();
            }
        }
        crate::Auth::Header => {
            if !reference_whole(&c.auth_value) {
                c.auth_value = "{{api_key}}".into();
            }
            if c.auth_key.trim().is_empty() {
                c.auth_key = "X-Api-Key".into();
            }
        }
        crate::Auth::Query => {
            if !reference_whole(&c.auth_value) {
                c.auth_value = "{{api_key}}".into();
            }
            if c.auth_key.trim().is_empty() {
                c.auth_key = "api_key".into();
            }
        }
        crate::Auth::None | crate::Auth::Inherit => {}
    }
    drop_duplicate_auth(&mut c);
    for row in c.headers.iter_mut() {
        if !crate::sensitive(&row.key) || row.value.trim().is_empty() {
            continue;
        }
        if row.key.trim().eq_ignore_ascii_case("authorization") {
            if reference_whole(&row.value) {
                continue;
            }
            let (scheme, rest) = first_word(&row.value);
            if scheme.eq_ignore_ascii_case("bearer") && !reference_whole(rest) {
                row.value = "Bearer {{api_token}}".into();
            } else if scheme.eq_ignore_ascii_case("basic") && !reference_whole(rest) {
                row.value = "Basic {{credentials}}".into();
            } else if !scheme.eq_ignore_ascii_case("bearer")
                && !scheme.eq_ignore_ascii_case("basic")
            {
                row.value = "{{credential}}".into();
            }
        } else if !reference_whole(&row.value) {
            row.value = "{{credential}}".into();
        }
    }
    for row in c.params.iter_mut() {
        if crate::sensitive(&row.key)
            && !row.value.trim().is_empty()
            && !reference_whole(&row.value)
        {
            row.value = "{{credential}}".into();
        }
    }
    c.omit_unsafe();
    let (stripped, _) = strip_url_userinfo(&c.url);
    c.url = stripped;
    c.sync_url();
    c
}

fn shell_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".into();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

// Match the desktop custom method editor. HTTP method tokens are case-sensitive.
fn method_token(raw: &str) -> Option<&str> {
    let method = raw.trim();
    (method.len() <= 64 && http_token(method)).then_some(method)
}

fn http_token(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_\x60|~".contains(&b))
}

// Shell quoting alone cannot prevent curl from treating a header as @file.
fn valid_header(name: &str, value: &str) -> bool {
    http_token(name) && !value.contains(['\r', '\n', '\0'])
}

pub fn curl(r: &crate::Request) -> String {
    if r.protocol.is_some() {
        return "# cURL export supports HTTP requests only.".into();
    }
    let c = sanitize_for_export(r);
    let method = method_token(&c.method).unwrap_or("GET");
    if c.headers
        .iter()
        .any(|h| h.enabled && !valid_header(&h.key, &h.value))
        || (c.auth == crate::Auth::Header && !valid_header(&c.auth_key, &c.auth_value))
        || c.auth_value.contains(['\r', '\n', '\0'])
    {
        return "# Cannot export cURL. Check header names and values.".into();
    }
    // Limit copied commands to HTTP(S) and keep template braces literal.
    let mut parts = vec![
        "curl".to_owned(),
        "--globoff".into(),
        "--proto".into(),
        "'=http,https'".into(),
    ];
    if method != "GET" || c.body_kind != crate::Body::None {
        parts.push("-X".into());
        parts.push(shell_quote(method));
    }

    let mut url = c.url.clone();
    if c.auth == crate::Auth::Query {
        url = append_query(&url, &encode_pair(&c.auth_key, &c.auth_value));
    }
    parts.push("--url".into());
    parts.push(shell_quote(&url));

    for row in c.headers.iter().filter(|h| h.enabled) {
        if c.auth != crate::Auth::None && row.key.trim().eq_ignore_ascii_case("authorization") {
            continue;
        }
        parts.push("-H".into());
        parts.push(shell_quote(&format!("{}: {}", row.key, row.value)));
    }

    match c.auth {
        crate::Auth::Bearer => {
            parts.push("-H".into());
            parts.push(shell_quote(&format!(
                "Authorization: Bearer {}",
                c.auth_value
            )));
        }
        crate::Auth::Basic => {
            parts.push("-u".into());
            parts.push(shell_quote(&format!("{}:{}", c.auth_key, c.auth_value)));
        }
        crate::Auth::Header => {
            parts.push("-H".into());
            parts.push(shell_quote(&format!("{}: {}", c.auth_key, c.auth_value)));
        }
        _ => {}
    }

    let has_ct = c
        .headers
        .iter()
        .filter(|h| h.enabled)
        .any(|h| h.key.trim().eq_ignore_ascii_case("content-type"));
    if c.body_kind == crate::Body::Binary || c.parts.iter().any(|p| p.enabled && p.file) {
        return "# Cannot export local file uploads to cURL.".into();
    }
    if c.body_kind == crate::Body::Multipart {
        for field in c.parts.iter().filter(|p| p.enabled) {
            if field.name.contains(['=', '\r', '\n', '\0']) || field.value.contains('\0') {
                return "# Cannot export cURL. Check multipart names and values.".into();
            }
            parts.push("--form-string".into());
            parts.push(shell_quote(&format!("{}={}", field.name, field.value)));
        }
    } else if c.body_kind != crate::Body::None {
        if !has_ct {
            let ct = match c.body_kind {
                crate::Body::Json => "application/json",
                crate::Body::Form => "application/x-www-form-urlencoded",
                _ => "text/plain",
            };
            parts.push("-H".into());
            parts.push(shell_quote(&format!("Content-Type: {ct}")));
        }
        let body = if c.body_kind == crate::Body::Json {
            let Ok(text) = crate::json_body::strip_comments(&c.body) else {
                return "# Cannot export cURL. Close the JSON block comment.".into();
            };
            text
        } else {
            std::borrow::Cow::Borrowed(c.body.as_str())
        };
        parts.push("--data-raw".into());
        parts.push(shell_quote(&body));
    }
    parts.join(" ")
}

// Postman's SDK rebuilds the URL from structured fields, even when raw is present.
fn decompose_url(raw: &str) -> Map<String, Value> {
    let mut fields = Map::new();
    fields.insert("raw".into(), json!(raw));
    let base = if let Some(i) = crate::separator(raw, '#') {
        fields.insert("hash".into(), json!(&raw[i + 1..]));
        &raw[..i]
    } else {
        raw
    };
    let base = &base[..crate::separator(base, '?').unwrap_or(base.len())];
    let rest = match base.split_once("://") {
        Some((scheme, rest)) if !scheme.contains('/') => {
            fields.insert("protocol".into(), json!(scheme));
            rest
        }
        _ => base.strip_prefix("//").unwrap_or(base),
    };
    let authority = if let Some((authority, path)) = rest.split_once('/') {
        fields.insert("path".into(), json!(path.split('/').collect::<Vec<_>>()));
        authority
    } else {
        rest
    };
    let authority = authority.rsplit('@').next().unwrap();
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if !port.contains(']') && !port.is_empty() => {
            fields.insert("port".into(), json!(port));
            host
        }
        _ => authority,
    };
    if !host.is_empty() {
        let parts = if host.contains("{{") || host.starts_with('[') {
            vec![host]
        } else {
            host.split('.').collect()
        };
        fields.insert("host".into(), json!(parts));
    }
    fields
}

fn auth_json(scheme: crate::Auth, key: &str, value: &str) -> Option<Value> {
    match scheme {
        crate::Auth::None => Some(json!({"type":"noauth"})),
        crate::Auth::Inherit => None,
        crate::Auth::Bearer => Some(json!({
            "type": "bearer",
            "bearer": [{"key": "token", "value": value}]
        })),
        crate::Auth::Basic => Some(json!({
            "type": "basic",
            "basic": [
                {"key": "username", "value": key},
                {"key": "password", "value": value}
            ]
        })),
        crate::Auth::Header => Some(json!({
            "type": "apikey",
            "apikey": [
                {"key": "key", "value": key},
                {"key": "value", "value": value},
                {"key": "in", "value": "header"}
            ]
        })),
        crate::Auth::Query => Some(json!({
            "type": "apikey",
            "apikey": [
                {"key": "key", "value": key},
                {"key": "value", "value": value},
                {"key": "in", "value": "query"}
            ]
        })),
    }
}

fn postman_form(r: &crate::Request, headers: &mut Vec<Value>) -> Value {
    let encoded = r
        .parts
        .iter()
        .filter(|p| p.enabled)
        .map(|p| encode_pair(&p.name, &p.value))
        .collect::<Vec<_>>()
        .join("&");
    let rows: Vec<_> = if !r.parts.is_empty() && encoded == r.body {
        r.parts
            .iter()
            .map(|p| json!({"key": p.name,"value":p.value,"disabled":!p.enabled}))
            .collect()
    } else {
        let mut rows = Vec::new();
        for segment in crate::segments(&r.body).filter(|s| !s.is_empty()) {
            let (key, value) = crate::decode(segment);
            // Postman's structured fields cannot distinguish escaped literal
            // braces from live references. Preserve the original wire text.
            let (raw_key, raw_value) = query_columns(segment);
            if encoded_template(&key, raw_key) || encoded_template(&value, raw_value) {
                if content_type(&r.headers).is_none() {
                    headers.push(
                        json!({"key":"Content-Type","value":"application/x-www-form-urlencoded"}),
                    );
                }
                return json!({"mode":"raw","raw":r.body});
            }
            rows.push(json!({"key":key,"value":value}));
        }
        rows
    };
    json!({"mode":"urlencoded","urlencoded":rows})
}

fn postman_request_item(r: &crate::Request) -> Value {
    let mut header_arr: Vec<Value> = Vec::new();
    for row in &r.headers {
        if row.enabled
            && r.auth != crate::Auth::None
            && row.key.trim().eq_ignore_ascii_case("authorization")
        {
            continue;
        }
        let mut m = Map::new();
        m.insert("key".into(), Value::String(row.key.clone()));
        m.insert("value".into(), Value::String(row.value.clone()));
        if !row.description.is_empty() {
            m.insert("description".into(), Value::String(row.description.clone()));
        }
        if !row.enabled {
            m.insert("disabled".into(), Value::Bool(true));
        }
        header_arr.push(Value::Object(m));
    }

    // Postman injects the managed query credential from its auth block.
    let mut url_map = decompose_url(&r.url);
    let query_arr: Vec<Value> = r
        .params
        .iter()
        .map(|row| {
            let mut m = Map::new();
            // Preserve literal encoded braces across a second import.
            let (key, value) = query_columns(row.raw.as_deref().unwrap_or_default());
            let column = |text: &str, raw: &str| {
                if row.raw.is_some() && encoded_template(text, raw) {
                    json!(raw)
                } else {
                    json!(text)
                }
            };
            m.insert("key".into(), column(&row.key, key));
            m.insert("value".into(), column(&row.value, value));
            if !row.description.is_empty() {
                m.insert("description".into(), Value::String(row.description.clone()));
            }
            if !row.enabled {
                m.insert("disabled".into(), Value::Bool(true));
            }
            Value::Object(m)
        })
        .collect();
    url_map.insert("query".into(), Value::Array(query_arr));

    let mut req_map = Map::new();
    req_map.insert(
        "method".into(),
        Value::String(method_token(&r.method).unwrap_or("GET").into()),
    );
    req_map.insert("url".into(), Value::Object(url_map));

    if !r.description.is_empty() {
        req_map.insert("description".into(), Value::String(r.description.clone()));
    }
    let auth_json = auth_json(r.auth, &r.auth_key, &r.auth_value);
    if let Some(a) = auth_json {
        req_map.insert("auth".into(), a);
    }

    let body_json = match r.body_kind {
        crate::Body::Json => Some(json!({
            "mode": "raw",
            "raw": r.body,
            "options": {"raw": {"language": "json"}}
        })),
        crate::Body::Raw => Some(json!({"mode": "raw", "raw": r.body})),
        crate::Body::Form => Some(postman_form(r, &mut header_arr)),
        crate::Body::Multipart => {
            let fields:Vec<_> = r.parts.iter().map(|p| {
                    let mut field = if p.file {
                        json!({"key": p.name, "type":"file", "disabled": true, "src":null})
                    } else {
                        json!({"key": p.name, "type":"text", "disabled": !p.enabled, "value":p.value})
                    };
                    if !p.content_type.is_empty() {
                        field["contentType"] = json!(p.content_type);
                    }
                    field
                }).collect();
            Some(json!({"mode":"formdata","formdata":fields}))
        }
        crate::Body::Binary => Some(json!({"mode":"file","file":{"src":null}})),
        crate::Body::None => None,
    };
    req_map.insert("header".into(), Value::Array(header_arr));
    if let Some(b) = body_json {
        req_map.insert("body".into(), b);
    }

    let name = if r.name.trim().is_empty() {
        "Untitled".to_string()
    } else {
        r.name.clone()
    };
    json!({"id": r.id,"name": name, "request": Value::Object(req_map)})
}

pub fn postman(requests: &[crate::Request]) -> String {
    let ws = crate::Workspace {
        folders: Vec::new(),
        requests: requests.to_vec(),
        ..Default::default()
    };
    postman_workspace(&ws, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Auth, Body, Request, Row};

    fn row(key: &str, value: &str, enabled: bool) -> Row {
        Row {
            key: key.into(),
            value: value.into(),
            description: String::new(),
            enabled,
            raw: None,
        }
    }

    #[test]
    fn curl_json_post_params_and_literal_bearer_stripped() {
        let input = "curl --request POST 'https://example.com/items?limit=10&q=a%20b' \
            --header 'Content-Type: application/json' \
            --header 'Authorization: Bearer SECRET_TOKEN_123' \
            --data-raw '{\"name\":\"Ada\"}'";
        let preview = parse(input).expect("curl parses");
        assert_eq!(preview.requests.len(), 1);
        let r = &preview.requests[0];
        assert_eq!(r.method, "POST");
        assert_eq!(r.body_kind, Body::Json);
        assert!(r.body.contains("Ada"));
        assert_eq!(r.params.len(), 2);
        assert_eq!(r.params[0].key, "limit");
        assert_eq!(r.params[1].value, "a b");
        assert!(r.headers.iter().any(|h| h.key == "Content-Type"));
        assert!(r.headers.iter().all(|h| h.key != "Authorization"));
        assert!(r.auth_value.is_empty(), "literal bearer must be stripped");
        let joined = preview.warnings.join("\n");
        assert!(
            !joined.contains("SECRET_TOKEN_123"),
            "secret leaked into warnings: {joined}"
        );
        assert!(joined.contains("Authorization"), "warnings: {joined}");
    }

    #[test]
    fn curl_rejects_files_and_substitutions() {
        assert!(parse("curl https://example.com -d @/etc/passwd").is_err());
        assert!(parse("curl https://example.com/$(whoami)").is_err());
        assert!(parse("curl https://example.com/`whoami`").is_err());
        assert!(parse("curl -K /tmp/cfg https://example.com").is_err());
        let joined = parse("curl https://example.com/$(whoami)").unwrap_err();
        assert!(!joined.contains("whoami"));
    }

    #[test]
    fn curl_infers_post_form_and_keeps_templated_basic() {
        let input = "curl -u '{{username}}:{{password}}' -d 'a=1&b=two' https://example.com/submit";
        let preview = parse(input).expect("parses");
        let r = &preview.requests[0];
        assert_eq!(r.method, "POST");
        assert_eq!(r.body_kind, Body::Form);
        assert_eq!(r.body, "a=1&b=two");
        assert_eq!(r.auth, Auth::Basic);
        assert_eq!(r.auth_key, "{{username}}");
        assert_eq!(r.auth_value, "{{password}}");
    }

    #[test]
    fn curl_data_raw_at_is_literal_and_get_appends_query() {
        let preview = parse("curl --data-raw '@hello' https://example.com/x").expect("parses");
        assert_eq!(preview.requests[0].body, "@hello");
        assert_eq!(preview.requests[0].body_kind, Body::Raw);

        let preview = parse("curl -G -d 'q=hi there' https://example.com/search").expect("parses");
        let r = &preview.requests[0];
        assert_eq!(r.method, "GET");
        assert_eq!(r.body_kind, Body::None);
        assert!(r.url.contains("q=hi"), "url: {}", r.url);
    }

    #[test]
    fn curl_url_userinfo_becomes_basic_and_is_stripped() {
        let preview = parse("curl https://user:pass@example.com/x").expect("parses");
        let r = &preview.requests[0];
        assert!(
            !r.url.contains("user:pass"),
            "url leaked userinfo: {}",
            r.url
        );
        assert!(r.auth_value.is_empty());
        let joined = preview.warnings.join("\n");
        assert!(!joined.contains("user:pass"));
        assert!(!joined.contains("pass@example"));
    }

    #[test]
    fn postman_folders_disabled_rows_and_bearer_template() {
        let input = r#"{
          "info": {"name": "Demo", "schema": "https://schema.postman.com/collection/json/v2.1.0/draft-07/collection.json"},
          "item": [{
            "name": "Accounts",
            "item": [{
              "name": "Users",
              "item": [{
                "name": "List users",
                "request": {
                  "method": "GET",
                  "header": [
                    {"key": "X-Trace", "value": "on"},
                    {"key": "X-Old", "value": "off", "disabled": true}
                  ],
                  "url": {
                    "raw": "https://{{base_url}}/users?limit=10&debug=false",
                    "protocol": "https",
                    "host": ["{{base_url}}"],
                    "path": ["users"],
                    "query": [
                      {"key": "limit", "value": "10"},
                      {"key": "debug", "value": "false", "disabled": true}
                    ]
                  },
                  "auth": {"type": "bearer", "bearer": [{"key": "token", "value": "{{api_token}}"}]}
                }
              }]
            }]
          }]
        }"#;
        let preview = parse(input).expect("postman parses");
        assert_eq!(preview.requests.len(), 1);
        let r = &preview.requests[0];
        assert_eq!(r.name, "List users");
        assert_eq!(r.folder, "Demo/Accounts/Users");
        assert_eq!(r.auth, Auth::Bearer);
        assert_eq!(r.auth_value, "{{api_token}}");
        let debug = r
            .params
            .iter()
            .find(|p| p.key == "debug")
            .expect("debug param kept");
        assert!(!debug.enabled);
        assert!(r.url.contains("limit=10"), "url: {}", r.url);
        assert!(
            !r.url.contains("debug="),
            "disabled param in url: {}",
            r.url
        );
        let old = r
            .headers
            .iter()
            .find(|h| h.key == "X-Old")
            .expect("disabled header kept");
        assert!(!old.enabled);
    }

    #[test]
    fn postman_literal_api_key_stripped_without_warning_leak() {
        let input = r#"{"info":{"name":"C"},"item":[{
          "name":"Ping",
          "request":{
            "method":"GET",
            "url":"https://example.com/ping",
            "auth":{"type":"apikey","apikey":[
              {"key":"key","value":"X-Api-Key"},
              {"key":"value","value":"SECRET_KEY_999"},
              {"key":"in","value":"header"}]}
          }}]}"#;
        let preview = parse(input).expect("parses");
        let r = &preview.requests[0];
        assert!(r.auth_value.is_empty(), "literal api key must be stripped");
        let joined = preview.warnings.join("\n");
        assert!(
            !joined.contains("SECRET_KEY_999"),
            "secret leaked: {joined}"
        );
        assert!(joined.contains("Authorization"), "warnings: {joined}");
    }

    #[test]
    fn postman_unsupported_auth_body_and_script_are_flagged_safely() {
        let input = r#"{"info":{"name":"C"},"item":[{
          "name":"Graph",
          "event":[{"listen":"test","script":{"code":["SECRET_SCRIPT_1"]}}],
          "request":{
            "method":"POST",
            "url":"https://example.com/graphql",
            "auth":{"type":"oauth2","oauth2":[{"key":"accessToken","value":"SECRET_OAUTH_2"}]},
            "body":{"mode":"graphql","graphql":{"query":"SECRET_QUERY_3"}}
          }}]}"#;
        let preview = parse(input).expect("parses");
        assert_eq!(preview.requests.len(), 1);
        assert!(preview.requests[0].body.is_empty());
        let joined = preview.warnings.join("\n").to_lowercase();
        assert!(joined.contains("unsupported auth"), "warnings: {joined}");
        assert!(joined.contains("graphql"), "warnings: {joined}");
        assert!(joined.contains("script"), "warnings: {joined}");
        let raw = preview.warnings.join("\n");
        assert!(!raw.contains("SECRET_SCRIPT_1"));
        assert!(!raw.contains("SECRET_OAUTH_2"));
        assert!(!raw.contains("SECRET_QUERY_3"));
    }

    #[test]
    fn postman_urlencoded_body_omits_disabled_fields() {
        let input = r#"{"info":{"name":"C"},"item":[{
          "name":"Form",
          "request":{
            "method":"POST",
            "url":"https://example.com/f",
            "body":{"mode":"urlencoded","urlencoded":[
              {"key":"a","value":"1"},
              {"key":"b","value":"2","disabled":true}]}
          }}]}"#;
        let preview = parse(input).expect("parses");
        let r = &preview.requests[0];
        assert_eq!(r.body_kind, Body::Form);
        assert_eq!(r.body, "a=1");
        assert!(preview.warnings.join("\n").contains("disabled"));
    }

    #[test]
    fn export_curl_replaces_literal_bearer_with_placeholder() {
        let mut r = Request {
            method: "POST".into(),
            ..Request::default()
        };
        r.set_url("https://example.com/x".into());
        r.body_kind = Body::Json;
        r.body = "{\"a\":1}".into();
        r.auth = Auth::Bearer;
        r.auth_value = "SECRET_TOKEN_123".into();
        let out = curl(&r);
        assert!(!out.contains("SECRET_TOKEN_123"), "export leaked: {out}");
        assert!(out.contains("{{api_token}}"), "export: {out}");
        assert!(out.contains("--data-raw"), "export: {out}");
        assert!(
            out.contains("Content-Type: application/json"),
            "export: {out}"
        );
        assert!(out.contains("-X 'POST'"), "export: {out}");
    }

    #[test]
    fn export_postman_sanitizes_literal_basic_password() {
        let mut r = Request {
            name: "Login".into(),
            method: "POST".into(),
            ..Request::default()
        };
        r.set_url("https://example.com/login".into());
        r.auth = Auth::Basic;
        r.auth_key = "alice".into();
        r.auth_value = "SECRET_PASS_9".into();
        let out = postman(&[r]);
        assert!(!out.contains("SECRET_PASS_9"), "export leaked: {out}");
        assert!(out.contains("{{password}}"), "export: {out}");
        let back = parse(&out).expect("reimport");
        assert_eq!(back.requests[0].auth, Auth::Basic);
        assert!(!out.contains("alice"));
        assert_eq!(back.requests[0].auth_key, "{{username}}");
        assert_eq!(back.requests[0].auth_value, "{{password}}");
    }

    #[test]
    fn postman_round_trip_preserves_supported_fields() {
        let mut r = Request {
            name: "List users".into(),
            folder: "Accounts/Users".into(),
            method: "POST".into(),
            ..Request::default()
        };
        r.set_url("https://example.com/users?limit=10".into());
        r.params.push(row("debug", "false", false));
        r.headers = vec![row("X-Trace", "on", true), row("X-Old", "off", false)];
        r.body_kind = Body::Json;
        r.body = "{\"a\":1}".into();
        r.auth = Auth::Bearer;
        r.auth_value = "{{api_token}}".into();
        r.sync_url();

        let out = postman(&[r]);
        let back = parse(&out).expect("round trip parses");
        assert_eq!(back.requests.len(), 1);
        let b = &back.requests[0];
        assert_eq!(b.name, "List users");
        assert_eq!(b.folder, "Accounts/Users");
        assert_eq!(b.method, "POST");
        assert_eq!(b.auth, Auth::Bearer);
        assert_eq!(b.auth_value, "{{api_token}}");
        assert_eq!(b.body_kind, Body::Json);
        assert_eq!(b.body, "{\"a\":1}");
        assert!(b.params.iter().any(|p| p.key == "debug" && !p.enabled));
        assert!(b.params.iter().any(|p| p.key == "limit" && p.enabled));
        assert!(b.headers.iter().any(|h| h.key == "X-Old" && !h.enabled));
        assert!(b.url.contains("limit=10"), "url: {}", b.url);
        assert!(!b.url.contains("debug="), "url: {}", b.url);
    }

    #[test]
    fn postman_retains_json_comments_while_curl_sends_only_active_members() {
        let mut request = Request {
            method: "POST".into(),
            body_kind: Body::Json,
            body: "{\n  \"keep\": \"{{name}}\",\n  // \"skip\": \"{{other}}\"\n}".into(),
            ..Default::default()
        };
        request.set_url("https://example.test/items".into());
        let collection = postman(std::slice::from_ref(&request));
        let imported = parse(&collection).unwrap();
        assert_eq!(imported.requests[0].body_kind, Body::Json);
        assert_eq!(imported.requests[0].body, request.body);
        let command = curl(&request);
        assert!(!command.contains("skip"));
        let body = &parse(&command).unwrap().requests[0].body;
        assert_eq!(
            serde_json::from_str::<Value>(body).unwrap(),
            json!({"keep": "{{name}}"})
        );
        request.body.push_str(" /* unclosed");
        assert!(curl(&request).starts_with("# Cannot export cURL"));
    }

    #[test]
    fn curl_round_trip_via_export() {
        let preview = parse("curl -X POST 'https://example.com/items?limit=10' -H 'Content-Type: application/json' -H 'Authorization: Bearer {{api_token}}' --data-raw '{\"a\":1}'")
            .expect("parses");
        let exported = curl(&preview.requests[0]);
        assert!(exported.contains("{{api_token}}"), "export: {exported}");
        let back = parse(&exported).expect("reparses");
        let b = &back.requests[0];
        assert_eq!(b.method, "POST");
        assert_eq!(b.auth, Auth::Bearer);
        assert_eq!(b.auth_value, "{{api_token}}");
        assert_eq!(b.body, "{\"a\":1}");
        assert_eq!(b.body_kind, Body::Json);
        assert!(b.params.iter().any(|p| p.key == "limit" && p.value == "10"));
    }

    #[test]
    fn basic_username_token_never_survives_import_or_export() {
        let r = Request {
            url: "https://example.test".into(),
            auth: Auth::Basic,
            auth_key: "SAMPLE_PRIVATE_VALUE".into(),
            ..Request::default()
        };
        let c = curl(&r);
        let p = postman(std::slice::from_ref(&r));
        for export in [&c, &p] {
            assert!(!export.contains("SAMPLE_PRIVATE_VALUE"));
            assert!(export.contains("{{username}}"));
            let back = parse(export).unwrap();
            assert_eq!(back.requests[0].auth_key, "{{username}}");
        }
        for input in [
            "curl -u 'SAMPLE_PRIVATE_VALUE:' https://example.test",
            r#"{"item":[{"name":"Basic","request":{"url":"https://example.test","auth":{"type":"basic","basic":[{"key":"username","value":"SAMPLE_PRIVATE_VALUE"}]}}}]}"#,
        ] {
            let preview = parse(input).unwrap();
            assert!(preview.requests[0].auth_key.is_empty());
            assert!(!preview.warnings.is_empty());
            assert!(!preview.warnings.join(" ").contains("SAMPLE_PRIVATE_VALUE"));
        }
    }

    #[test]
    fn none_and_disabled_bodies_are_not_transferred() {
        let r = Request {
            url: "https://example.test".into(),
            body: "DISABLED_DRAFT".into(),
            ..Request::default()
        };
        let c = curl(&r);
        let p = postman(std::slice::from_ref(&r));
        assert!(!c.contains("--data"));
        assert!(!p.contains("DISABLED_DRAFT"));
        assert!(!c.contains("DISABLED_DRAFT"));
        assert_eq!(r.body, "DISABLED_DRAFT");
        let body=parse(r#"{"item":[{"name":"Hidden","request":{"url":"https://example.test","body":{"mode":"raw","raw":"DISABLED_DRAFT","disabled":true}}}]}"#).unwrap();
        assert_eq!(body.requests[0].body_kind, Body::None);
        assert!(body.requests[0].body.is_empty());
    }

    #[test]
    fn curl_keeps_arguments_literal_and_rejects_header_files() {
        let mut r = Request {
            url: "--not-an-option".into(),
            body_kind: Body::Form,
            body: "@literal's text".into(),
            ..Request::default()
        };
        let c = curl(&r);
        let tokens = shell_words::split(&c).unwrap();
        assert!(tokens.windows(2).any(|w| w == ["--url", "--not-an-option"]));
        assert!(
            tokens
                .windows(2)
                .any(|w| w == ["--data-raw", "@literal's text"])
        );
        let parsed = parse(&c).unwrap();
        assert_eq!(parsed.requests[0].body_kind, Body::Form);
        assert_eq!(parsed.requests[0].body, r.body);
        assert!(parse("curl -H '@file' https://example.test").is_err());
        r.headers.push(row("@file", "ignored", true));
        assert!(curl(&r).starts_with('#'));
        r.headers.clear();
        r.auth = Auth::Header;
        r.auth_key = "@file".into();
        assert!(curl(&r).starts_with('#'));
    }

    #[test]
    fn query_auth_appears_once_and_never_in_postman_url() {
        let mut r = Request {
            folder: String::new(),
            auth: Auth::Query,
            auth_key: "private".into(),
            auth_value: "{{api_key}}".into(),
            ..Request::default()
        };
        r.set_url("https://example.test/search?q=a&private=DUPLICATE_LITERAL".into());
        let c = curl(&r);
        assert_eq!(c.matches("private=").count(), 1);
        assert!(!c.contains("DUPLICATE_LITERAL"));
        let p = postman(&[r]);
        assert!(!p.contains("DUPLICATE_LITERAL"));
        let mut json: Value = serde_json::from_str(&p).unwrap();
        let req = &mut json["item"][0]["request"];
        assert_eq!(req["url"]["raw"], "https://example.test/search?q=a");
        assert_eq!(req["url"]["query"].as_array().unwrap().len(), 1);
        req["url"]["query"]
            .as_array_mut()
            .unwrap()
            .push(json!({"key":"private","value":"DUPLICATE_LITERAL"}));
        let parsed = parse(&json.to_string()).unwrap();
        let back = &parsed.requests[0];
        assert_eq!(back.auth, Auth::Query);
        assert_eq!(back.auth_value, "{{api_key}}");
        assert_eq!(back.params.len(), 1);
        assert!(!back.url.contains("private="));
        assert!(!parsed.warnings.join(" ").contains("DUPLICATE_LITERAL"));
    }
}
