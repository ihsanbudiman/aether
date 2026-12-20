//! The server and desktop must reject the same literals, including disabled rows.
use serde_json::Value;
use url::form_urlencoded;

const SECRET: &str = "Replace literal credentials with variable references before sharing.";

pub(super) fn reference(s: &str) -> bool {
    s.trim()
        .strip_prefix("{{")
        .and_then(|s| s.strip_suffix("}}"))
        .is_some_and(|name| {
            !name.trim().is_empty()
                && !name.contains(['{', '}'])
                && !name.contains(char::is_control)
        })
}

/// Leave delimiters inside variable names out of URL and form parsing.
pub(super) fn substitute(mut text: &str, replacement: &str) -> Result<String, String> {
    let mut out = String::new();
    while let Some((prefix, tail)) = text.split_once("{{") {
        let (name, rest) = tail.split_once("}}").ok_or("Invalid variable reference.")?;
        if name.trim().is_empty() || name.contains(['{', '}']) || name.contains(char::is_control) {
            return Err("Invalid variable reference.".into());
        }
        out.push_str(prefix);
        out.push_str(replacement);
        text = rest;
    }
    out.push_str(text);
    Ok(out)
}

fn sensitive(name: &str) -> bool {
    let key = name
        .trim()
        .to_ascii_lowercase()
        .replace(['_', '-', '.', ' '], "");
    matches!(
        key.as_str(),
        "authorization"
            | "proxyauthorization"
            | "cookie"
            | "setcookie"
            | "key"
            | "credential"
            | "credentials"
            | "passwd"
            | "pwd"
            | "passphrase"
            | "privatekey"
    ) || ["password", "token", "secret", "apikey"]
        .iter()
        .any(|suffix| key.ends_with(suffix))
}

fn safe_value(key: &str, value: &str) -> bool {
    let value = value.trim();
    value.is_empty()
        || reference(value)
        || key.trim().eq_ignore_ascii_case("authorization")
            && value.split_once(' ').is_some_and(|(scheme, secret)| {
                (scheme.eq_ignore_ascii_case("basic") || scheme.eq_ignore_ascii_case("bearer"))
                    && reference(secret)
            })
}

pub(super) fn check_field(key: &str, value: &str) -> Result<(), String> {
    if key.contains(['{', '}'])
        || key.contains(char::is_control)
        || sensitive(key) && !safe_value(key, value)
    {
        return Err(SECRET.into());
    }
    check_text(key)?;
    check_text(value)
}

pub(super) fn check_form(raw: &str) -> Result<(), String> {
    let template = substitute(raw, "{{v}}")?;
    for (key, value) in form_urlencoded::parse(template.as_bytes()) {
        check_field(&key, &value)?;
    }
    Ok(())
}

fn json_literal(json: &Value) -> bool {
    match json {
        Value::Object(map) => map.iter().any(|(key, value)| {
            if sensitive(key) || key.contains("{{") {
                !value.as_str().is_some_and(|s| safe_value(key, s))
            } else {
                json_literal(value)
            }
        }),
        Value::Array(values) => values.iter().any(json_literal),
        Value::String(value) => text_literal(value),
        _ => false,
    }
}

// A server key is a public UUID followed by a base64url-encoded random 256-bit value.
pub(super) fn server_key(text: &str) -> bool {
    text.match_indices('.').any(|(i, _)| {
        i >= 36
            && text.get(i - 36..i).is_some_and(super::valid_id)
            && text.get(i + 1..i + 44).is_some_and(|s| {
                s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
            })
    })
}

// Also inspect free text and JSON templates that are not JSON until expansion.
fn text_literal(text: &str) -> bool {
    let text = text.trim();
    if text.contains("PRIVATE KEY-----")
        || text.split_once(' ').is_some_and(|(scheme, value)| {
            (scheme.eq_ignore_ascii_case("bearer")
                || scheme.eq_ignore_ascii_case("basic") && value.len() >= 8 && !value.contains(' '))
                && !reference(value)
        })
    {
        return true;
    }
    for (i, delimiter) in text.match_indices([':', '=']) {
        let key = text[..i]
            .trim_end()
            .trim_end_matches(['\'', '"'])
            .rsplit(|c: char| !c.is_alphanumeric() && !matches!(c, '-' | '_'))
            .next()
            .unwrap_or_default();
        if !sensitive(key) {
            continue;
        }
        let rest = text[i + 1..].trim_start();
        let value = if let Some(quote @ ('\'' | '"')) = rest.chars().next() {
            rest[1..].split(quote).next().unwrap_or_default()
        } else {
            rest.split(['&', '#', '\n', '\r', ',', ';'])
                .next()
                .unwrap_or_default()
                .trim_end()
        };
        if safe_value(key, value)
            || value.starts_with("{{")
                && value
                    .split_once("}}")
                    .is_some_and(|(_, tail)| tail.chars().all(|c| matches!(c, '}' | ']')))
        {
            continue;
        }
        if delimiter == "=" && value.contains('%') {
            let pair = format!("k={value}");
            if form_urlencoded::parse(pair.as_bytes())
                .next()
                .is_some_and(|(_, v)| safe_value(key, &v))
            {
                continue;
            }
        }
        return true;
    }
    false
}

pub(super) fn check_text(text: &str) -> Result<(), String> {
    if text.contains('\0') {
        return Err("Invalid character in shared text.".into());
    }
    let normalized;
    let text = if text.contains("{{") {
        normalized = substitute(text, "{{v}}")?;
        normalized.as_str()
    } else {
        text
    };
    if text_literal(text)
        || text.trim_start().starts_with(['{', '['])
            && serde_json::from_str::<Value>(text).is_ok_and(|v| json_literal(&v))
    {
        return Err(SECRET.into());
    }
    if text.contains('=') && text.contains('%') {
        for (key, value) in form_urlencoded::parse(text.as_bytes()) {
            if sensitive(&key) && !safe_value(&key, &value) {
                return Err(SECRET.into());
            }
        }
    }
    Ok(())
}
