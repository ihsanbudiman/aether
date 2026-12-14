use super::{Preview, Value, collection::secret_name, json, scalar_to_string};
use crate::{Environment, Variable};
use std::collections::BTreeSet;

pub(super) fn parse(value: &Value) -> Result<Preview, String> {
    if value
        .get("_postman_variable_scope")
        .is_some_and(|scope| scope != "environment")
    {
        return Err("Only Postman environment scope is supported.".into());
    }
    let name = value["name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.contains(char::is_control))
        .ok_or("Expected a Postman environment name.")?;
    let rows = value["values"]
        .as_array()
        .ok_or("Expected a Postman environment values array.")?;
    let mut variables = Vec::new();
    let mut seen = BTreeSet::new();
    let mut warnings = BTreeSet::new();
    let credentials = BTreeSet::new();
    for row in rows {
        if row.get("enabled").is_some_and(|v| v != true) || row["disabled"] == true {
            warnings.insert("Disabled variables were skipped.".into());
            continue;
        }
        let key = row["key"].as_str().unwrap_or_default().trim();
        if key.is_empty()
            || key.contains(['{', '}'])
            || key.contains(char::is_control)
            || row["value"].is_object()
            || row["value"].is_array()
            || !seen.insert(key)
        {
            warnings.insert("Invalid or duplicate variables were skipped.".into());
            continue;
        }
        let secret = secret_name(key, &credentials)
            || row["type"]
                .as_str()
                .is_some_and(|t| t.eq_ignore_ascii_case("secret"));
        if secret {
            warnings.insert(
                "Secret values were cleared. Set them in Environments after import.".into(),
            );
        }
        variables.push(Variable {
            id: crate::id(),
            name: key.to_owned(),
            secret,
            value: if secret {
                String::new()
            } else {
                scalar_to_string(&row["value"])
            },
        });
    }
    if !rows.is_empty() && variables.is_empty() {
        return Err("No supported enabled environment variables found.".into());
    }
    Ok(Preview {
        environment: Some(Environment {
            name: name.to_owned(),
            variables,
        }),
        warnings: warnings.into_iter().collect(),
        ..Default::default()
    })
}

pub fn postman_environment(env: &Environment) -> String {
    let credentials = BTreeSet::new();
    let values: Vec<_> = env
        .variables
        .iter()
        .map(|v| {
            let secret = v.secret || secret_name(&v.name, &credentials);
            json!({
                "key": v.name, "enabled": true,
                "type": if secret { "secret" } else { "default" },
                "value": if secret { "" } else { &v.value }
            })
        })
        .collect();
    serde_json::to_string_pretty(&json!({
        "id": crate::id(), "name": env.name, "values": values,
        "_postman_variable_scope": "environment"
    }))
    .expect("JSON values are serializable")
}
