//! The draft belongs to the modal. Applying it changes the tab once, only after
//! both text areas and all path values have validated successfully.
use super::{Page, State};
use model::{Request, Row};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write;

fn path_name(segment: &str) -> Option<&str> {
    let name = segment.strip_prefix(':')?;
    (!name.is_empty()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.')))
    .then_some(name)
}

fn split(url: &str) -> (&str, &str) {
    url.split_at(url.find(['?', '#']).unwrap_or(url.len()))
}

pub(super) fn variables(url: &str) -> Vec<(String, String)> {
    let mut seen = BTreeSet::new();
    split(url)
        .0
        .split('/')
        .skip(1)
        .filter_map(path_name)
        .filter(|name| seen.insert(*name))
        .map(|key| (key.to_string(), String::new()))
        .collect()
}

fn substitute(url: &str, values: &[(String, String)]) -> Result<String, String> {
    let (path, tail) = split(url);
    let values: BTreeMap<_, _> = values
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let mut parts = path.split('/');
    let mut result = String::from(parts.next().unwrap_or_default());
    for part in parts {
        result.push('/');
        let Some(v) = path_name(part).and_then(|key| values.get(key)) else {
            result.push_str(part);
            continue;
        };
        if matches!(*v, "." | "..") || v.contains(char::is_control) {
            return Err("Use a path value without dot segments or control characters.".into());
        }
        // A slash is data, never another path component. RFC 3986 encoding,
        // unlike form encoding, uses %20 for spaces.
        for byte in v.bytes() {
            if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                result.push(byte as char);
            } else {
                write!(&mut result, "%{byte:02X}").unwrap();
            }
        }
    }
    result.push_str(tail);
    Ok(result)
}

// Never copy an existing masked credential to the plain text editor.
// Protected rows remain in their original slots when other rows change.
fn protected(row: &Row) -> bool {
    if !crate::editor::sensitive_key(&row.key) || row.value.is_empty() {
        return false;
    }
    let value = row.value.trim();
    let credential = if row.key.trim().eq_ignore_ascii_case("authorization") {
        value
            .split_once(' ')
            .filter(|(s, _)| s.eq_ignore_ascii_case("basic") || s.eq_ignore_ascii_case("bearer"))
            .map_or(value, |(_, v)| v)
    } else {
        value
    };
    !credential
        .strip_prefix("{{")
        .and_then(|v| v.strip_suffix("}}"))
        .is_some_and(|s| !s.trim().is_empty() && !s.contains(['{', '}']))
}

fn encode(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
}
fn decode(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            let replacement = match chars.peek() {
                Some('r') => '\r',
                Some('n') => '\n',
                Some('\\') => '\\',
                Some(':') => ':',
                Some('/') => '/',
                _ => {
                    out.push(c);
                    continue;
                }
            };
            chars.next();
            out.push(replacement);
        } else {
            out.push(c);
        }
    }
    out
}
pub(super) fn render(rows: &[Row]) -> (String, usize) {
    let mut hidden = 0;
    let mut lines = Vec::new();
    for row in rows {
        if protected(row) {
            hidden += 1;
            continue;
        }
        let prefix = if row.enabled { "" } else { "// " };
        let key = encode(&row.key).replace(':', "\\:");
        let escape = if key.starts_with("//") { "\\" } else { "" };
        lines.push(format!("{prefix}{escape}{key}: {}", encode(&row.value)));
    }
    (lines.join("\n"), hidden)
}

fn separator(line: &str) -> Option<usize> {
    let mut chars = line.char_indices();
    while let Some((i, c)) = chars.next() {
        if c == ':' {
            return Some(i);
        }
        if c == '\\' {
            chars.next();
        }
    }
    None
}

fn parse(text: &str, original: &[Row], headers: bool) -> Result<Vec<Row>, String> {
    if render(original).0 == text {
        return Ok(original.to_vec());
    }
    let mut all = Vec::new();
    let mut used = vec![false; original.len()];
    let mut exact = BTreeMap::<_, VecDeque<usize>>::new();
    let mut by_name = BTreeMap::<_, VecDeque<usize>>::new();
    let mut hidden = Vec::new();
    for (i, r) in original.iter().enumerate() {
        if protected(r) {
            hidden.push((i, r));
            continue;
        }
        exact
            .entry((r.key.clone(), r.value.clone()))
            .or_default()
            .push_back(i);
        by_name.entry(r.key.as_str()).or_default().push_back(i);
    }
    let mut changed = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let n = index + 1;
        let (line, enabled) = if let Some(disabled) = line.strip_prefix("//") {
            (disabled.strip_prefix(' ').unwrap_or(disabled), false)
        } else {
            (line, true)
        };
        let Some(pos) = separator(line) else {
            return Err(format!(
                "Line {n} needs a key and value separated by a colon."
            ));
        };
        let key = decode(&line[..pos]);
        let raw = &line[pos + 1..];
        let value = decode(raw.strip_prefix(' ').unwrap_or(raw));
        if headers
            && (key.trim().is_empty()
                || key.contains(['\r', '\n', '\0'])
                || value.contains(['\r', '\n', '\0']))
        {
            return Err(format!("Check the header name and value on line {n}."));
        }
        let mut row = Row {
            key,
            value,
            enabled,
            ..Default::default()
        };
        if protected(&row) {
            return Err(format!(
                "Use a variable reference for the credential on line {n}."
            ));
        }
        if let Some(i) = exact
            .get_mut(&(row.key.clone(), row.value.clone()))
            .and_then(VecDeque::pop_front)
        {
            used[i] = true;
            row.raw = original[i].raw.clone();
            row.description = original[i].description.clone();
        } else {
            changed.push(all.len());
        }
        all.push(row);
    }
    // Match unchanged duplicates before assigning a description to an edit.
    for index in changed {
        let row = &mut all[index];
        if let Some(queue) = by_name.get_mut(row.key.as_str()) {
            while let Some(i) = queue.pop_front() {
                if !used[i] {
                    row.description = original[i].description.clone();
                    break;
                }
            }
        }
    }
    for (i, row) in hidden {
        all.insert(i.min(all.len()), row.clone());
    }
    Ok(all)
}

impl State {
    pub(super) fn rows(&self, r: &Request, headers: bool) -> Result<Vec<Row>, String> {
        if headers {
            parse(&self.headers, &r.headers, true)
        } else {
            parse(&self.params, &r.params, false)
        }
    }
    pub(super) fn update(&self, r: &Request) -> Result<Request, (Page, String)> {
        let mut updated = r.clone();
        updated.params = self.rows(r, false).map_err(|e| (Page::Params, e))?;
        updated.headers = self.rows(r, true).map_err(|e| (Page::Headers, e))?;
        updated.url = substitute(&r.url, &self.paths).map_err(|e| (Page::Paths, e))?;
        if updated.params != r.params {
            updated.sync_url();
        }
        Ok(updated)
    }
}
