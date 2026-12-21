use crate::State;
use model::json_body::{strip_comments, tokens};
use rune::{KeyEvent, TextEdit, Tx};
use std::borrow::Cow;

pub(super) fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !event.is_command('/') || event.mods.alt {
        return false;
    }
    tx.instant();
    toggle(s);
    true
}

pub(super) fn toggle(s: &mut State) {
    let Some(edit) = s.fields.edit_mut(s.tab().id, "body-text") else {
        return;
    };
    toggle_lines(edit);
    let text = edit.text.clone();
    s.edit(|r| r.body = text);
}

fn toggle_lines(edit: &mut TextEdit) {
    let (lo, hi) = edit.range();
    let text = &edit.text;
    let start = text[..lo].rfind('\n').map_or(0, |i| i + 1);
    // A selection ending at column zero excludes that next line.
    let end = if hi > lo && text[..hi].ends_with('\n') {
        hi - 1
    } else {
        hi + text[hi..].find('\n').unwrap_or(text.len() - hi)
    };
    let lines = &text[start..end];
    let multiline = lines.contains('\n');
    let uncomment = !lines.trim().is_empty()
        && lines.split('\n').all(|line| {
            line.trim().is_empty() || line.trim_start_matches([' ', '\t']).starts_with("//")
        });
    let mut replacement = String::new();
    let (mut anchor, mut focus) = (edit.anchor, edit.focus);
    for (index, line) in lines.split('\n').enumerate() {
        if index > 0 {
            replacement.push('\n');
        }
        let content = line.trim_start_matches([' ', '\t']);
        if multiline && content.trim().is_empty() {
            replacement.push_str(line);
            continue;
        }
        replacement.push_str(&line[..line.len() - content.len()]);
        let at = start + replacement.len();
        let (remove, insert) = if uncomment {
            (if content.starts_with("// ") { 3 } else { 2 }, "")
        } else {
            (0, "// ")
        };
        for pos in [&mut anchor, &mut focus] {
            if *pos >= at {
                *pos = (*pos - at).saturating_sub(remove) + at + insert.len();
            }
        }
        replacement.push_str(insert);
        replacement.push_str(&content[remove..]);
    }
    edit.undo_group(|edit| {
        edit.set_selection(start, end);
        edit.insert(&replacement);
        edit.set_selection(anchor, focus);
    });
}

pub(super) fn format(s: &mut State) {
    let source = &s.tab().request.body;
    let active = match strip_comments(source) {
        Ok(text) => text,
        Err(message) => return s.notify(&message),
    };
    let result = serde_json::from_str::<serde_json::Value>(&active).and_then(|json| {
        if matches!(active, Cow::Borrowed(_)) {
            serde_json::to_string_pretty(&json)
        } else {
            Ok(pretty_commented(source))
        }
    });
    match result {
        Ok(pretty) if *source != pretty => s.edit(|r| r.body = pretty),
        Ok(_) => (),
        Err(err) => s.notify(&format!(
            "Invalid JSON at line {}, column {}.",
            err.line(),
            err.column()
        )),
    }
}

// The active JSON has already been validated. Only change whitespace between
// tokens so disabled members stay beside the values they describe.
fn pretty_commented(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut depth = 0;
    let mut previous = "";
    let mut last_end = 0;
    for token in tokens(source) {
        let closing = matches!(token.text, "}" | "]");
        if closing {
            depth -= 1;
        }
        let newline = match (previous, token.text) {
            ("", _) | ("{", "}") | ("[", "]") => false,
            ("{" | "[", _) | (_, "}" | "]") => true,
            (",", next) if !next.starts_with("//") => true,
            _ => {
                previous.starts_with("//")
                    || (token.is_comment() || previous.starts_with("/*"))
                        && source[last_end..token.start].contains(['\r', '\n'])
            }
        };
        if newline {
            out.push('\n');
            out.extend(std::iter::repeat_n(' ', 2 * depth));
        } else if !out.is_empty()
            && (previous == ":"
                || token.is_comment()
                || previous.starts_with("/*") && token.text != ",")
        {
            out.push(' ');
        }
        out.push_str(token.text);
        if matches!(token.text, "{" | "[") {
            depth += 1;
        }
        previous = token.text;
        last_end = token.end();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_tracks_a_unicode_caret_and_undo_restores_it() {
        let original = "{\n  \"café\": 1\n}";
        let at = original.find(':').unwrap();
        let mut edit = TextEdit::new(original);
        edit.set_caret(at);
        toggle_lines(&mut edit);
        assert_eq!(edit.text, "{\n  // \"café\": 1\n}");
        assert_eq!(edit.range(), (at + 3, at + 3));
        toggle_lines(&mut edit);
        assert_eq!(edit.text, original);
        assert_eq!(edit.range(), (at, at));
        edit.undo();
        assert_eq!(edit.range(), (at + 3, at + 3));
        edit.undo();
        assert_eq!(edit.text, original);
        assert_eq!(edit.range(), (at, at));
    }

    #[test]
    fn reverse_selection_skips_blank_lines_and_the_next_line_at_column_zero() {
        let original = "[\n\t1,\n\n  // 2,\n  3\n]";
        let end = original.find("  3").unwrap();
        let mut edit = TextEdit::new(original);
        edit.set_selection(end, 2);
        toggle_lines(&mut edit);
        assert_eq!(edit.text, "[\n\t// 1,\n\n  // // 2,\n  3\n]");
        assert_eq!((edit.anchor, edit.focus), (end + 6, 2));
        toggle_lines(&mut edit);
        assert_eq!(edit.text, original);
        assert_eq!((edit.anchor, edit.focus), (end, 2));
    }
}
