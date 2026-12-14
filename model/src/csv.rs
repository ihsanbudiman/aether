//! Bounded UTF-8 CSV shared by iteration datasets and passive table previews.
use std::collections::{BTreeMap, BTreeSet};

pub struct Limits {
    pub bytes: usize,
    pub rows: usize,
    pub columns: usize,
    pub cells: usize,
    pub field: usize,
}
const LIMIT: &str = "CSV exceeds the byte, row, column, cell or field limit.";
const INVALID: &str = "Invalid CSV quoting or inconsistent record width.";

pub fn table(text: &str, limits: Limits) -> Result<Vec<Vec<String>>, &'static str> {
    if text.len() > limits.bytes {
        return Err(LIMIT);
    }
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut cells = 0;
    while chars.peek().is_some() {
        if rows.len() >= limits.rows {
            return Err(LIMIT);
        }
        let mut row = Vec::new();
        loop {
            if row.len() >= limits.columns || cells >= limits.cells {
                return Err(LIMIT);
            }
            cells += 1;
            let mut field = String::new();
            let quoted = chars.next_if_eq(&'"').is_some();
            loop {
                let c = match chars.peek().copied() {
                    None if quoted => return Err(INVALID),
                    None => break,
                    Some(',' | '\r' | '\n') if !quoted => break,
                    Some('"') if !quoted => return Err(INVALID),
                    Some('"') => {
                        chars.next();
                        if chars.next_if_eq(&'"').is_none() {
                            break;
                        }
                        '"'
                    }
                    Some(c) => {
                        chars.next();
                        c
                    }
                };
                if field.len() + c.len_utf8() > limits.field {
                    return Err(LIMIT);
                }
                field.push(c);
            }
            row.push(field);
            match chars.next() {
                Some(',') => continue,
                Some('\r') => {
                    chars.next_if_eq(&'\n');
                }
                Some('\n') | None => (),
                _ => return Err(INVALID),
            }
            break;
        }
        if rows.first().is_some_and(|header| header.len() != row.len()) {
            return Err(INVALID);
        }
        rows.push(row);
    }
    if rows.is_empty() {
        return Err("CSV has no records.");
    }
    Ok(rows)
}

pub fn dataset(
    text: &str,
    bytes: usize,
    rows: usize,
    columns: usize,
) -> Result<Vec<BTreeMap<String, String>>, String> {
    let mut records = table(
        text,
        Limits {
            bytes,
            rows: rows + 1,
            columns,
            cells: 500_000,
            field: 16 * 1024,
        },
    )?
    .into_iter();
    let mut names = records.next().unwrap();
    let mut unique = BTreeSet::new();
    for key in &mut names {
        *key = key.trim().into();
        if key.is_empty()
            || key.contains(['{', '}'])
            || key.chars().any(char::is_control)
            || !unique.insert(key.as_str())
        {
            return Err("Use unique, nonempty CSV headers without braces or controls.".into());
        }
    }
    if records.len() == 0 {
        return Err("CSV has no data rows.".into());
    }
    // Repeated names also cost memory when projected into per-row maps.
    if names
        .iter()
        .map(String::len)
        .sum::<usize>()
        .saturating_mul(records.len())
        > bytes.saturating_mul(4)
    {
        return Err(LIMIT.into());
    }
    Ok(records
        .map(|row| names.iter().cloned().zip(row).collect())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quoted_utf8_newlines_empty_cells_and_limits() {
        let parse = |text: &str| dataset(text, 1024, 2, 3);
        let rows = parse("\u{feff}id,text,opt\r\n1,\"é,\n\"\"name\"\"\",\r\n2,x,y\r\n").unwrap();
        assert_eq!(rows[0]["text"], "é,\n\"name\"");
        assert_eq!(rows[0]["opt"], "");
        assert_eq!(rows.len(), 2);
        for invalid in [
            "x, x\n1,marker",
            "x\nmarker,1",
            "x\n\"marker",
            "x\n\"marker\"x",
            "x\nma\"rker",
            "x\n1\n2\nmarker",
            "a,b,c,d\nmarker,2,3,4",
            "\nx",
        ] {
            assert!(!parse(invalid).unwrap_err().contains("marker"));
        }
    }
}
