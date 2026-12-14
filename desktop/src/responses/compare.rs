//! On-demand comparison. Only the summary lives in the dialog; never persist it.
use super::*;

pub(super) fn open(s: &mut App) {
    let Some(current) = s.tab().response.as_ref() else {
        return;
    };
    let saved = &s.responses.capture;
    let mut lines = vec![
        format!(
            "Status   {} → {} {}",
            saved.status, current.status, current.reason
        ),
        format!(
            "Bytes    {} → {}",
            saved.body.len(),
            current.body_bytes().len()
        ),
    ];
    let old = parse_header_block(&saved.headers);
    let names = changed_headers(&old, &current.headers);
    if names.is_empty() {
        lines.push("Headers  Unchanged".into());
    } else {
        lines.push(format!("Headers  {} changed", names.len()));
        lines.extend(
            names
                .iter()
                .take(32)
                .map(|name| format!("  {}", truncate_chars(name, 100))),
        );
        if names.len() > 32 {
            lines.push("  …".into());
        }
    }
    lines.extend(body_summary(
        &saved.body,
        current.body_bytes(),
        saved.truncated || current.truncated,
    ));
    s.responses.value = lines.join("\n");
    s.responses.page = Page::Compare;
}

fn changed_headers(old: &[(String, String)], new: &[(String, String)]) -> BTreeSet<String> {
    fn group(headers: &[(String, String)]) -> BTreeMap<String, Vec<&str>> {
        let mut map = BTreeMap::<_, Vec<_>>::new();
        for (key, value) in headers {
            map.entry(key.to_ascii_lowercase())
                .or_default()
                .push(value.trim());
        }
        map
    }
    let (a, b) = (group(old), group(new));
    a.keys()
        .chain(b.keys())
        .filter(|k| a.get(*k) != b.get(*k))
        .cloned()
        .collect()
}

fn body_summary(a: &[u8], b: &[u8], partial: bool) -> Vec<String> {
    let mut out = Vec::new();
    if partial {
        out.push("Partial capture: comparing captured bytes only.".into());
    }
    if a == b {
        out.push("Body     Identical captured bytes".into());
        return out;
    }
    let offset = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    out.push(format!(
        "Body     First difference at byte {} (1-based)",
        offset + 1
    ));
    if !partial
        && a.len().max(b.len()) <= LIMIT
        && let (Ok(left), Ok(right)) = (
            serde_json::from_slice::<Value>(a),
            serde_json::from_slice::<Value>(b),
        )
    {
        if left == right {
            out.push("JSON     Same parsed value".into());
        } else {
            out.push("JSON paths    + added   − removed   ~ changed".into());
            let mut paths = Vec::new();
            diff(&left, &right, "", &mut paths);
            out.extend(paths.iter().take(80).cloned());
            if paths.len() > 80 {
                out.push("… showing first 80 changes".into());
            }
        }
    }
    out
}

fn diff(a: &Value, b: &Value, path: &str, out: &mut Vec<String>) {
    let mut visit = |key: &str, left: Option<&Value>, right: Option<&Value>| {
        let key = key.replace('~', "~0").replace('/', "~1");
        let mut next = format!("{path}/{key}");
        if next.len() > 240 {
            next.truncate(next.floor_char_boundary(237));
            next.push('…');
        }
        match (left, right) {
            (Some(x), Some(y)) => diff(x, y, &next, out),
            (Some(_), None) => out.push(format!("− {next}")),
            _ => out.push(format!("+ {next}")),
        }
        out.len() > 80
    };
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for k in x.keys().chain(y.keys().filter(|k| !x.contains_key(*k))) {
                if visit(k, x.get(k), y.get(k)) {
                    break;
                }
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            for i in 0..x.len().max(y.len()) {
                if x.get(i) != y.get(i) && visit(&i.to_string(), x.get(i), y.get(i)) {
                    break;
                }
            }
        }
        _ if a != b => out.push(format!(
            "~ {}",
            if path.is_empty() { "(root)" } else { path }
        )),
        _ => (),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compares_paths_without_showing_values() {
        let lines = body_summary(
            br#"{"a/b":[1,2],"old":true}"#,
            br#"{"a/b":[1,"private"],"extra":3}"#,
            false,
        )
        .join("\n");
        assert!(
            lines.contains("~ /a~1b/1") && lines.contains("− /old") && lines.contains("+ /extra")
        );
        assert!(!lines.contains("private"));
        assert!(
            body_summary(b"{}", b"{ }", false)
                .last()
                .unwrap()
                .contains("Same parsed")
        );
        assert!(body_summary(b"x", b"xyz", true)[1].contains("byte 2"));
    }
    #[test]
    fn caps_long_arrays_and_does_not_infer_changes_from_partial_json() {
        let array = serde_json::to_vec(&vec![1; 200]).unwrap();
        let report = body_summary(b"[]", &array, false);
        assert_eq!(report.len(), 83);
        assert!(report.last().unwrap().contains("first 80"));
        assert_eq!(body_summary(b"[]", &array, true).len(), 2);
    }

    #[test]
    fn headers_ignore_case_but_keep_duplicate_values() {
        let a = [("X".into(), "1".into()), ("x".into(), "2".into())];
        let b = [("x".into(), "1".into())];
        assert!(changed_headers(&a[..1], &b).is_empty());
        assert!(changed_headers(&a, &b).contains("x"));
    }
}
