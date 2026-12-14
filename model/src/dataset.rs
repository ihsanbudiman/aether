//! Read variable names before conversion to a JSON object could discard
//! duplicate keys. Never include dataset content in errors.
use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use std::fmt;

pub fn json_rows(
    text: &str,
    max_rows: usize,
    allow_single: bool,
) -> Result<Vec<Map<String, Value>>, String> {
    let mut input = serde_json::Deserializer::from_str(text);
    let mut rows = Rows {
        data: Vec::new(),
        max_rows,
        problem: None,
    };
    let parsed = if text.trim_start().starts_with('{') {
        if !allow_single {
            return Err("dataset file must be a JSON array of objects".into());
        }
        rows.deserialize(&mut input)
    } else {
        input.deserialize_seq(&mut rows)
    };
    if let Err(error) = parsed.and_then(|_| input.end()) {
        if let Some(problem) = rows.problem {
            return Err(problem);
        }
        if error.is_data() {
            return Err(format!(
                "dataset row {} must be a JSON object",
                rows.data.len() + 1
            ));
        }
        return Err(format!(
            "dataset is not valid JSON (line {}, column {})",
            error.line(),
            error.column()
        ));
    }
    Ok(rows.data)
}

struct Rows {
    data: Vec<Map<String, Value>>,
    max_rows: usize,
    problem: Option<String>,
}

impl<'de> DeserializeSeed<'de> for &mut Rows {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, input: D) -> Result<(), D::Error> {
        if self.data.len() == self.max_rows {
            self.problem = Some(format!("dataset has more than {} rows", self.max_rows));
            return Err(D::Error::custom("too many rows"));
        }
        input.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for &mut Rows {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a dataset of JSON objects")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while seq.next_element_seed(&mut *self)?.is_some() {}
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut obj: A) -> Result<(), A::Error> {
        let mut row = Map::new();
        while let Some(key) = obj.next_key::<String>()? {
            let name = key.trim();
            let reason = if name.is_empty()
                || name.contains(['{', '}'])
                || name.chars().any(char::is_control)
            {
                "an invalid variable name"
            } else if row.contains_key(name) {
                "duplicate variable names"
            } else {
                row.insert(name.to_owned(), obj.next_value()?);
                continue;
            };
            self.problem = Some(format!("dataset row {} has {reason}", self.data.len() + 1));
            return Err(A::Error::custom(reason));
        }
        self.data.push(row);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_and_normalized_duplicates_fail_without_disclosing_values() {
        for input in [
            r#"[{},{"key":null,"key":"private"}]"#,
            r#"[{},{"key":1," key ":"private"}]"#,
            r#"[{},{"key":1,"\u006bey":"private"}]"#,
        ] {
            let error = json_rows(input, 2, true).unwrap_err();
            assert_eq!(error, "dataset row 2 has duplicate variable names");
        }
        for input in [r#"["private"]"#, r#"[{"private":"private"}] trailing"#] {
            assert!(!json_rows(input, 2, true).unwrap_err().contains("private"));
        }
    }

    #[test]
    fn enforces_shape_and_row_limit_while_preserving_nested_desktop_values() {
        let object = r#"{" id ":{"x":2}}"#;
        assert!(json_rows(object, 1, false).is_err());
        assert_eq!(json_rows(object, 1, true).unwrap()[0]["id"]["x"], 2);
        assert_eq!(json_rows("[{},{}]", 2, false).unwrap().len(), 2);
        assert!(
            json_rows("[{},{}]", 1, false)
                .unwrap_err()
                .contains("more than 1")
        );
        assert!(
            json_rows("[{},[]]", 2, false)
                .unwrap_err()
                .contains("row 2")
        );
    }
}
