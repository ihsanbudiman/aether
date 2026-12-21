//! JSON request templates keep comments in the document. Only active text
//! participates in variable lookup and strict JSON validation on send.
use std::borrow::Cow;

#[derive(Clone, Copy)]
pub struct Token<'a> {
    pub start: usize,
    pub text: &'a str,
}

impl Token<'_> {
    pub fn end(self) -> usize {
        self.start + self.text.len()
    }

    pub fn is_comment(self) -> bool {
        self.text.starts_with("//") || self.text.starts_with("/*")
    }
}

/// Non-whitespace tokens, including incomplete ones while the user types.
/// Offsets always refer to the original UTF-8 document.
pub fn tokens(source: &str) -> impl Iterator<Item = Token<'_>> {
    let mut rest = source;
    std::iter::from_fn(move || {
        rest = rest.trim_start_matches([' ', '\t', '\r', '\n']);
        let start = source.len() - rest.len();
        let len = match rest.as_bytes().first()? {
            b'"' => {
                let mut escaped = false;
                let mut end = rest.len();
                for (i, byte) in rest.bytes().enumerate().skip(1) {
                    if byte == b'"' && !escaped {
                        end = i + 1;
                        break;
                    }
                    escaped = byte == b'\\' && !escaped;
                }
                end
            }
            b'/' if rest.starts_with("//") => rest.find(['\r', '\n']).unwrap_or(rest.len()),
            b'/' if rest.starts_with("/*") => rest[2..].find("*/").map_or(rest.len(), |i| i + 4),
            b'{' if rest.starts_with("{{") => {
                super::variable_tail(&rest[2..]).map_or(1, |(_, tail)| rest.len() - tail.len())
            }
            b'-' | b'0'..=b'9' => rest
                .bytes()
                .take_while(|b| matches!(b, b'0'..=b'9' | b'-' | b'.' | b'+' | b'e' | b'E'))
                .count(),
            b't' | b'f' | b'n' => rest.bytes().take_while(u8::is_ascii_lowercase).count(),
            _ => rest.chars().next()?.len_utf8(),
        };
        let (text, tail) = rest.split_at(len);
        rest = tail;
        Some(Token { start, text })
    })
}

/// Scan references in place, even in a large draft, on each editor frame.
pub fn active_parts(source: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut start = 0;
    let scan = if source.contains('/') { source } else { "" };
    tokens(scan)
        .filter(|token| token.is_comment())
        .map(|token| token.start..token.end())
        .chain(std::iter::once(source.len()..source.len()))
        .map(move |comment| {
            let part = (start, &source[start..comment.start]);
            start = comment.end;
            part
        })
}

/// Replace comments with whitespace before expansion. This preserves error
/// positions and prevents adjacent tokens like 1/**/2 from becoming 12.
pub fn strip_comments(source: &str) -> Result<Cow<'_, str>, String> {
    if !source.contains('/') {
        return Ok(Cow::Borrowed(source));
    }
    let mut output = None;
    let mut previous = "";
    let mut comma = None;
    for token in tokens(source) {
        if token.is_comment() {
            if let Some(block) = token.text.strip_prefix("/*")
                && !block.ends_with("*/")
            {
                let before = &source[..token.start];
                let line = before.bytes().filter(|&b| b == b'\n').count() + 1;
                let column = before.rsplit('\n').next().unwrap().len() + 1;
                return Err(format!(
                    "Unclosed JSON comment at line {line}, column {column}."
                ));
            }
            let bytes = output.get_or_insert_with(|| source.as_bytes().to_vec());
            for byte in &mut bytes[token.start..token.end()] {
                if !matches!(byte, b'\r' | b'\n') {
                    *byte = b' ';
                }
            }
        } else {
            // Commenting out the last member leaves its separator behind.
            if let (Some(bytes), Some(index)) = (&mut output, comma)
                && matches!(token.text, "}" | "]")
                && source[index..token.start].contains('/')
            {
                bytes[index] = b' ';
            }
            comma = (token.text == "," && !matches!(previous, "" | "{" | "[" | ":" | ","))
                .then_some(token.start);
            previous = token.text;
        }
    }
    Ok(match output {
        Some(bytes) => Cow::Owned(String::from_utf8(bytes).expect("whole UTF-8 tokens replaced")),
        None => Cow::Borrowed(source),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Body, Request};
    use serde_json::{Value, json};

    #[test]
    fn strings_and_uncommented_bodies_remain_byte_exact() {
        for source in [
            r#" { "url": "https://example.test/path/*ok*/" } "#,
            r#"["escaped \"//", "\\", "/**/", "é🦀"]"#,
            r#"{"value": {{path//name}}}"#,
        ] {
            assert!(matches!(strip_comments(source).unwrap(), Cow::Borrowed(s) if s == source));
        }
    }

    #[test]
    fn ignores_only_disabled_references_and_preserves_the_source() {
        let source = "{\r\n // {{unused}}\r\n \"name\": \"{{active}}\" /* {{other}} */\r\n}";
        let mut request = Request {
            body_kind: Body::Json,
            body: source.into(),
            ..Default::default()
        };
        assert_eq!(request.missing(&Default::default()), ["active"]);
        assert_eq!(request.body, source);
        request.body_kind = Body::Raw;
        assert_eq!(
            request.missing(&Default::default()),
            ["active", "other", "unused"]
        );
    }

    #[test]
    fn commented_final_items_do_not_leave_dangling_separators() {
        let source = "{\n \"items\": [1, /* 2 */],\n // \"next\": false\n}";
        let text = strip_comments(source).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            json!({"items": [1]})
        );
        for invalid in [
            "[1,]",
            "/* first */ [1,]",
            "[1/* comment */2]",
            "[, // 1\n]",
        ] {
            assert!(serde_json::from_str::<Value>(&strip_comments(invalid).unwrap()).is_err());
        }
    }

    #[test]
    fn malformed_json_keeps_error_positions_and_never_echoes_comments() {
        let text = strip_comments("{\r\n/* café\r\nx */ \"bad\": }\r\n").unwrap();
        let error = serde_json::from_str::<Value>(&text).unwrap_err();
        assert_eq!((error.line(), error.column()), (3, 13));
        for source in ["{}\n /*/", "{}\n /* private"] {
            assert_eq!(
                strip_comments(source).unwrap_err(),
                "Unclosed JSON comment at line 2, column 2."
            );
        }
    }
}
