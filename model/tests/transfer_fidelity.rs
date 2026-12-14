use model::{
    Auth, Body, Workspace,
    interchange::{Preview, curl, parse, postman_with_examples, postman_workspace},
};
use serde_json::{Value, json};

fn workspace(p: Preview) -> Workspace {
    Workspace {
        requests: p.requests,
        folders: p.folders,
        folder_auth: p.folder_auth,
        folder_ids: p.folder_ids,
        folder_details: p.folder_details,
        ..Default::default()
    }
}

fn named() -> Workspace {
    let collection = json!({
        "info":{"_postman_id":"root-42","name":"Store","description":{"content":"Root docs"}},
        "variable":[{"key":"host","value":"https://example.test"},{"key":"private","value":"do-not-store"},
                    {"key":"hidden","type":"secret","value":"do-not-store"},{"key":"token","value":"do-not-store"}],
        "auth":{"type":"bearer","bearer":[{"key":"token","value":"{{private}}"}]},
        "item":[
            {"id":"child-42","name":"Orders","description":"Order docs","item":[
                {"name":"List","id":"list-42","request":{"description":"List docs","url":"{{host}}/orders"}},
                {"name":"Public","id":"public-42","request":{"url":"{{host}}/public","auth":{"type":"noauth"}}}
            ]},
            {"name":"Disabled","auth":{"type":"noauth"},"item":[{"name":"Ping","request":"{{host}}/ping"}]},
            {"id":"empty-42","name":"Empty","item":[]}
        ]
    });
    let preview = parse(&collection.to_string()).unwrap();
    assert!(!preview.warnings.join(" ").contains("do-not-store"));
    workspace(preview)
}

#[test]
fn named_root_preserves_ids_descriptions_and_explicit_no_auth() {
    let original = named();
    let output = postman_workspace(&original, None);
    assert!(!output.contains("do-not-store"));
    let ws = workspace(parse(&output).unwrap());
    assert_eq!(ws.folder_ids, original.folder_ids);
    assert_eq!(ws.folder_ids["Store"], "root-42");
    assert_eq!(ws.folder_ids["Store/Empty"], "empty-42");
    assert_eq!(ws.folder_details["Store"].description, "Root docs");
    assert_eq!(ws.folder_details["Store/Orders"].description, "Order docs");
    assert_eq!(
        ws.folder_details["Store"].variables,
        [("host".into(), "https://example.test".into())]
    );
    let request = ws.requests.iter().find(|r| r.id == "list-42").unwrap();
    assert_eq!(request.description, "List docs");
    assert_eq!(request.auth, Auth::Inherit);
    assert_eq!(
        ws.inherited_auth(&request.folder).unwrap().1.value,
        "{{private}}"
    );
    assert_eq!(
        ws.requests
            .iter()
            .find(|r| r.id == "public-42")
            .unwrap()
            .auth,
        Auth::None
    );
    assert_eq!(ws.folder_auth["Store/Disabled"].scheme, Auth::None);
    assert_eq!(
        ws.requests.iter().find(|r| r.name == "Ping").unwrap().auth,
        Auth::Inherit
    );
}

#[test]
fn subtree_promotes_effective_settings_and_multi_root_does_not_add_a_wrapper() {
    let mut ws = named();
    ws.folders.push("Other".into());
    ws.folder_ids.insert("Other".into(), "other-42".into());
    let out = postman_workspace(&ws, Some("Store/Orders"));
    let selected = parse(&out).unwrap();
    assert_eq!(selected.folders, ["Orders"]);
    assert_eq!(selected.folder_ids["Orders"], "child-42");
    assert_eq!(selected.folder_details["Orders"].description, "Order docs");
    assert_eq!(selected.folder_details["Orders"].variables[0].0, "host");
    assert_eq!(selected.folder_auth["Orders"].scheme, Auth::Bearer);
    assert_eq!(selected.requests.len(), 2);
    assert!(selected.requests.iter().all(|r| r.folder == "Orders"));

    let all = parse(&postman_workspace(&ws, None)).unwrap();
    assert_eq!(all.folder_ids, ws.folder_ids);
    assert_eq!(all.folder_auth, ws.folder_auth);
    assert_eq!(
        all.folder_details["Store"].variables,
        ws.folder_details["Store"].variables
    );
    let empty = parse(&postman_workspace(&ws, Some("Other"))).unwrap();
    assert_eq!(empty.folders, ["Other"]);
    assert!(empty.requests.is_empty());
}

#[test]
fn duplicate_names_and_ids_never_merge_or_overwrite_nodes() {
    let p = parse(
        &json!({
            "info":{"name":"Store","_postman_id":"a"},
            "item":[{"id":"a","name":"a/b","item":[]},{"id":"b","name":"a/b","item":[]},
            {"id":"b","name":"Get","request":"https://example.test"}]
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(p.folders, ["Store", "Store/a∕b", "Store/a∕b (2)"]);
    assert_ne!(p.folder_ids["Store/a∕b"], "a");
    assert_ne!(p.requests[0].id, "b");
    assert!(!p.warnings.is_empty());
}

#[test]
fn examples_are_response_only_and_keep_duplicate_safe_headers() {
    let response = json!({"name":"Example","status":"OK","code":200,"body":"payload",
         "header":[{"key":"Content-Type","value":"text/plain"},{"key":"X","value":"one"},
         {"key":"X","value":"two"},{"key":"Set-Cookie","value":"private-1"},
         {"key":"Authorization","value":"private-2"},{"key":"X-Split","value":"private-3\r\n"}],
         "cookie":[{"name":"session","value":"private-4"}],
         "originalRequest":{"body":{"raw":"private-5"}}});
    let mut ws = named();
    let raw = postman_with_examples(
        &ws,
        None,
        &[("list-42".to_string(), vec![response.clone()])].into(),
    );
    assert!(!raw.contains("private-"));
    let p = parse(&raw).unwrap();
    let saved = &p.examples["list-42"][0];
    assert_eq!(saved["header"].as_array().unwrap().len(), 3);
    assert_eq!(saved["body"], "payload");
    assert_eq!(saved["code"], 200);
    assert!(saved.get("originalRequest").is_none());
    let mut postman: Value =
        serde_json::from_str(&postman_workspace(&ws, Some("Store/Orders"))).unwrap();
    postman["item"][0]["response"] = json!([response,{"body":"no code"}]);
    let p = parse(&postman.to_string()).unwrap();
    assert_eq!(p.examples["list-42"], vec![saved.clone()]);
    assert!(!p.warnings.join(" ").contains("private-"));
    ws.requests.clear();
    assert!(!postman_with_examples(&ws, None, &p.examples).contains("payload"));
}

#[test]
fn form_metadata_survives_and_local_paths_never_cross_the_boundary() {
    let input = json!({"info":{"name":"Uploads"},"item":[
        {"name":"Text","request":{"url":"https://example.test","method":"POST","body":{"mode":"urlencoded",
                "urlencoded":[{"key":"a","value":"1"},{"key":"a","value":"2","disabled":true},{"key":"password","value":"secret-1"}]}}},
        {"name":"Mixed","request":{"url":"https://example.test","method":"POST","body":{"mode":"formdata",
                "formdata":[{"key":"note","type":"text","value":"@text","contentType":"text/plain"},
                {"key":"upload","type":"file","src":"/private/path"},
                {"key":"note","value":"etc","disabled":true},{"key":"token","value":"secret-2"}]}}},
        {"name":"Binary","request":{"url":"https://example.test","method":"POST","body":{"mode":"file","file":{"src":"/private/body"}}}}
    ]});
    let mut ws = workspace(parse(&input.to_string()).unwrap());
    assert_eq!(ws.requests[1].parts[1].value, "");
    assert!(!ws.requests[1].parts[1].enabled);
    assert!(ws.requests[2].file_path.is_empty());
    ws.requests[1].parts[1].value = "/private/new".into();
    ws.requests[1].parts[1].enabled = true;
    ws.requests[2].file_path = "/private/new-body".into();
    let out = postman_workspace(&ws, None);
    assert!(!out.contains("/private/"));
    assert!(!out.contains("secret-"));
    let requests = parse(&out).unwrap().requests;
    assert_eq!(requests[0].body, "a=1");
    assert_eq!(requests[0].parts.len(), 2);
    assert!(!requests[0].parts[1].enabled);
    assert_eq!(requests[1].body_kind, Body::Multipart);
    assert_eq!(requests[1].parts.len(), 3);
    assert_eq!(requests[1].parts[0].value, "@text");
    assert_eq!(requests[1].parts[0].content_type, "text/plain");
    assert!(requests[1].parts[1].file);
    assert!(!requests[1].parts[1].enabled);
    assert!(!requests[1].parts[2].enabled);
    assert_eq!(requests[2].body_kind, Body::Binary);
    assert!(requests[2].file_path.is_empty());
    assert!(curl(&ws.requests[1]).starts_with("# "));
    assert!(curl(&ws.requests[2]).starts_with("# "));
}

#[test]
fn unsupported_folder_auth_blocks_inheritance_and_duplicate_custom_keys_are_removed() {
    let input = json!({"info":{"name":"Tree"},"auth":{"type":"apikey","apikey":[{"key":"key","value":"x-private"},
        {"key":"value","value":"{{credential}}"},{"key":"in","value":"query"}]},
        "item":[{"name":"Parent","request":"https://example.test/data?x-private=do-not-store&a=1"},
            {"name":"Child","auth":{"type":"oauth2"},"item":[{"name":"Get","request":"https://example.test"}]},
            {"name":"Literal","auth":{"type":"bearer","bearer":[{"key":"token","value":"do-not-store"}]},"item":[]}]});
    let p = parse(&input.to_string()).unwrap();
    assert_eq!(p.folder_auth["Tree/Child"].scheme, Auth::None);
    assert_eq!(p.folder_auth["Tree/Literal"].scheme, Auth::None);
    assert_eq!(p.requests[0].url, "https://example.test/data?a=1");
    assert!(!p.warnings.join(" ").contains("do-not-store"));
    assert!(!postman_workspace(&workspace(p), None).contains("do-not-store"));
}

#[test]
fn curl_text_multipart_is_literal_and_rejects_file_references() {
    let p = parse("curl -F note=plain --form-string 'note=@text' https://example.test").unwrap();
    let r = &p.requests[0];
    assert_eq!(r.method, "POST");
    assert_eq!(r.body_kind, Body::Multipart);
    assert_eq!(r.parts[1].value, "@text");
    let output = curl(r);
    assert_eq!(parse(&output).unwrap().requests[0].parts, r.parts);
    assert!(parse("curl -F note=@file https://example.test").is_err());
    assert!(parse("curl -F note=plain -d data https://example.test").is_err());
}

#[test]
fn enabled_query_rows_preserve_raw_encoding_around_disabled_rows() {
    let input = json!({"info":{"name":"Tree"},"item":[{"name":"Query","request":{"url":{
        "raw":"https://example.test/?q=a%20b&flag&q=%2f","query":[
            {"key":"q","value":"a b"},{"key":"q","value":"off","disabled":true},
            {"key":"flag","value":""},{"key":"q","value":"/"}]}}}]});
    let ws = workspace(parse(&input.to_string()).unwrap());
    let p = parse(&postman_workspace(&ws, None)).unwrap();
    assert_eq!(
        p.requests[0].url,
        "https://example.test/?q=a%20b&flag&q=%2f"
    );
    assert!(!p.requests[0].params[1].enabled);
}

#[test]
fn raw_form_and_blocked_parent_api_keys_cannot_leak_credentials() {
    let p =
        parse("curl -d 'a=1&pass%77ord=never-copy&token={{ref}}' https://example.test").unwrap();
    assert_eq!(p.requests[0].body, "a=1&token={{ref}}");
    let mut r = p.requests[0].clone();
    r.body.push_str("&password=never-copy");
    assert!(!curl(&r).contains("never-copy"));
    let input = json!({"info":{"name":"Tree"},"auth":{"type":"apikey","apikey":[{"key":"key","value":"custom"},
        {"key":"value","value":"never-copy"},{"key":"in","value":"query"}]},
        "item":[{"name":"Nested","request":"https://example.test/data?custom=never-copy"}]});
    let preview = parse(&input.to_string()).unwrap();
    assert_eq!(preview.requests[0].url, "https://example.test/data");
    assert_eq!(preview.folder_auth["Tree"].scheme, Auth::None);
}

#[test]
fn postman_structured_urls_round_trip_without_raw() {
    for (url, expected) in [
        (
            json!({"protocol":"http","host":["localhost"],"port":"8080","path":["a","","b",""],"hash":"top","query":[{"key":"x","value":"1"}]}),
            "http://localhost:8080/a//b/?x=1#top",
        ),
        (
            json!({"host":["{{base_url}}"],"path":["users",""]}),
            "{{base_url}}/users/",
        ),
        (
            json!({"protocol":"https","host":["[::1]"],"port":"9090","path":["test"]}),
            "https://[::1]:9090/test",
        ),
    ] {
        let input = json!({"info":{"name":"Demo"},"item":[{"name":"Fetch","request":{"method":"GET","url":url}}]});
        let ws = workspace(parse(&input.to_string()).unwrap());
        assert_eq!(ws.requests[0].url, expected);
        let output: Value = serde_json::from_str(&postman_workspace(&ws, None)).unwrap();
        let exported = &output["item"][0]["request"]["url"];
        assert_eq!(exported["raw"], expected);
        for (key, value) in url.as_object().unwrap() {
            assert_eq!(&exported[key], value);
        }
    }
}

#[test]
fn environment_round_trip_clears_secrets_and_skips_disabled_or_invalid_rows() {
    use model::interchange::postman_environment;
    let input = json!({"name":"Dev","_postman_variable_scope":"environment","values":[
        {"key":"base_url","value":"https://api.test","type":"default","enabled":true},
        {"key":"private","value":"never-copy","type":"secret"},
        {"key":"api_token","value":"never-copy"},
        {"key":"base_url","value":"duplicate"},
        {"key":"off","value":"disabled","enabled":false},
        {"key":"{{bad}}","value":"invalid"},
        {"key":"limit","value":5}
    ]});
    let preview = parse(&input.to_string()).unwrap();
    assert!(!preview.warnings.is_empty());
    assert!(!preview.warnings.join(" ").contains("never-copy"));
    let mut env = preview.environment.unwrap();
    assert_eq!(env.variables.len(), 4);
    assert_eq!(env.variables[0].value, "https://api.test");
    assert_eq!(env.variables[3].value, "5");
    for v in &mut env.variables[1..3] {
        assert!(v.secret && v.value.is_empty());
        v.value = "never-copy".into();
    }
    env.variables[2].secret = false;
    let output = postman_environment(&env);
    assert!(!output.contains("never-copy"));
    let data: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(data["_postman_variable_scope"], "environment");
    assert_eq!(
        data["values"][1],
        json!({"key":"private","value":"","type":"secret","enabled":true})
    );
    let imported = parse(&output).unwrap().environment.unwrap();
    assert_eq!(imported.name, "Dev");
    assert_ne!(imported.variables[0].id, env.variables[0].id);
    assert_eq!(imported.variables[0].value, env.variables[0].value);
}

#[test]
fn reject_invalid_environments_and_other_postman_scopes() {
    for input in [
        json!({"name":"Dev","values":{}}),
        json!({"name":"Dev","values":[],"_postman_variable_scope":"globals"}),
        json!({"values":[]}),
        json!({"name":"Dev","values":[{"key":"bad","value":{}}]}),
    ] {
        assert!(parse(&input.to_string()).is_err());
    }
}
