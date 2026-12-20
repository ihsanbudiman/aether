//! Explicit, local response saves. Snapshots never enter the workspace database,
//! request history or collection exports unless included explicitly. The library reads one metadata line
//! per example, loading the captured bytes only when an example is opened.
use crate::{
    State as App,
    dialogs::{frame, named_field, primary, secondary},
    fields,
    state::Dialog,
    ui::*,
};
use rune::Tx;
use rune_kit::{Menu, MenuItem, Placement};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
};
use transport::{MAX_PREVIEW_BYTES, Response};

mod compare;
mod library;
use library::{Purpose, scan};
pub use library::{delete_finished, delete_queued, poll, prepare_export, reindex};

const EXT: &str = "rune-example";
const LIMIT: usize = 1024 * 1024;
const MENU: &str = "response-save";
const WARNING_TEXT: &str =
    "Saved responses may include cookies, tokens or personal data. Files are unencrypted.";

#[derive(Default, PartialEq)]
enum Page {
    #[default]
    Library,
    File,
    Example,
    Detail,
    Compare,
    Delete,
    DeleteFromTree,
    Rename,
    Edit,
}

#[derive(Default)]
pub struct State {
    page: Page,
    value: String,
    include_headers: bool,
    capture: Capture,
    entries: Vec<Entry>,
    first: usize,
    scan: Option<library::Scan>,
    opening: Option<library::Opening>,
    library_error: Option<&'static str>,
    pending_deletes: HashSet<PathBuf>,
    export: library::Export,
    headers: bool,
    offset: usize,
}

#[derive(Default)]
struct Capture {
    name: String,
    source: String,
    // Stable saved-request id when known. Empty for legacy v1 files and
    // captures that were not taken from a request tab.
    request_id: String,
    status: String,
    headers: String,
    body: Vec<u8>,
    ext: String,
    binary: bool,
    truncated: bool,
    file: Option<PathBuf>,
}

#[derive(Clone)]
pub(crate) struct Entry {
    pub(crate) path: PathBuf,
    pub(crate) name: String,
    source: String,
    pub(crate) status: String,
    request_id: String,
}

/// Saved examples grouped by their linked request id, shown under each
/// request in the sidebar tree. Rebuilt from metadata lines only.
pub type Index = BTreeMap<String, Vec<Entry>>;

fn linked_index(entries: impl Iterator<Item = Entry>) -> Index {
    let mut index = Index::new();
    for entry in entries.filter(|e| !e.request_id.is_empty()) {
        index
            .entry(entry.request_id.clone())
            .or_default()
            .push(entry);
    }
    index
}

pub fn ask_delete_example(s: &mut App, path: &Path, name: &str) {
    s.show(Dialog::Responses);
    s.responses.capture.name = name.to_owned();
    s.responses.capture.file = Some(path.to_owned());
    s.responses.page = Page::DeleteFromTree;
}

/// Opens one saved example straight from the sidebar tree.
pub fn open_example(s: &mut App, path: &Path) {
    s.show(Dialog::Responses);
    library::open(s, path.to_owned());
}

impl Capture {
    fn new(r: &Response, source: String, request_id: String) -> Self {
        let status = format!("{} {}", r.status, r.reason).trim_end().to_owned();
        let mut headers = format!("{} {status}\r\n", r.protocol);
        let mut mime = "";
        for (key, val) in &r.headers {
            headers.push_str(&format!("{key}: {val}\r\n"));
            if key.eq_ignore_ascii_case("content-type") {
                mime = val.split(';').next().unwrap_or_default().trim();
            }
        }
        headers.push_str("\r\n");
        let ext = match mime {
            "application/json" => "json",
            v if v.ends_with("+json") => "json",
            "text/html" => "html",
            "text/csv" => "csv",
            "text/xml" | "application/xml" => "xml",
            "image/png" => "png",
            "image/jpeg" => "jpg",
            "application/pdf" => "pdf",
            "application/zip" => "zip",
            _ if r.binary => "bin",
            _ => "txt",
        };
        Self {
            name: format!("{source} · {status}"),
            source,
            request_id,
            status,
            headers,
            body: r.body_bytes().to_vec(),
            ext: ext.into(),
            binary: r.binary,
            truncated: r.truncated,
            file: None,
        }
    }

    fn write(&self, file: &mut File, include_headers: bool) -> io::Result<()> {
        if include_headers {
            file.write_all(self.headers.as_bytes())?;
        }
        file.write_all(&self.body)
    }

    fn filename(&self, include_headers: bool) -> String {
        let root = std::env::home_dir().unwrap_or_default();
        let downloads = root.join("Downloads");
        let dir = if downloads.is_dir() { downloads } else { root };
        let ext = if include_headers { "http" } else { &self.ext };
        let suffix = if self.truncated { ".partial" } else { "" };
        for i in 0..100 {
            let name = if i == 0 {
                "response".to_owned()
            } else {
                format!("response-{i}")
            };
            let path = dir.join(format!("{name}.{ext}{suffix}"));
            if !path.exists() {
                return path.to_string_lossy().into_owned();
            }
        }
        dir.join(format!("response-{}.{ext}{suffix}", model::id()))
            .to_string_lossy()
            .into_owned()
    }
}

// A single private file per example. Metadata is bounded and versioned.
// A random ID, never the user-provided name, determines the path.
// v1: [1, name, source, status, ext, binary, truncated, head, len]
// v2: v1 fields with version 2 plus an optional trailing request_id
//     (empty when the capture has no linked saved request). v1 files
//     remain readable and report an empty request_id.
type Meta = (
    u8,
    String,
    String,
    String,
    String,
    bool,
    bool,
    usize,
    usize,
    String,
);

fn invalid_data() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn invalid_input() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}

fn valid_request_id(id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= 256
        && !id.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn read_meta(reader: &mut impl BufRead) -> io::Result<Meta> {
    let mut bytes = Vec::new();
    reader
        .take(LIMIT as u64 + 1)
        .read_until(b'\n', &mut bytes)?;
    if bytes.len() > LIMIT || bytes.last() != Some(&b'\n') {
        return Err(invalid_data());
    }
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| invalid_data())?;
    let arr = value.as_array().ok_or_else(invalid_data)?;
    // v1 metadata has 9 fields, v2 appends request_id as the 10th.
    let version = match arr.len() {
        9 => 1u64,
        10 => 2u64,
        _ => return Err(invalid_data()),
    };
    if arr.first().and_then(Value::as_u64) != Some(version) {
        return Err(invalid_data());
    }
    let text = |i: usize| arr.get(i).and_then(Value::as_str).ok_or_else(invalid_data);
    let name = text(1)?.to_owned();
    let source = text(2)?.to_owned();
    let status = text(3)?.to_owned();
    let ext = text(4)?.to_owned();
    let binary = arr
        .get(5)
        .and_then(Value::as_bool)
        .ok_or_else(invalid_data)?;
    let truncated = arr
        .get(6)
        .and_then(Value::as_bool)
        .ok_or_else(invalid_data)?;
    let bounded = |i: usize, max: usize| -> io::Result<usize> {
        let n = arr
            .get(i)
            .and_then(Value::as_u64)
            .ok_or_else(invalid_data)?;
        let n = usize::try_from(n).map_err(|_| invalid_data())?;
        (n <= max).then_some(n).ok_or_else(invalid_data)
    };
    let head_len = bounded(7, LIMIT)?;
    let len = bounded(8, MAX_PREVIEW_BYTES)?;
    if !matches!(
        ext.as_str(),
        "json" | "html" | "csv" | "xml" | "png" | "jpg" | "pdf" | "zip" | "bin" | "txt"
    ) {
        return Err(invalid_data());
    }
    let request_id = if arr.len() == 10 {
        let id = text(9)?;
        if !id.is_empty() && !valid_request_id(id) {
            return Err(invalid_data());
        }
        id.to_owned()
    } else {
        String::new()
    };
    Ok((
        version as u8,
        name,
        source,
        status,
        ext,
        binary,
        truncated,
        head_len,
        len,
        request_id,
    ))
}

fn read_capture(path: &Path) -> io::Result<Capture> {
    let mut reader = BufReader::new(File::open(path)?);
    let (_, name, source, status, ext, binary, truncated, head_len, len, request_id) =
        read_meta(&mut reader)?;
    let mut head = vec![0; head_len];
    reader.read_exact(&mut head)?;
    let headers = String::from_utf8(head).map_err(|_| io::ErrorKind::InvalidData)?;
    let mut body = vec![0; len];
    reader.read_exact(&mut body)?;
    if !reader.fill_buf()?.is_empty() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Capture {
        name,
        source,
        request_id,
        status,
        ext,
        binary,
        truncated,
        headers,
        body,
        file: Some(path.into()),
    })
}

fn write_new(path: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    let mut file = crate::transfer::create_export(path)?;
    let result = write(&mut file).and_then(|()| file.sync_all());
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}

fn save_example(dir: &Path, name: &str, cap: &Capture) -> io::Result<PathBuf> {
    let mut dirs = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dirs.mode(0o700);
    }
    dirs.recursive(true).create(dir)?;
    if !cap.request_id.is_empty() && !valid_request_id(&cap.request_id) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let path = dir.join(format!("{}.{EXT}", model::id()));
    let mut meta = serde_json::to_vec(&(
        2,
        name,
        &cap.source,
        &cap.status,
        &cap.ext,
        cap.binary,
        cap.truncated,
        cap.headers.len(),
        cap.body.len(),
        &cap.request_id,
    ))?;
    meta.push(b'\n');
    if meta.len() > LIMIT || cap.headers.len() > LIMIT || cap.body.len() > MAX_PREVIEW_BYTES {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    write_new(&path, |file| {
        file.write_all(&meta)?;
        cap.write(file, true)
    })?;
    Ok(path)
}

/// Worker only. Re-scan metadata after the tombstone commits; retries are idempotent.
pub(crate) fn purge_linked(root: &Path, ids: &[String]) -> io::Result<()> {
    let dir = root.join("examples");
    if dir.is_symlink() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let ids: HashSet<_> = ids.iter().collect();
    let (entries, skipped) = list(&dir)?;
    for entry in entries {
        if !entry.request_id.is_empty() && ids.contains(&entry.request_id) {
            fs::remove_file(entry.path)?;
        }
    }
    if skipped > 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

fn list(dir: &Path) -> io::Result<(Vec<Entry>, usize)> {
    list_until(dir, || false)
}

fn list_until(dir: &Path, cancelled: impl Fn() -> bool) -> io::Result<(Vec<Entry>, usize)> {
    let mut entries = Vec::new();
    let mut skipped = 0;
    if !dir.try_exists()? {
        return Ok((entries, skipped));
    }
    for file in fs::read_dir(dir)? {
        if cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let file = file?;
        let path = file.path();
        if !file.file_type()?.is_file() || path.extension().and_then(|v| v.to_str()) != Some(EXT) {
            continue;
        }
        let result = File::open(&path).and_then(|f| read_meta(&mut BufReader::new(f)));
        match result {
            Ok((_, name, source, status, _, _, _, _, _, request_id)) => entries.push(Entry {
                path,
                name,
                source,
                status,
                request_id,
            }),
            Err(_) => skipped += 1,
        }
    }
    entries.sort_by_cached_key(|e| e.name.to_lowercase());
    Ok((entries, skipped))
}

// ---------------------------------------------------------------------------
// Postman v2.1 example round trips.
//
// Examples are only linked to a collection export/import when their stored
// request_id matches a saved request in the workspace. Legacy v1 examples
// (no request_id) stay in the local library but never enter a collection.
// Exported response objects contain exactly name/status/code/body/header:
// sensitive headers, cookies and any embedded original request are omitted.
// Import reconstructs a local Capture from those fields only, re-validating
// every bound instead of trusting the incoming JSON.

const EXPLICIT_SENSITIVE_HEADERS: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "cookie",
    "cookie2",
    "set-cookie",
    "set-cookie2",
    "www-authenticate",
    "api-key",
    "apikey",
    "x-api-key",
    "x-apikey",
    "x-auth-token",
    "x-api-token",
    "auth-token",
    "x-cookie",
];

fn sensitive_header(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    EXPLICIT_SENSITIVE_HEADERS.contains(&lower.as_str()) || model::sensitive(name)
}

fn split_status(status: &str) -> Option<(u64, String)> {
    let t = status.trim();
    let (code_text, phrase) = match t.find(char::is_whitespace) {
        Some(i) => (&t[..i], t[i..].trim()),
        None => (t, ""),
    };
    let code: u64 = code_text.parse().ok()?;
    (100..=599)
        .contains(&code)
        .then(|| (code, phrase.to_owned()))
}

fn parse_header_block(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.is_empty() {
            break;
        }
        if index == 0 && line.starts_with("HTTP/") {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() || key.chars().any(|c| c.is_control() || c.is_whitespace()) {
            continue;
        }
        out.push((key.to_owned(), value.trim().to_owned()));
    }
    out
}

fn export_examples_in(
    dir: &Path,
    ws: &model::Workspace,
    root: Option<&str>,
    cancelled: &dyn Fn() -> bool,
    excluded: &HashSet<PathBuf>,
    included: &mut Vec<PathBuf>,
) -> io::Result<BTreeMap<String, Vec<Value>>> {
    let purged: HashSet<_> = ws.pending_purge.iter().map(String::as_str).collect();
    let saved: BTreeSet<&str> = ws
        .requests
        .iter()
        .filter(|r| {
            root.is_none_or(|path| {
                r.folder == path
                    || r.folder
                        .strip_prefix(path)
                        .is_some_and(|tail| tail.starts_with('/'))
            })
        })
        .map(|r| r.id.as_str())
        .filter(|id| !id.is_empty() && !purged.contains(id))
        .collect();
    let mut out: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let (entries, _) = list_until(dir, cancelled)?;
    for entry in entries {
        if cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if excluded.contains(&entry.path)
            || entry.request_id.is_empty()
            || !saved.contains(entry.request_id.as_str())
        {
            continue;
        }
        let Ok(cap) = read_capture(&entry.path) else {
            continue;
        };
        if cap.request_id != entry.request_id
            || cap.binary
            || cap.truncated
            || !saved.contains(cap.request_id.as_str())
        {
            continue;
        }
        let Ok(body) = std::str::from_utf8(&cap.body) else {
            continue;
        };
        let Some((code, phrase)) = split_status(&cap.status) else {
            continue;
        };
        let headers: Vec<Value> = parse_header_block(&cap.headers)
            .into_iter()
            .filter(|(key, _)| !sensitive_header(key))
            .map(|(key, value)| json!({ "key": key, "value": value }))
            .collect();
        let name = if cap.name.trim().is_empty() {
            cap.status.clone()
        } else {
            cap.name.clone()
        };
        included.push(entry.path);
        out.entry(entry.request_id).or_default().push(json!({
            "name": name,
            "status": phrase,
            "code": code,
            "body": body,
            "header": headers,
        }));
    }
    Ok(out)
}

fn has_control(s: &str) -> bool {
    s.chars().any(char::is_control)
}

fn valid_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= 100
        && name.chars().all(|c| {
            c.is_ascii_graphic()
                && !matches!(
                    c,
                    '(' | ')'
                        | '<'
                        | '>'
                        | '@'
                        | ','
                        | ';'
                        | ':'
                        | '\\'
                        | '"'
                        | '/'
                        | '['
                        | ']'
                        | '?'
                        | '='
                        | '{'
                        | '}'
                )
        })
}

fn valid_header_value(value: &str) -> bool {
    value.chars().count() <= 4096 && !value.chars().any(|c| c.is_control() && c != '\t')
}

fn truncate_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

fn capture_from_postman(request_id: &str, source_name: &str, value: &Value) -> Option<Capture> {
    let obj = value.as_object()?;
    let code = obj.get("code")?.as_i64()?;
    if !(100..=599).contains(&code) {
        return None;
    }
    let phrase = match obj.get("status") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => {
            let s = s.trim();
            if s.chars().count() > 80 || has_control(s) {
                return None;
            }
            s.to_owned()
        }
        Some(_) => return None,
    };
    let body = match obj.get("body") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return None,
    };
    if body.len() > MAX_PREVIEW_BYTES || body.contains('\0') {
        return None;
    }
    let mut headers: Vec<(String, String)> = Vec::new();
    let push_header = |key: &str, value: &str, headers: &mut Vec<(String, String)>| -> bool {
        let key = key.trim();
        if sensitive_header(key) {
            return true;
        }
        let value = value.trim();
        if !valid_header_name(key) || !valid_header_value(value) {
            return false;
        }
        headers.push((key.to_owned(), value.to_owned()));
        true
    };
    match obj.get("header") {
        None | Some(Value::Null) => {}
        Some(Value::Array(arr)) => {
            if arr.len() > 128 {
                return None;
            }
            for item in arr {
                match item {
                    Value::Object(h) => {
                        if h.get("disabled").and_then(Value::as_bool) == Some(true) {
                            continue;
                        }
                        let key = h
                            .get("key")
                            .or_else(|| h.get("name"))
                            .and_then(Value::as_str)?;
                        if sensitive_header(key) {
                            continue;
                        }
                        let raw = h.get("value")?;
                        let value = match raw {
                            Value::String(s) => s.clone(),
                            Value::Number(n) => n.to_string(),
                            Value::Bool(b) => b.to_string(),
                            _ => return None,
                        };
                        if !push_header(key, &value, &mut headers) {
                            return None;
                        }
                    }
                    Value::String(line) => {
                        let (key, value) = line.trim().split_once(':')?;
                        if !push_header(key, value, &mut headers) {
                            return None;
                        }
                    }
                    _ => return None,
                }
            }
        }
        Some(Value::String(block)) => {
            if block.lines().count() > 128 {
                return None;
            }
            for line in block.lines() {
                if line.trim().is_empty() {
                    continue;
                }
                let (key, value) = line.split_once(':')?;
                if !push_header(key, value, &mut headers) {
                    return None;
                }
            }
        }
        Some(_) => return None,
    }
    let fallback = if phrase.is_empty() {
        code.to_string()
    } else {
        format!("{code} {phrase}")
    };
    let name = match obj.get("name") {
        None | Some(Value::Null) => fallback,
        Some(Value::String(s)) => {
            let s = s.trim();
            if s.is_empty() {
                fallback
            } else if s.chars().count() > 160 || has_control(s) {
                return None;
            } else {
                s.to_owned()
            }
        }
        Some(_) => return None,
    };
    let status = if phrase.is_empty() {
        code.to_string()
    } else {
        format!("{code} {phrase}")
    };
    let mut block = format!("HTTP/1.1 {status}\r\n");
    for (key, value) in &headers {
        block.push_str(&format!("{key}: {value}\r\n"));
    }
    block.push_str("\r\n");
    if block.len() > LIMIT {
        return None;
    }
    let mime = headers
        .iter()
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| {
            v.split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase()
        })
        .unwrap_or_default();
    let ext = match mime.as_str() {
        "application/json" => "json",
        v if v.ends_with("+json") => "json",
        "text/html" => "html",
        "text/csv" => "csv",
        "text/xml" | "application/xml" => "xml",
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "application/pdf" => "pdf",
        "application/zip" => "zip",
        _ => "txt",
    };
    let source = truncate_chars(source_name.trim(), 160);
    Some(Capture {
        name,
        source: if source.is_empty() {
            "Imported request".into()
        } else {
            source
        },
        request_id: request_id.to_owned(),
        status,
        headers: block,
        body: body.into_bytes(),
        ext: ext.into(),
        binary: false,
        truncated: false,
        file: None,
    })
}

fn import_examples_in(
    dir: &Path,
    ws: &model::Workspace,
    examples: BTreeMap<String, Vec<Value>>,
) -> usize {
    if examples.is_empty() {
        return 0;
    }
    let names: BTreeMap<_, _> = ws
        .requests
        .iter()
        .map(|r| (r.id.as_str(), r.name.as_str()))
        .collect();
    let mut failed = 0usize;
    for (request_id, responses) in examples {
        let Some(&source) = names
            .get(request_id.as_str())
            .filter(|_| valid_request_id(&request_id))
        else {
            failed += responses.len();
            continue;
        };
        for response in &responses {
            let saved = match capture_from_postman(&request_id, source, response) {
                Some(cap) => save_example(dir, &cap.name, &cap).is_ok(),
                None => false,
            };
            if !saved {
                failed += 1;
            }
        }
    }
    failed
}

/// Imports Postman v2.1 response objects keyed by saved request id into the
/// local Examples library. Returns the number of examples that failed
/// validation or could not be saved (unknown/unlinked request ids fail every
/// example under that key). Cookies, original requests and sensitive
/// headers in the input are never stored.
pub fn import_examples(ws: &model::Workspace, examples: BTreeMap<String, Vec<Value>>) -> usize {
    let total: usize = examples.values().map(Vec::len).sum();
    let Ok(root) = crate::persistence::dir() else {
        return total;
    };
    import_examples_in(&root.join("examples"), ws, examples)
}

fn duplicate_name(existing: &HashSet<String>, name: &str) -> String {
    for n in 1.. {
        let suffix = if n == 1 {
            " copy".to_owned()
        } else {
            format!(" copy {n}")
        };
        let budget = 160usize.saturating_sub(suffix.chars().count());
        let candidate = format!("{}{}", truncate_chars(name.trim(), budget), suffix);
        if !existing.contains(&candidate) {
            return candidate;
        }
    }
    unreachable!()
}

fn duplicate_example(cap: &Capture, entries: &[Entry]) -> io::Result<PathBuf> {
    let path = cap.file.as_ref().ok_or_else(invalid_input)?;
    let dir = path.parent().ok_or_else(invalid_input)?;
    if !entries.iter().any(|entry| &entry.path == path) {
        return Err(io::ErrorKind::NotFound.into());
    }
    let existing = entries.iter().map(|e| e.name.clone()).collect();
    save_example(dir, &duplicate_name(&existing, &cap.name), cap)
}

fn update_text(path: &Path, body: &str) -> io::Result<Capture> {
    let mut cap = read_capture(path)?;
    if cap.binary || cap.truncated || body.len() > LIMIT || body.contains('\0') {
        return Err(invalid_input());
    }
    cap.body = body.as_bytes().to_vec();
    let mut lines = cap
        .headers
        .lines()
        .filter(|l| {
            !l.is_empty()
                && !l.split_once(':').is_some_and(|(k, _)| {
                    [
                        "content-length",
                        "content-encoding",
                        "transfer-encoding",
                        "content-md5",
                        "etag",
                        "digest",
                    ]
                    .iter()
                    .any(|name| k.eq_ignore_ascii_case(name))
                })
        })
        .collect::<Vec<_>>()
        .join("\r\n");
    lines.push_str(&format!("\r\nContent-Length: {}\r\n\r\n", cap.body.len()));
    cap.headers = lines;
    let dir = path.parent().ok_or_else(invalid_input)?;
    let temporary = save_example(dir, &cap.name, &cap)?;
    if let Err(err) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(temporary);
        return Err(err);
    }
    Ok(cap)
}

fn rename_example(path: &Path, new_name: &str) -> io::Result<PathBuf> {
    let name = new_name.trim();
    if name.is_empty() || name.chars().count() > 160 || has_control(name) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut cap = read_capture(path)?;
    let dir = path.parent().ok_or_else(invalid_input)?;
    cap.name = name.to_owned();
    let new_path = save_example(dir, name, &cap)?;
    if fs::remove_file(path).is_err() {
        let _ = fs::remove_file(&new_path);
        return Err(io::ErrorKind::Other.into());
    }
    Ok(new_path)
}

fn forget_path(s: &mut App, path: &Path) {
    s.responses.entries_removed(path);
    s.examples.retain(|_, entries| {
        entries.retain(|entry| entry.path != path);
        !entries.is_empty()
    });
}

fn refresh_after_save(s: &mut App, path: &Path, success: &str) {
    // The current page no longer represents the names and order on disk.
    s.responses.entries.clear();
    if let Some(dir) = path.parent() {
        scan(s, dir.to_owned(), Purpose::Index);
    }
    s.notify(success);
}

const DIRECTORY_ERROR: &str = "Could not read the examples directory.";
const READ_ONLY: &str = "This workspace is read-only. Open it for writing to change examples.";

fn duplicate_current(s: &mut App) {
    if !s.owns_workspace() {
        return s.notify(READ_ONLY);
    }
    if let Some(path) = &s.responses.capture.file
        && let Some(dir) = path.parent()
    {
        scan(s, dir.to_owned(), Purpose::Duplicate(path.clone()));
    }
}

fn open_linked_request(s: &mut App) {
    let id = s.responses.capture.request_id.clone();
    s.dismiss();
    if !id.is_empty() {
        s.open(&id);
    }
}

#[cfg(any(test, not(target_os = "macos")))]
fn parse_picker_output(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    let text = text.trim_end_matches(['\r', '\n']);
    if text.is_empty() || text.contains(['\n', '\r', '\0']) {
        return None;
    }
    let path = Path::new(text);
    (path.is_absolute() && path.file_name().is_some()).then(|| text.to_owned())
}

#[cfg(target_os = "macos")]
fn pick_save_path(current: &str) -> io::Result<Option<String>> {
    let name = Path::new(current)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("response");
    crate::transfer::choose_path(Some(name))
        .map(|path| path.map(|p| p.to_string_lossy().into_owned()))
        .map_err(io::Error::other)
}

#[cfg(not(target_os = "macos"))]
/// Native save picker via zenity, invoked directly (never through a shell).
/// Ok(None) means the user cancelled; Ok(Some(path)) is an absolute path the
/// existing create-new write will still refuse to overwrite with. A spawn
/// error lets the Save dialog fall back to typing the path manually.
fn pick_save_path(current: &str) -> io::Result<Option<String>> {
    let mut args: Vec<String> = vec![
        "--file-selection".into(),
        "--save".into(),
        "--modal".into(),
        "--title=Save response".into(),
    ];
    let current_path = Path::new(current);
    if current_path.is_absolute() && current_path.file_name().is_some() {
        args.push(format!("--filename={current}"));
    }
    let output = std::process::Command::new("zenity").args(&args).output()?;
    if !output.status.success() {
        return Ok(None);
    }
    Ok(parse_picker_output(&output.stdout))
}

fn pick_file(s: &mut App) {
    match pick_save_path(&s.responses.value) {
        Ok(Some(path)) => s.responses.value = path,
        Ok(None) => {}
        Err(_) => s.notify("File picker unavailable. Type a path manually."),
    }
}

pub fn reset(state: &mut State) {
    // Closing a dialog cancels its actions, but the sidebar still needs its index.
    let mut scan = state.scan.take();
    if let Some(work) = &mut scan {
        work.purpose = Purpose::Index;
    }
    *state = State {
        pending_deletes: std::mem::take(&mut state.pending_deletes),
        scan,
        ..State::default()
    };
}

pub fn browse(s: &mut App) {
    s.show(Dialog::Responses);
    match crate::persistence::dir() {
        Ok(root) => scan(s, root.join("examples"), Purpose::Browse),
        Err(_) => s.responses.library_error = Some(DIRECTORY_ERROR),
    }
}

fn back_to_library(s: &mut App) {
    let state = &mut s.responses;
    if let Some(work) = &mut state.scan
        && matches!(work.purpose, Purpose::Duplicate(_))
    {
        work.purpose = Purpose::Index;
    }
    if state.entries.is_empty() {
        let first = state.first;
        browse(s);
        s.responses.first = first;
    } else {
        state.capture = Capture::default();
        state.value.clear();
        state.page = Page::Library;
        s.fields.clear();
    }
}

fn start(s: &mut App, page: Page) {
    if page == Page::Example && !s.owns_workspace() {
        return s.notify(READ_ONLY);
    }
    let tab = s.tab();
    let Some(response) = &tab.response else {
        return;
    };
    if page == Page::Example && response.body_bytes().len() > MAX_PREVIEW_BYTES {
        return s.notify("Examples have a 10 MiB limit. Use Save to file for the full response.");
    }
    let capture = Capture::new(
        response,
        crate::state::display_name(&tab.request),
        tab.request.id.clone(),
    );
    s.show(Dialog::Responses);
    s.responses.capture = capture;
    if page == Page::File {
        export(s);
    } else {
        s.responses.page = page;
        s.responses.value = s.responses.capture.name.clone();
    }
}

fn export(s: &mut App) {
    let state = &mut s.responses;
    state.page = Page::File;
    state.include_headers = state.capture.body.is_empty();
    state.value = state.capture.filename(state.include_headers);
}

pub fn confirm(s: &mut App) {
    let state = &s.responses;
    if matches!(
        state.page,
        Page::Edit | Page::Rename | Page::Example | Page::Delete | Page::DeleteFromTree
    ) && !s.owns_workspace()
    {
        return s.notify(READ_ONLY);
    }
    let value = state.value.trim().to_owned();
    let linked = (state.page == Page::Example).then(|| state.capture.request_id.clone());
    let result = match state.page {
        Page::Library | Page::Detail | Page::Compare => return,
        Page::Edit => {
            let Some(path) = state.capture.file.as_deref() else {
                return;
            };
            match update_text(path, &state.value) {
                Ok(cap) => {
                    s.responses.capture = cap;
                    s.responses.offset = 0;
                    s.responses.page = Page::Detail;
                    s.fields.clear();
                    s.record_example("Edited");
                    s.notify("Example body updated.");
                }
                Err(_) => s.notify("Could not update this example. Use text up to 1 MiB."),
            }
            return;
        }
        Page::File => {
            let path = Path::new(&value);
            if !path.is_absolute() || path.file_name().is_none() {
                return s.notify("Enter an absolute file path, including the filename.");
            }
            write_new(path, |file| {
                state.capture.write(file, state.include_headers)
            })
            .map(|_| "Response saved to file.")
        }
        Page::Rename => {
            if value.is_empty() || value.chars().count() > 160 || value.contains(char::is_control) {
                return s.notify("Enter an example name between 1 and 160 characters.");
            }
            let Some(path) = state.capture.file.clone() else {
                return;
            };
            match rename_example(&path, &value) {
                Ok(new_path) => {
                    s.responses.capture.name = value;
                    s.responses.capture.file = Some(new_path.clone());
                    s.responses.page = Page::Detail;
                    forget_path(s, &path);
                    s.record_example("Edited");
                    refresh_after_save(s, &new_path, "Example renamed.");
                }
                Err(_) => s.notify("Could not rename this example."),
            }
            return;
        }
        Page::Example => {
            if value.is_empty() || value.chars().count() > 160 || value.contains(char::is_control) {
                return s.notify("Enter an example name between 1 and 160 characters.");
            }
            let Ok(root) = crate::persistence::dir() else {
                return s.notify("Workspace directory unavailable.");
            };
            save_example(&root.join("examples"), &value, &state.capture)
                .map(|_| "Response saved in Examples.")
        }
        Page::DeleteFromTree => {
            if let Some(path) = &state.capture.file {
                s.delete_sidebar_example(path.clone());
            }
            return;
        }
        Page::Delete => {
            let Some(path) = &state.capture.file else {
                return;
            };
            if fs::remove_file(path).is_err() {
                return s.notify("Could not delete this example.");
            }
            let path = path.clone();
            s.responses.capture.file = None;
            s.record_example("Deleted");
            forget_path(s, &path);
            back_to_library(s);
            return;
        }
    };
    match result {
        Ok(msg) => {
            if matches!(s.responses.page, Page::Example) {
                s.record_example("Created");
            }
            s.dismiss();
            if let Some(id) = linked.filter(|id| !id.is_empty()) {
                // Reveal the new example under its request, like a fresh save.
                reindex(s);
                s.examples_open.insert(id);
            }
            s.notify(msg)
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            s.notify("File exists. Choose a different filename.")
        }
        Err(e) => s.notify(&format!("Could not save response. {e}")),
    }
}

pub fn trigger(s: &App, overlays: &mut Vec<El>, compact: bool) -> El {
    let open = s.fields.menu == Some(MENU);
    let control = line(5.)
        .px(if compact { 4. } else { 7. })
        .h(24.)
        .radius(5.)
        .hover_fill(rgb(HOVER))
        .role("button")
        .label("Save response")
        .focusable(true)
        .press_on_return()
        .help("Save response as a file or example")
        .child(icon("save", 14., SOFT))
        .children((!compact).then(|| label("Save response", 12., INK)))
        .child(icon("down", 12., MUT))
        .on_press(move |s: &mut App, tx: &mut Tx| {
            tx.instant();
            s.fields.menu = (!open).then_some(MENU);
        });
    let item = |title: &str, action: fn(&mut App)| {
        MenuItem::new(title).on_select_tx(move |s: &mut App, tx| {
            tx.instant();
            s.fields.menu = None;
            action(s)
        })
    };
    Menu::new(MENU)
        .open(open)
        .trigger(control)
        .placement(Placement::BottomEnd)
        .min_width(178.)
        .gutter(3.)
        .padding(4.)
        .item(item("Save to file…", |s| start(s, Page::File)))
        .item(item("Save as example…", |s| start(s, Page::Example)))
        .separator()
        .item(item("Saved examples", browse))
        .separator()
        .item(item("Clear response", |s| {
            let t = s.tab_mut();
            t.response = None;
            t.media = None;
            t.viewer = Default::default();
            t.inspector = false;
            t.pane = crate::state::Pane::Split;
            t.find = false;
            t.search.clear();
            t.sent_as.clear();
        }))
        .on_close_tx(|s: &mut App, tx| {
            tx.instant();
            s.fields.menu = None;
        })
        .build(crate::ui::neutral_kit(), overlays)
}

pub fn panel(s: &App) -> El {
    let state = &s.responses;
    let cap = &state.capture;
    if state.opening.is_some() {
        return frame(
            "Saved example",
            480.,
            label("Opening example…", 13., MUT),
            None,
        );
    }
    if state
        .scan
        .as_ref()
        .is_some_and(|work| matches!(work.purpose, Purpose::Duplicate(_)))
    {
        return frame(
            "Duplicate example",
            480.,
            label("Checking example names…", 13., MUT),
            None,
        );
    }
    match state.page {
        Page::Library => library(s),
        Page::Detail => detail(s),
        Page::Compare => frame(
            "Saved example → current response",
            680.,
            col().gap(9.)
                .child(bold(&cap.name, 13., INK).truncate_middle())
                .child(col().h(280.).scroll_xy().child(code(&state.value, 42.))),
            Some(line(8.).child(secondary("Back", |s| {
                s.responses.value.clear();
                s.responses.page = Page::Detail;
            }))),
        ),
        Page::Edit=>frame("Edit example body",650.,col().gap(12.).child(bold(&cap.name,13.,SOFT).truncate()).child(
            col().h(245.).padding(9.).radius(6.).fill(rgb(WELL)).scroll(Default::default()).child(fields::multiline(s,"saved-body",&state.value,"Response body",|s,v|s.responses.value=v).autofocus()))
            .child(label("Editing updates Content-Length and removes stale encoding and validation headers.",12.,MUT).wrap_anywhere()),
            Some(line(8.).justify_end().child(secondary("Cancel",|s|s.responses.page=Page::Detail)).child(primary("Save changes",|s,_|confirm(s))))),
        Page::Delete | Page::DeleteFromTree => frame(
            "Delete example?",
            455.,
            col()
                .gap(6.)
                .child(bold(&cap.name, 13., INK).truncate_middle())
                .child(label(
                    "This permanently removes this saved response.",
                    13.,
                    MUT,
                )),
            Some(
                line(8.)
                    .justify_end()
                    .child(secondary("Cancel", |s| {
                        if s.responses.page == Page::DeleteFromTree {
                            s.dismiss();
                        } else {
                            s.responses.page = Page::Detail;
                        }
                    }).autofocus())
                    .child(primary("Delete", |s, _| confirm(s)).fill(rgb(WARNING))),
            ),
        ),
        Page::Rename => {
            let field = fields::input(s, "response-name", &state.value, "Example name", |s, v| {
                s.responses.value = v
            })
            .autofocus()
            .select_all_on_focus(true);
            let content = col()
                .gap(10.)
                .child(label(
                    &format!("{}  ·  {} bytes", cap.status, cap.body.len()),
                    13.,
                    SOFT,
                ))
                .child(named_field("Example name", field))
                .child(label(WARNING_TEXT, 12., MUT).wrap_anywhere());
            frame(
                "Rename example",
                544.,
                content,
                Some(
                    line(8.)
                        .justify_end()
                        .child(secondary("Cancel", |s| s.responses.page = Page::Detail).autofocus())
                        .child(primary("Rename", |s, _| confirm(s))),
                ),
            )
        }
        Page::File | Page::Example => {
            let file = state.page == Page::File;
            let field = fields::input(
                s,
                "response-name",
                &state.value,
                if file {
                    "/path/to/response"
                } else {
                    "Example name"
                },
                |s, v| s.responses.value = v,
            )
            .autofocus()
            .select_all_on_focus(true);
            let mut content = col()
                .gap(10.)
                .child(label(
                    &format!("{}  ·  {} bytes", cap.status, cap.body.len()),
                    13.,
                    SOFT,
                ))
                .child(named_field(
                    if file { "File path" } else { "Example name" },
                    field,
                ));
            if file {
                content = content.child(
                    line(8.)
                        .justify_end()
                        .child(secondary("Choose file…", pick_file)),
                );
            }
            if file {
                let check = state.include_headers;
                let mark = row()
                    .size(14., 14.)
                    .center()
                    .radius(4.)
                    .border(1., rgb(FIELD_EDGE))
                    .children(check.then(|| icon("check", 11., INK)));
                content = content.child(
                    line(8.)
                        .h(24.)
                        .role("checkbox")
                        .checked(check)
                        .focusable(true)
                        .press_on_return()
                        .label("Include status and headers")
                        .child(mark)
                        .child(label("Include status and headers", 13., INK))
                        .on_press(move |s: &mut App| {
                            let st = &mut s.responses;
                            if st.value == st.capture.filename(check) {
                                st.value = st.capture.filename(!check);
                            }
                            st.include_headers = !check;
                        }),
                );
            }
            if cap.truncated {
                content = content.child(label("Only the captured portion of the response will be saved.", 12., WARNING).wrap_anywhere());
            }
            if file && !state.include_headers && cap.body.is_empty() {
                content = content.child(label(
                    "The response body is empty. This will create a zero-byte file.",
                    12.,
                    WARNING,
                ));
            }
            content = content.child(label(WARNING_TEXT, 12., MUT).wrap_anywhere());
            frame(
                if file {
                    "Save response to file"
                } else {
                    "Save response as example"
                },
                544.,
                content,
                Some(
                    line(8.)
                        .justify_end()
                        .child(secondary("Cancel", App::dismiss))
                        .child(primary(
                            if cap.truncated {
                                "Save partial response"
                            } else {
                                "Save"
                            },
                            |s, _| confirm(s),
                        )),
                ),
            )
        }
    }
}

const PAGE_SIZE: usize = 50;

fn page_bounds(first: usize, count: usize) -> (usize, usize) {
    let start = first.min(count.saturating_sub(1)) / PAGE_SIZE * PAGE_SIZE;
    (start, start.saturating_add(PAGE_SIZE).min(count))
}

fn library(s: &App) -> El {
    let state = &s.responses;
    if let Some(message) = state.library_error {
        return frame(
            "Saved examples",
            660.,
            label(message, 13., MUT),
            Some(line(8.).child(secondary("Retry", browse))),
        );
    }
    if state
        .scan
        .as_ref()
        .is_some_and(|work| work.purpose == Purpose::Browse)
    {
        return frame(
            "Saved examples",
            660.,
            col()
                .h(290.)
                .center()
                .child(label("Loading examples…", 13., MUT)),
            None,
        );
    }
    let mut list = col()
        .h(290.)
        .key(format!("examples-list-{}", state.first))
        .scroll(Default::default());
    if state.entries.is_empty() {
        list = list
            .center()
            .child(bold("No saved examples", 14., INK))
            .child(label(
                "Choose Save response after sending a request.",
                13.,
                MUT,
            ));
    }
    let count = state.entries.len();
    let (first, end) = page_bounds(state.first, count);
    for entry in &state.entries[first..end] {
        let path = entry.path.clone();
        list = list.child(
            line(9.)
                .key(format!("example-{}", path.display()))
                .h(32.)
                .px(7.)
                .radius(5.)
                .role("button")
                .focusable(true)
                .press_on_return()
                .label(&entry.name)
                .hover_fill(rgb(HOVER))
                .child(icon("code", 15., MUT))
                .child(
                    bold(&entry.name, 13., INK)
                        .grow(1.)
                        .min_w(0.)
                        .truncate_middle(),
                )
                .child(label(&entry.source, 12., MUT).max_w(140.).truncate())
                .child(label(&entry.status, 12., SOFT).max_w(165.).truncate())
                .child(icon("next", 12., MUT))
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    tx.instant();
                    library::open(s, path.clone());
                }),
        );
    }
    let actions = (count > PAGE_SIZE).then(|| {
        line(8.)
            .child(label(&format!("{}–{end} of {count}", first + 1), 13., MUT))
            .child(spacer())
            .children(
                (first > 0)
                    .then(|| secondary("Previous", move |s| s.responses.first = first - PAGE_SIZE)),
            )
            .children((end < count).then(|| secondary("Next", move |s| s.responses.first = end)))
    });
    frame("Saved examples", 660., list, actions)
}

fn detail(s: &App) -> El {
    let state = &s.responses;
    let cap = &state.capture;
    let linked = !cap.request_id.is_empty()
        && (s.ws.requests.iter().any(|r| r.id == cap.request_id)
            || s.tabs.iter().any(|t| t.request.id == cap.request_id));
    let which = |title: &str, headers: bool| {
        tab(title, state.headers == headers, None)
            .role("button")
            .focusable(true)
            .press_on_return()
            .label(title)
            .on_press(move |s: &mut App| {
                s.responses.headers = headers;
                s.responses.offset = 0;
            })
    };
    let mut content = col()
        .gap(9.)
        .child(
            line(10.)
                .child(
                    bold(&cap.name, 13., INK)
                        .grow(1.)
                        .min_w(0.)
                        .truncate_middle(),
                )
                .child(label(&cap.status, 12., SOFT)),
        )
        .child(
            line(18.)
                .h(30.)
                .border_sides([0., 0., 1., 0.], rgb(EDGE))
                .child(which("Body", false))
                .child(which("Headers", true))
                .children(
                    (s.config().is_none() && !s.runner_view && s.tab().response.is_some()).then(
                        || {
                            secondary("Compare", compare::open)
                                .help("Compare with the response in the active request tab")
                        },
                    ),
                )
                .child(spacer())
                .children(
                    (s.owns_workspace()
                        && !state.headers
                        && !cap.binary
                        && !cap.truncated
                        && cap.body.len() <= LIMIT
                        && cap.file.is_some())
                    .then(|| {
                        secondary("Edit body", |s| {
                            if let Ok(text) = std::str::from_utf8(&s.responses.capture.body) {
                                s.responses.value = text.to_owned();
                                s.responses.page = Page::Edit;
                                s.fields.clear();
                            }
                        })
                    }),
                )
                .child(label(
                    &format!(
                        "{} bytes{}",
                        cap.body.len(),
                        if cap.truncated { " · Partial" } else { "" }
                    ),
                    12.,
                    MUT,
                )),
        );
    let mut area = col()
        .key(format!("saved-{}-{}", state.headers, state.offset))
        .h(218.)
        .scroll_xy();
    let mut actions = line(8.)
        .child(secondary("Back", back_to_library))
        .child(spacer());
    let text = if state.headers {
        Some(cap.headers.as_str())
    } else if cap.binary {
        None
    } else {
        std::str::from_utf8(&cap.body).ok()
    };
    if let Some(text) = text.filter(|t| !t.is_empty()) {
        let start = state.offset.min(text.len());
        let max = text.floor_char_boundary((start + 32 * 1024).min(text.len()));
        let end = text[start..max]
            .match_indices('\n')
            .nth(399)
            .map_or(max, |(n, _)| start + n + 1);
        area = area.child(code(&text[start..end], 42.));
        if start > 0 {
            actions = actions.child(secondary("First", |s| s.responses.offset = 0));
        }
        if end < text.len() {
            actions = actions.child(secondary("Next", move |s| s.responses.offset = end));
        }
    } else {
        area = area.center().child(label(
            if cap.body.is_empty() {
                "No response body"
            } else {
                "Save to file to inspect binary data."
            },
            13.,
            MUT,
        ));
    }
    content = content.child(area);
    if linked {
        actions = actions.child(secondary("Open request", open_linked_request));
    }
    if cap.file.is_some() && s.owns_workspace() {
        actions = actions
            .child(secondary("Duplicate", duplicate_current))
            .child(secondary("Rename…", |s| {
                s.responses.value = s.responses.capture.name.clone();
                s.responses.page = Page::Rename;
            }))
            .child(secondary("Delete", |s| s.responses.page = Page::Delete));
    }
    actions = actions.child(primary("Save to file", |s, _| export(s)));
    frame("Saved example", 680., content, Some(actions))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!("rune-responses-{}", model::id())))
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn binary_example_roundtrips_without_name_based_paths_or_overwrites() {
        let dir = Temp::new();
        let cap = Capture {
            source: "List files".into(),
            status: "200 OK".into(),
            headers: "HTTP/1.1 200 OK\r\nx-id: 1\r\nx-id: 2\r\n\r\n".into(),
            body: vec![255, 0, 10, 1],
            binary: true,
            truncated: true,
            ext: "bin".into(),
            ..Default::default()
        };
        let path = save_example(&dir.0, "../name", &cap).unwrap();
        assert_eq!(path.parent(), Some(dir.0.as_path()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
            assert_eq!(
                fs::metadata(&dir.0).unwrap().permissions().mode() & 0o077,
                0
            );
        }
        assert_ne!(save_example(&dir.0, "../name", &cap).unwrap(), path);
        let (entries, skipped) = list(&dir.0).unwrap();
        assert_eq!((entries.len(), skipped), (2, 0));
        let reopened = read_capture(&path).unwrap();
        assert_eq!(reopened.name, "../name");
        assert!(reopened.binary && reopened.truncated);
        assert_eq!(reopened.headers, cap.headers);
        assert_eq!(reopened.body, cap.body);
        let output = dir.0.join("download.bin");
        write_new(&output, |f| reopened.write(f, false)).unwrap();
        assert_eq!(
            write_new(&output, |f| reopened.write(f, true))
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(output).unwrap(), cap.body);
    }

    #[test]
    fn empty_redirect_saves_status_and_location_by_default() {
        let dir = Temp::new();
        let mut s = App::default();
        s.new_tab();
        s.tab_mut().response = Some(Response {
            status: 301,
            redirect: Some("https://example.test/".into()),
            reason: "Moved Permanently".into(),
            elapsed_ms: 1370,
            bytes: 0,
            headers: vec![("location".into(), "https://example.test/".into())],
            raw: String::new(),
            binary_body: None,
            pretty: None,
            truncated: false,
            binary: false,
            headers_ms: 0,
            hops: vec![],
            redirects: vec![],
            protocol: "HTTP/2.0".into(),
        });
        start(&mut s, Page::File);
        assert!(s.responses.include_headers);
        let path = save_example(&dir.0, "Location", &s.responses.capture).unwrap();
        let reopened = read_capture(&path).unwrap();
        assert!(reopened.body.is_empty());
        assert_eq!(
            reopened.headers,
            "HTTP/2.0 301 Moved Permanently\r\nlocation: https://example.test/\r\n\r\n"
        );
        let output = dir.0.join("redirect.http");
        s.responses.value = output.to_string_lossy().into_owned();
        confirm(&mut s);
        assert_eq!(fs::read_to_string(output).unwrap(), reopened.headers);
        assert_eq!(s.dialog, Dialog::None);
        assert_eq!(s.tab().response.as_ref().unwrap().status, 301);
    }

    #[test]
    fn corrupted_or_oversized_examples_are_not_opened() {
        let dir = Temp::new();
        fs::create_dir(&dir.0).unwrap();
        let path = dir.0.join("broken.rune-example");
        for data in [
            b"not json\n".as_slice(),
            br#"[1,"a","b","200","txt",false,false,0,20485760]
"#,
            br#"[1,"a","b","200","txt",false,false,1,8]
a1234"#,
        ] {
            fs::write(&path, data).unwrap();
            assert!(read_capture(&path).is_err());
        }
    }

    fn example_cap(
        name: &str,
        request_id: &str,
        status: &str,
        body: &str,
        binary: bool,
        truncated: bool,
    ) -> Capture {
        Capture {
            name: name.into(),
            source: "List files".into(),
            request_id: request_id.into(),
            status: status.into(),
            headers: format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nAuthorization: Bearer secret-token\r\nCookie: session=secret\r\nSet-Cookie: id=secret\r\nX-Api-Key: key-secret\r\nX-Request-Id: req-99\r\n\r\n"
            ),
            body: body.as_bytes().to_vec(),
            ext: "json".into(),
            binary,
            truncated,
            file: None,
        }
    }

    fn workspace_with(ids: &[&str]) -> model::Workspace {
        model::Workspace {
            requests: ids
                .iter()
                .map(|id| model::Request {
                    id: (*id).to_owned(),
                    name: "List files".into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn legacy_v1_examples_still_open_and_v2_keeps_request_id() {
        let dir = Temp::new();
        fs::create_dir_all(&dir.0).unwrap();
        let headers = "HTTP/1.1 200 OK\r\nx: y\r\n\r\n";
        let body = "hello";
        let meta = serde_json::to_string(&(
            1,
            "Legacy",
            "Src",
            "200 OK",
            "txt",
            false,
            false,
            headers.len(),
            body.len(),
        ))
        .unwrap();
        let legacy = dir.0.join("legacy.rune-example");
        fs::write(&legacy, format!("{meta}\n{headers}{body}")).unwrap();
        let reopened = read_capture(&legacy).unwrap();
        assert_eq!(reopened.name, "Legacy");
        assert_eq!(reopened.request_id, "");
        assert_eq!(reopened.body, body.as_bytes());
        let cap = example_cap("Linked", "req-1", "200 OK", "{}", false, false);
        let path = save_example(&dir.0, "Linked", &cap).unwrap();
        assert!(fs::read_to_string(&path).unwrap().starts_with("[2,"));
        let reopened = read_capture(&path).unwrap();
        assert_eq!(reopened.request_id, "req-1");
        // A v2 record whose request id is not a safe identifier is rejected.
        let bad_meta = serde_json::to_string(&(
            2,
            "Bad",
            "Src",
            "200 OK",
            "txt",
            false,
            false,
            headers.len(),
            body.len(),
            "bad id",
        ))
        .unwrap();
        let bad = dir.0.join("bad.rune-example");
        fs::write(&bad, format!("{bad_meta}\n{headers}{body}")).unwrap();
        assert!(read_capture(&bad).is_err());
    }

    #[test]
    fn export_matches_saved_requests_and_strips_sensitive_headers() {
        let dir = Temp::new();
        let ws = workspace_with(&["req-1", "req-2"]);
        for cap in [
            example_cap("Alpha", "req-1", "200 OK", "{\"a\":1}", false, false),
            example_cap("Beta", "req-1", "404 Not Found", "missing", false, false),
            example_cap("Binary", "req-2", "200 OK", "bin", true, false),
            example_cap("Partial", "req-2", "200 OK", "part", false, true),
            example_cap("Orphan", "missing", "200 OK", "{}", false, false),
            example_cap("Legacy", "", "200 OK", "{}", false, false),
        ] {
            save_example(&dir.0, &cap.name.clone(), &cap).unwrap();
        }
        let exported = export_examples_in(
            &dir.0,
            &ws,
            None,
            &|| false,
            &HashSet::new(),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(exported.keys().collect::<Vec<_>>(), vec!["req-1"]);
        let responses = &exported["req-1"];
        assert_eq!(responses.len(), 2);
        let first = &responses[0];
        assert_eq!(first["name"], "Alpha");
        assert_eq!(first["status"], "OK");
        assert_eq!(first["code"], 200);
        assert_eq!(first["body"], "{\"a\":1}");
        assert_eq!(responses[1]["code"], 404);
        assert_eq!(responses[1]["status"], "Not Found");
        let keys: BTreeSet<&str> = first
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            BTreeSet::from(["body", "code", "header", "name", "status"])
        );
        let header_text = first["header"].to_string();
        assert!(header_text.contains("X-Request-Id"));
        assert!(header_text.contains("Content-Type"));
        for secret in ["secret-token", "session=secret", "key-secret", "Bearer"] {
            assert!(!header_text.contains(secret), "{secret} leaked");
        }
    }

    #[test]
    fn import_roundtrips_safe_examples_and_counts_failures() {
        let dir = Temp::new();
        let ws = workspace_with(&["req-1"]);
        let valid = serde_json::json!({
            "name": "Imported OK",
            "status": "OK",
            "code": 200,
            "body": "{\"ok\":true}",
            "header": [
                {"key": "Content-Type", "value": "application/json"},
                {"key": "Authorization", "value": "Bearer secret"},
                {"key": "X-Trace", "value": "t-1"},
                "X-String: yes"
            ],
            "cookie": [{"name": "session", "value": "secret"}],
            "originalRequest": {"header": [{"key": "Authorization", "value": "Bearer secret"}]}
        });
        let cases = serde_json::json!([
            {"name": "Bad code", "status": "Nope", "code": 999, "body": "", "header": []},
            {"name": "x".repeat(161), "status": "OK", "code": 200, "body": "", "header": []},
            {"name": "Bad header", "status": "OK", "code": 200, "body": "", "header": [{"key": "X-Test", "value": "a\r\nInjected: 1"}]},
            {"name": "Bad body", "status": "OK", "code": 200, "body": 42, "header": []}
        ]);
        let mut map: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        let mut mine = vec![valid.clone()];
        mine.extend(cases.as_array().unwrap().iter().cloned());
        map.insert("req-1".into(), mine);
        map.insert("unknown".into(), vec![valid]);
        assert_eq!(import_examples_in(&dir.0, &ws, map), 5);
        let (entries, skipped) = list(&dir.0).unwrap();
        assert_eq!((entries.len(), skipped), (1, 0));
        let cap = read_capture(&entries[0].path).unwrap();
        assert_eq!(cap.request_id, "req-1");
        assert_eq!(cap.name, "Imported OK");
        assert_eq!(cap.source, "List files");
        assert_eq!(cap.ext, "json");
        assert_eq!(cap.body, b"{\"ok\":true}");
        assert!(cap.headers.contains("X-Trace"));
        assert!(cap.headers.contains("X-String"));
        assert!(!cap.headers.contains("secret"));
        let exported = export_examples_in(
            &dir.0,
            &ws,
            None,
            &|| false,
            &HashSet::new(),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(exported["req-1"][0]["body"], "{\"ok\":true}");
        assert!(
            !exported["req-1"][0]["header"]
                .to_string()
                .contains("secret")
        );
    }

    #[test]
    fn index_groups_linked_examples_by_request() {
        let dir = Temp::new();
        for cap in [
            example_cap("B", "req-1", "200 OK", "{}", false, false),
            example_cap("A", "req-1", "404 Not Found", "", false, false),
            example_cap("C", "req-2", "201 Created", "{}", false, false),
            example_cap("Legacy", "", "200 OK", "{}", false, false),
        ] {
            save_example(&dir.0, &cap.name.clone(), &cap).unwrap();
        }
        let index = linked_index(list(&dir.0).unwrap().0.into_iter());
        assert_eq!(index.len(), 2);
        let names: Vec<_> = index["req-1"].iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["A", "B"]);
        assert_eq!(index["req-2"][0].status, "201 Created");

        let mut app = App::default();
        app.ws.trash.push(model::Trashed {
            requests: workspace_with(&["req-1"]).requests,
            ..Default::default()
        });
        app.ws.pending_purge.push("req-2".into());
        app.show(Dialog::Responses);
        scan(&mut app, dir.0.clone(), Purpose::Browse);
        library::settle(&mut app);
        assert_eq!(app.responses.entries.len(), 1);
        assert_eq!(app.responses.entries[0].name, "Legacy");
        assert_eq!(app.examples["req-1"].len(), 2, "Undo keeps linked examples");
    }

    #[test]
    fn an_example_can_disappear_while_dragging_the_editor_splitter() {
        let dir = Temp::new();
        let cap = example_cap("A", "req-1", "200 OK", "payload", false, false);
        save_example(&dir.0, "A", &cap).unwrap();
        let mut s = App::default();
        s.new_tab();
        s.ws = workspace_with(&["req-1"]);
        s.examples = linked_index(list(&dir.0).unwrap().0.into_iter());
        s.examples_open.insert("req-1".into());
        let mut rt = rune::Runtime::new(s, crate::view, (1200., 900.), rune::Env::new(true, 1.));
        rt.set_system_reduced_motion(true);
        rt.frame(1. / 60.);
        let visible = |rt: &rune::Runtime<App>| {
            rt.elements().iter().any(|e| {
                e.key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("example-row-"))
            })
        };
        assert!(visible(&rt));
        let [x, y, w, h] = rt
            .elements()
            .iter()
            .find(|e| e.key.as_deref() == Some("editor-split"))
            .unwrap()
            .rect;
        rt.pointer_down(x + w / 2., y + h / 2.);
        rt.pointer_move(x + w / 2., y + 25.);
        rt.frame(1. / 60.);
        assert!(rt.state.ws.split > 0.);
        rt.update(|s, tx| {
            s.examples.clear();
            // Storage completions call tx.instant() at the end of State::poll.
            tx.instant();
        });
        rt.frame(1. / 60.);
        assert!(!visible(&rt));
    }

    #[test]
    fn sidebar_delete_confirms_before_removing_only_the_selected_file() {
        let dir = Temp::new();
        let store = storage::Store::open_dir(&dir.0).unwrap();
        let cap = example_cap("A", "req-1", "200 OK", "payload", false, false);
        let examples = dir.0.join("examples");
        let path = save_example(&examples, "A", &cap).unwrap();
        let other = save_example(&examples, "B", &cap).unwrap();
        let mut app = App::default();
        ask_delete_example(&mut app, &path, "A");
        assert!(app.responses.page == Page::DeleteFromTree);
        assert_eq!(app.responses.capture.file.as_ref(), Some(&path));
        app.dismiss();
        assert!(path.exists());
        let worker = crate::persistence::Worker::start(store, "test", &app.ws, |_| {});
        assert!(worker.delete_example(path.clone()));
        worker.flush().unwrap();
        worker.close();
        assert!(!path.exists());
        assert!(other.exists());
    }

    #[test]
    fn pending_example_cleanup_retries_on_worker_start_without_touching_unrelated_files() {
        let dir = Temp::new();
        let examples = dir.0.join("examples");
        for (name, id) in [("A", "req-1"), ("B", "req-2"), ("C", "")] {
            let cap = example_cap(name, id, "200 OK", "payload", false, false);
            save_example(&examples, name, &cap).unwrap();
        }
        let mut store = storage::Store::open_dir(&dir.0).unwrap();
        let ws = model::Workspace {
            pending_purge: vec!["req-1".into()],
            ..Default::default()
        };
        store.save(&ws).unwrap();
        let worker = crate::persistence::Worker::start(store, "test", &ws, |_| {});
        worker.flush().unwrap();
        worker.close();
        let remaining: Vec<_> = list(&examples)
            .unwrap()
            .0
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(remaining, ["B", "C"]);
    }

    #[test]
    fn read_only_session_cannot_modify_another_writers_examples() {
        let dir = Temp::new();
        let _owner = storage::Store::open_dir(&dir.0).unwrap();
        assert!(storage::Store::open_dir(&dir.0).is_err());
        let examples = dir.0.join("examples");
        let cap = example_cap("Original", "req-1", "200 OK", "payload", false, false);
        let path = save_example(&examples, "Original", &cap).unwrap();
        let original = fs::read(&path).unwrap();
        let mut app = App::default();
        app.new_tab();
        open_example(&mut app, &path);
        library::settle(&mut app);
        for page in [Page::Edit, Page::Rename, Page::Delete] {
            app.responses.page = page;
            app.responses.value = "changed".into();
            confirm(&mut app);
            assert!(fs::read(&path).unwrap() == original);
            assert!(app.notice.contains("read-only"));
        }
        duplicate_current(&mut app);
        assert_eq!(list(&examples).unwrap().0.len(), 1);
        export(&mut app);
        let output = dir.0.join("export.txt");
        app.responses.value = output.to_string_lossy().into_owned();
        confirm(&mut app);
        assert_eq!(fs::read(output).unwrap(), cap.body);
    }

    #[test]
    fn duplicate_and_rename_examples_keep_content_and_link() {
        let dir = Temp::new();
        let cap = example_cap("Original", "req-1", "200 OK", "payload", false, false);
        let path = save_example(&dir.0, "Original", &cap).unwrap();
        let opened = read_capture(&path).unwrap();
        let copy_path = duplicate_example(&opened, &list(&dir.0).unwrap().0).unwrap();
        assert_ne!(copy_path, path);
        let copied = read_capture(&copy_path).unwrap();
        assert_eq!(copied.name, "Original copy");
        assert_eq!(copied.body, cap.body);
        assert_eq!(copied.request_id, "req-1");
        let renamed_path = rename_example(&path, "Renamed").unwrap();
        assert!(!path.exists());
        assert_eq!(read_capture(&renamed_path).unwrap().name, "Renamed");
        let updated = update_text(&renamed_path, " changed ").unwrap();
        assert_eq!(updated.body, b" changed ");
        assert!(updated.headers.contains("Content-Length: 9"));
        assert_eq!(read_capture(&renamed_path).unwrap().body, updated.body);
        assert!(rename_example(&copy_path, "").is_err());
        assert!(copy_path.exists());
        let mut s = App::with_test_store(storage::Store::open_dir(&dir.0).unwrap());
        s.new_tab();
        s.responses.capture = read_capture(&renamed_path).unwrap();
        s.dialog = Dialog::Responses;
        s.responses.page = Page::Detail;
        duplicate_current(&mut s);
        library::settle(&mut s);
        assert_eq!(list(&dir.0).unwrap().0.len(), 3);
        assert_eq!(s.notice, "Example duplicated.");
    }

    #[test]
    fn picker_output_is_absolute_only_and_linked_request_opens() {
        assert_eq!(
            parse_picker_output(b"/tmp/response.json\n"),
            Some("/tmp/response.json".to_owned())
        );
        assert_eq!(
            parse_picker_output(b"/tmp/response.json\r\n"),
            Some("/tmp/response.json".to_owned())
        );
        assert_eq!(parse_picker_output(b"relative.json\n"), None);
        assert_eq!(parse_picker_output(b"\n"), None);
        assert_eq!(parse_picker_output(b"/tmp/a\n/tmp/b\n"), None);
        let mut s = App::default();
        s.new_tab();
        s.ws.requests.push(model::Request {
            id: "req-1".into(),
            name: "List files".into(),
            revision: 1,
            ..Default::default()
        });
        s.responses.capture.request_id = "req-1".into();
        s.dialog = Dialog::Responses;
        open_linked_request(&mut s);
        assert_eq!(s.tab().request.id, "req-1");
        assert_eq!(s.dialog, Dialog::None);
    }
}
