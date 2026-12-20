//! Reapply one saved edit, not the old item, to the copy being reviewed.
use std::collections::BTreeMap;

use serde_json::Value;
use shared::SharedItem;

pub(super) fn rebase(
    base: Option<&SharedItem>,
    saved: Option<&SharedItem>,
    server: Option<&SharedItem>,
) -> Result<Option<SharedItem>, String> {
    let (Some(base), Some(saved), Some(server)) = (base, saved, server) else {
        // A create, restore or delete is a whole-item choice.
        return Ok(saved.cloned());
    };
    if base == server {
        return Ok(Some(saved.clone()));
    }
    let error = "Cannot reapply this change. Merge the item manually.";
    let json = |item: &SharedItem| serde_json::to_value(item).map_err(|_| error);
    let mut result = json(server)?;
    apply(&json(base)?, &json(saved)?, &mut result);
    let item: SharedItem = serde_json::from_value(result).map_err(|_| error)?;
    item.validate()?;
    Ok(Some(item))
}

fn apply(base: &Value, saved: &Value, server: &mut Value) {
    if base == saved || server == saved {
        return;
    }
    if server == base {
        *server = saved.clone();
        return;
    }
    match (base, saved, &mut *server) {
        (Value::Object(old), Value::Object(new), Value::Object(now))
            if ["type", "scheme"]
                .iter()
                .all(|&tag| old.get(tag) == new.get(tag) && old.get(tag) == now.get(tag)) =>
        {
            for (field, value) in new {
                apply(&old[field], value, &mut now[field]);
            }
        }
        (Value::Array(old), Value::Array(new), Value::Array(now)) => {
            // Header, parameter and form rows may repeat a name. Match each occurrence once.
            let original: BTreeMap<_, _> = keyed(old).collect();
            let mut latest: BTreeMap<_, _> = keyed(now).collect();
            let mut result = Vec::new();
            for (key, value) in keyed(new) {
                let current = latest.remove(&key);
                match (original.get(&key), current) {
                    (Some(old), Some(row)) => {
                        let mut row = row.clone();
                        apply(old, value, &mut row);
                        result.push(row);
                    }
                    (Some(old), None) if *old == value => (),
                    _ => result.push(value.clone()),
                }
            }
            for (key, row) in keyed(now) {
                if latest.contains_key(&key) && !original.contains_key(&key) {
                    result.push(row.clone());
                }
            }
            *now = result;
        }
        _ => *server = saved.clone(),
    }
}

fn keyed(rows: &[Value]) -> impl Iterator<Item = ((&str, usize), &Value)> {
    let mut counts = BTreeMap::new();
    rows.iter().map(move |row| {
        let name = row
            .get("key")
            .unwrap_or(&row["name"])
            .as_str()
            .unwrap_or_default();
        let count = counts.entry(name).or_insert(0);
        *count += 1;
        ((name, *count), row)
    })
}
