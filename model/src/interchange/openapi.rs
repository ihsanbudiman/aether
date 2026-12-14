//! Convert inline OpenAPI operations into an inert collection preview.
//! No document loader, reference resolution, or schema-driven code generation.
use super::{Preview, Value, collection::secret_name, safe_label, scalar_to_string, valid_header};
use crate::{Body, Request, Row};
use std::collections::{BTreeMap, BTreeSet};

const CREDENTIALS: &str =
    "Credential fields or unsafe examples were omitted. Configure authorization after import.";
const BASE: &str = "{{base_url}}";

#[derive(Default)]
struct Import {
    credentials: BTreeSet<String>,
    warnings: BTreeSet<&'static str>,
}

pub(super) fn parse(doc: &Value) -> Result<Preview, String> {
    let version = doc["openapi"].as_str().unwrap_or_default();
    if !version
        .strip_prefix("3.")
        .and_then(|v| v.split_once('.'))
        .is_some_and(|(minor, patch)| {
            [minor, patch]
                .iter()
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        })
    {
        return Err("Only OpenAPI 3.x JSON is supported. Check the openapi version.".into());
    }
    let paths = doc["paths"]
        .as_object()
        .ok_or("Expected an OpenAPI paths object.")?;
    let mut import = Import::default();
    import.warnings.insert("OpenAPI imports inline HTTP operations only. References ($ref), security settings, responses and callbacks are skipped. Review the source for private examples before importing.");
    if let Some(schemes) = doc["components"]["securitySchemes"].as_object() {
        for scheme in schemes.values() {
            if let Some(name) = scheme["name"].as_str() {
                import.credentials.insert(name.trim().to_ascii_lowercase());
            }
        }
    }
    let root = match doc["info"]["title"].as_str().unwrap_or_default().trim() {
        "" | "." | ".." => "OpenAPI".into(),
        title => safe_label(title).replace('/', "∕"),
    };
    let mut preview = Preview::default();
    preview.folders.push(root.clone());
    preview.folder_ids.insert(root.clone(), crate::id());
    // A shared server URL can be repeated for every operation.
    let base = import.server(doc, BASE);
    for (path, item) in paths {
        if path.starts_with("x-") {
            continue;
        }
        let Some(path_template) = path.strip_prefix('/').and_then(|p| template(p, |name| {
            import.warnings.insert("Path parameters use {{variables}}. Set their URL-encoded values before sending.");
            Some(format!("{{{{{name}}}}}"))
        })) else {
            import.warnings.insert("Invalid paths were skipped.");
            continue;
        };
        let Some(fields) = item.as_object() else {
            import.warnings.insert("Invalid path items were skipped.");
            continue;
        };
        let server = import.server(item, &base);
        for (key, op) in fields {
            if matches!(
                key.as_str(),
                "parameters" | "summary" | "description" | "servers" | "$ref"
            ) || key.starts_with("x-")
            {
                continue;
            }
            if !matches!(
                key.as_str(),
                "get" | "put" | "post" | "delete" | "options" | "head" | "patch" | "trace"
            ) || !op.is_object()
                || op.get("$ref").is_some()
            {
                import
                    .warnings
                    .insert("Unsupported methods or invalid operations were skipped.");
                continue;
            }
            if preview.requests.len() >= 2000 {
                return Err("Import up to 2,000 OpenAPI operations at once.".into());
            }
            let server = import.server(op, &server);
            if server.starts_with(BASE) {
                import.warnings.insert("Missing, relative or unsupported server URL. Set {{base_url}} to an HTTP(S) origin before sending.");
            }
            let method = key.to_ascii_uppercase();
            let name = [&op["summary"], &op["operationId"]]
                .into_iter()
                .filter_map(Value::as_str)
                .find(|s| !s.trim().is_empty())
                .map(safe_label)
                .unwrap_or_else(|| safe_label(&format!("{method} {path}")));
            let mut request = Request {
                folder: root.clone(),
                name,
                method,
                url: format!("{server}/{path_template}"),
                ..Default::default()
            };
            import.parameters(&mut request, item, op);
            if let Some(body) = op.get("requestBody") {
                import.body(&mut request, body);
            }
            preview.requests.push(request);
        }
    }
    if preview.requests.is_empty() {
        return Err("No supported inline HTTP operations found in OpenAPI paths. References are not resolved.".into());
    }
    preview.warnings = import.warnings.into_iter().map(str::to_owned).collect();
    Ok(preview)
}

// Convert single-brace OpenAPI templates once. Never accept embedded Rune
// expressions from the document or recursively substitute a default.
fn template(mut text: &str, mut replace: impl FnMut(&str) -> Option<String>) -> Option<String> {
    if text.contains(['?', '#', '\\']) || text.contains(char::is_control) {
        return None;
    }
    let mut out = String::new();
    while let Some((prefix, rest)) = text.split_once('{') {
        let (name, tail) = rest.split_once('}')?;
        if prefix.contains('}')
            || name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return None;
        }
        out.push_str(prefix);
        out.push_str(&replace(name)?);
        text = tail;
    }
    if text.contains('}') {
        return None;
    }
    out.push_str(text);
    Some(out)
}

impl Import {
    fn credential(&self, name: &str) -> bool {
        secret_name(&name.trim().to_ascii_lowercase(), &self.credentials)
    }

    fn server(&mut self, node: &Value, inherited: &str) -> String {
        let Some(servers) = node.get("servers") else {
            return inherited.into();
        };
        if servers.as_array().is_some_and(|v| v.len() > 1) {
            self.warnings
                .insert("Only the first server at each level was used.");
        }
        let server = &servers[0];
        let raw = server["url"]
            .as_str()
            .unwrap_or_default()
            .trim_end_matches('/');
        // Bound repeated substitutions and reject URL credentials, including
        // userinfo injected by a server variable or hidden in a relative URL.
        let mut remaining = 8192usize.saturating_sub(raw.len());
        let Some(url) = template(raw, |name| {
            let value = server["variables"][name]["default"].as_str()?;
            remaining = remaining.checked_sub(value.len())?;
            if self.credential(name)
                || value.contains(['{', '}', '?', '#', '\\'])
                || value.contains(char::is_control)
            {
                self.warnings.insert(CREDENTIALS);
                return None;
            }
            Some(value.into())
        }) else {
            return BASE.into();
        };
        let url = url.trim_end_matches('/');
        if url.contains('@') {
            self.warnings.insert(CREDENTIALS);
            return BASE.into();
        }
        if url.len() > 8192 || url.starts_with("//") {
            return BASE.into();
        }
        if url.starts_with('/') {
            return format!("{BASE}{url}");
        }
        if url::Url::parse(url)
            .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.has_host())
        {
            url.into()
        } else {
            BASE.into()
        }
    }

    fn parameters(&mut self, request: &mut Request, item: &Value, op: &Value) {
        let mut merged = BTreeMap::new();
        for node in [item, op] {
            let Some(parameters) = node.get("parameters") else {
                continue;
            };
            let Some(rows) = parameters.as_array() else {
                self.warnings
                    .insert("Invalid parameter lists were skipped.");
                continue;
            };
            for row in rows {
                let location = row["in"].as_str().unwrap_or_default();
                let name = row["name"].as_str().unwrap_or_default().trim();
                if location == "path" {
                    continue;
                }
                let header = location == "header";
                if (!header && location != "query")
                    || name.is_empty()
                    || name.contains(['{', '}'])
                    || name.contains(char::is_control)
                    || row.get("$ref").is_some()
                    || header
                        && (!valid_header(name, "")
                            || matches!(
                                name.to_ascii_lowercase().as_str(),
                                "host" | "content-length" | "transfer-encoding" | "content-type"
                            ))
                {
                    self.warnings
                        .insert("Cookie, managed header or unsupported parameters were skipped.");
                    continue;
                }
                // Operation parameters override path-level entries by (in, name).
                merged.insert(
                    (
                        header,
                        if header {
                            name.to_ascii_lowercase()
                        } else {
                            name.to_owned()
                        },
                    ),
                    (name, row),
                );
            }
        }
        for ((header, _), (name, parameter)) in merged {
            let sample = example(parameter);
            if self.credential(name)
                || self.unsafe_example(&parameter["schema"])
                || sample.is_some_and(|v| self.unsafe_example(v))
            {
                self.warnings.insert(CREDENTIALS);
                continue;
            }
            let value = sample.map(scalar_to_string).unwrap_or_default();
            if value.is_empty()
                || parameter.get("style").is_some()
                || parameter["allowReserved"] == true
            {
                self.warnings.insert("Review empty parameters and serialization. Only scalar examples and defaults are supported.");
            }
            let row = Row {
                key: name.to_owned(),
                enabled: parameter["required"] == true || !value.is_empty(),
                value,
                description: scalar_to_string(&parameter["description"]),
                raw: None,
            };
            if header {
                request.headers.push(row);
            } else {
                request.params.push(row);
            }
        }
        request.sync_url();
    }

    fn unsafe_example(&self, v: &Value) -> bool {
        match v {
            Value::Array(values) => values.iter().any(|v| self.unsafe_example(v)),
            Value::Object(map) => {
                v["format"] == "password"
                    || v["writeOnly"] == true
                    || map.iter().any(|(key, v)| {
                        self.credential(key) || key.contains("{{") || self.unsafe_example(v)
                    })
            }
            Value::String(s) => {
                s.contains("{{")
                    || s.contains(char::is_control)
                    || s.split_whitespace().next().is_some_and(|word| {
                        word.eq_ignore_ascii_case("bearer") || word.eq_ignore_ascii_case("basic")
                    })
                    || (s.contains("://")
                        && url::Url::parse(s).is_ok_and(|url| {
                            !url.username().is_empty()
                                || url.password().is_some()
                                || url.query_pairs().any(|(key, _)| self.credential(&key))
                        }))
            }
            _ => false,
        }
    }

    fn body(&mut self, request: &mut Request, body: &Value) {
        let content = body["content"].as_object();
        let Some((mime, media)) = content.and_then(|types| {
            types.get_key_value("application/json").or_else(|| {
                types.iter().find(|(mime, _)| {
                    mime.strip_prefix("application/").is_some_and(|subtype| {
                        subtype.ends_with("+json") && valid_header(subtype, "")
                    })
                })
            })
        }) else {
            self.warnings.insert(
                "Unsupported request bodies were omitted. Only inline JSON examples are imported.",
            );
            return;
        };
        if content.is_some_and(|types| types.len() > 1) || media.get("examples").is_some() {
            self.warnings
                .insert("Only one JSON media type and example per request were imported.");
        }
        let Some(sample) = example(media) else {
            self.warnings
                .insert("JSON request bodies without an inline example or default were omitted.");
            return;
        };
        if self.unsafe_example(sample) || self.unsafe_example(&media["schema"]) {
            self.warnings.insert(CREDENTIALS);
            return;
        }
        request.body_kind = Body::Json;
        request.body = sample.to_string();
        if mime != "application/json" {
            request.headers.push(Row {
                key: "Content-Type".into(),
                value: mime.clone(),
                enabled: true,
                ..Default::default()
            });
        }
    }
}

fn example(node: &Value) -> Option<&Value> {
    let schema = &node["schema"];
    node.get("example")
        .or_else(|| {
            node["examples"]
                .as_object()?
                .values()
                .find_map(|e| e.get("value"))
        })
        .or_else(|| schema.get("example"))
        .or_else(|| schema["examples"].as_array()?.first())
        .or_else(|| schema.get("default"))
}

#[cfg(test)]
mod tests {
    use crate::{Auth, Body, interchange::parse};
    use serde_json::{Value, json};

    #[test]
    fn server_precedence_templates_and_parameter_overrides() {
        let input = json!({
            "openapi": "3.0.3", "info": {"title": "Pet/Store"},
            "servers": [{"url": "https://{region}.test/{version}/", "variables": {
                "region": {"default":"east"}, "version":{"default":"v1"}
            }}, {"url": "https://unused.test"}],
            "paths": {
                "/pets/{id}": {
                    "parameters": [
                        {"name":"id","in":"path","required":true},
                        {"name":"X-Region","in":"header","example":"west"},
                        {"name":"q","in":"query","example":"old"}
                    ],
                    "get": {"operationId":"getPet", "summary":"Find pet", "parameters":[
                        {"name":"x-region","in":"header","schema":{"default":"north"}},
                        {"name":"q","in":"query","description":"Search","example":"a & b"},
                        {"name":"limit","in":"query","schema":{"type":"integer"}}
                    ]}
                },
                "/teams": {
                    "servers":[{"url":"/v2"}],
                    "head":{"operationId":"checkTeams"},
                    "trace":{"servers":[{"url":"https://other.test"}]}
                }
            }
        });
        let preview = parse(&input.to_string()).unwrap();
        assert_eq!(preview.folders, ["Pet∕Store"]);
        assert!(!preview.folder_ids["Pet∕Store"].is_empty());
        assert_eq!(preview.requests.len(), 3);
        let by_method = |method: &str| {
            preview
                .requests
                .iter()
                .find(|r| r.method == method)
                .unwrap()
        };
        let get = by_method("GET");
        assert_eq!(get.name, "Find pet");
        assert_eq!(get.url, "https://east.test/v1/pets/{{id}}?q=a+%26+b");
        assert_eq!(get.missing(&Default::default()), ["id"]);
        assert_eq!(get.headers.len(), 1);
        assert_eq!(get.headers[0].value, "north");
        assert!(get.headers[0].enabled);
        assert_eq!(get.params.len(), 2);
        assert!(!get.params[0].enabled);
        assert_eq!(get.params[1].description, "Search");
        assert_eq!(by_method("HEAD").name, "checkTeams");
        assert_eq!(by_method("HEAD").url, "{{base_url}}/v2/teams");
        assert_eq!(by_method("TRACE").name, "TRACE /teams");
        assert_eq!(by_method("TRACE").url, "https://other.test/teams");
        assert!(preview.warnings.iter().any(|w| w.contains("first server")));
    }

    #[test]
    fn json_request_examples_and_unsupported_content() {
        let input = json!({
            "openapi":"3.1.1", "paths":{"/pets":{
                "post":{"requestBody":{"content":{"application/json":{
                    "examples":{"sample":{"value":{"pet":"Pip"}}}
                }}}},
                "patch":{"requestBody":{"content":{"application/merge-patch+json":{
                    "schema":{"examples":[{"active":true}]}
                }}}},
                "put":{"requestBody":{"content":{"multipart/form-data":{}}}},
                "delete":{"requestBody":{"$ref":"file:///unknown"}},
                "options":{"requestBody":{"content":{"application/json":{"schema":{"type":"string"}}}}}
            }}
        });
        let preview = parse(&input.to_string()).unwrap();
        assert_eq!(preview.requests.len(), 5);
        for r in preview.requests {
            match r.method.as_str() {
                "POST" => {
                    assert_eq!(r.body_kind, Body::Json);
                    assert_eq!(
                        serde_json::from_str::<Value>(&r.body).unwrap(),
                        json!({"pet":"Pip"})
                    );
                }
                "PATCH" => {
                    assert_eq!(r.headers[0].value, "application/merge-patch+json");
                    assert_eq!(r.body, r#"{"active":true}"#);
                }
                _ => assert_eq!(r.body_kind, Body::None),
            }
        }
        assert!(
            preview
                .warnings
                .iter()
                .any(|w| w.contains("Unsupported request bodies"))
        );
        assert!(preview.warnings.iter().any(|w| w.contains("$ref")));
    }

    #[test]
    fn no_credentials_references_or_scripts_in_drafts_or_warnings() {
        let input = json!({
            "openapi":"3.1.0", "servers":[{"url":"https://user:PRIVATE@test.invalid"}],
            "components":{"securitySchemes":{"custom":{"type":"apiKey","name":"X-Special","in":"header"}}},
            "security":[{"custom":[]}],
            "paths":{
                "/secrets":{"$ref":"https://PRIVATE.invalid/spec"},
                "/login":{
                    "parameters":[
                        {"name":"x-special","in":"header","example":"PRIVATE"},
                        {"name":"Authorization","in":"header","example":"Bearer PRIVATE"},
                        {"name":"token","in":"query","schema":{"default":"PRIVATE"}},
                        {"name":"session","in":"cookie","example":"PRIVATE"},
                        {"name":"passcode","in":"query","schema":{"format":"password"},"example":"PRIVATE"},
                        {"name":"q","in":"query","example":"{{PRIVATE}}"},
                        {"name":"redirect","in":"query","example":"https://test.invalid?token=PRIVATE"},
                        {"name":"access","in":"header","example":"bearer PRIVATE"},
                        {"$ref":"#/components/parameters/PRIVATE"}
                    ],
                    "post":{"x-script":"PRIVATE", "requestBody":{"content":{"application/json":{
                        "example":{"accounts":[{"clientSecret":"PRIVATE"}]}
                    }}}, "responses":{"200":{"description":"PRIVATE"}}},
                    "get":{"servers":[{"url":"https://test.invalid/{api_key}","variables":{"api_key":{"default":"PRIVATE"}}}]}
                }
            }
        });
        let preview = parse(&input.to_string()).unwrap();
        assert_eq!(preview.requests.len(), 2);
        for r in preview.requests {
            assert_eq!(r.url, "{{base_url}}/login");
            assert_eq!(r.auth, Auth::None);
            assert!(r.unsafe_fields().is_empty());
            assert!(r.params.is_empty() && r.headers.is_empty() && r.body.is_empty());
            assert!(r.pre_script.is_empty() && r.post_script.is_empty());
            assert!(!serde_json::to_string(&r).unwrap().contains("PRIVATE"));
        }
        assert!(preview.examples.is_empty());
        assert!(preview.warnings.iter().any(|w| w.contains("Credential")));
        assert!(preview.warnings.iter().all(|w| !w.contains("PRIVATE")));
    }

    #[test]
    fn invalid_specs_fail_and_postman_items_keep_precedence() {
        assert!(parse("openapi: 3.1.0").unwrap_err().contains("YAML"));
        for doc in [
            json!({"swagger":"2.0","paths":{"/":{"get":{}}}}),
            json!({"openapi":"3.x","paths":{"/":{"get":{}}}}),
            json!({"openapi":"3.0.0","paths":[]}),
            json!({"openapi":"3.1.0","paths":{"/":{"$ref":"file:///never"}}}),
            json!({"openapi":"3.1.0","paths":{"/{{secret}}":{"post":{}}}}),
        ] {
            assert!(parse(&doc.to_string()).unwrap_err().contains("OpenAPI"));
        }
        let mixed = json!({"openapi":"3.1.0", "paths":{"/":{"delete":{}}},
            "item":[{"name":"Postman","request":{"url":"https://test.invalid"}}]});
        let preview = parse(&mixed.to_string()).unwrap();
        assert_eq!(preview.requests.len(), 1);
        assert_eq!(preview.requests[0].name, "Postman");
    }
}
