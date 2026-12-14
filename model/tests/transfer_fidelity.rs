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

#[test]
fn custom_methods_survive_both_transfer_formats_verbatim() {
    for method in ["Search.v2", "Very-Long-Custom-Method-Name", "M+SEARCH"] {
        let r = model::Request {
            url: "https://example.test/".into(),
            method: method.into(),
            ..Default::default()
        };
        let command = curl(&r);
        let ws = Workspace {
            requests: vec![r],
            ..Default::default()
        };
        for output in [command, postman_workspace(&ws, None)] {
            assert_eq!(parse(&output).unwrap().requests[0].method, method);
        }
    }
}

#[test]
fn declared_raw_forms_strip_literals_and_withhold_credential_variables() {
    let input = json!({"info":{"name":"Login"},
        "variable":[{"key":"pin","value":"private-value"},{"key":"page","value":"2"}],
        "item":[{"name":"Login","request":{"url":"https://example.test","method":"POST",
            "header":[{"key":"Content-Type","value":"Application/X-WWW-Form-Urlencoded; charset=UTF-8"}],
            "body":{"mode":"raw","raw":"pass%77ord=private-literal&token={{pin}}&q=a%20b"}}}]});
    let p = parse(&input.to_string()).unwrap();
    assert_eq!(p.requests[0].body_kind, Body::Form);
    assert_eq!(p.requests[0].body, "token={{pin}}&q=a%20b");
    assert!(!p.warnings.join(" ").contains("private-"));
    let mut ws = workspace(p);
    assert_eq!(
        ws.folder_details["Login"].variables,
        [("page".into(), "2".into())]
    );
    ws.folder_details
        .get_mut("Login")
        .unwrap()
        .variables
        .push(("pin".into(), "private-value".into()));
    let output = postman_workspace(&ws, None);
    assert!(!output.contains("private-"));
    let imported = parse(&output).unwrap();
    assert_eq!(imported.requests[0].body, "token={{pin}}&q=a+b");
}

#[test]
fn templated_authorization_headers_keep_their_wire_format() {
    for value in ["Basic {{encoded}}", "{{authorization}}"] {
        let input = format!("curl https://example.test -H 'Authorization: {value}'");
        let p = parse(&input).unwrap();
        let r = &p.requests[0];
        assert_eq!(r.auth, Auth::None);
        assert_eq!(r.headers[0].value, value);
        let output = postman_workspace(&workspace(p), None);
        let back = parse(&output).unwrap();
        assert_eq!(back.requests[0].auth, Auth::None);
        assert_eq!(back.requests[0].headers[0].value, value);
        assert!(curl(&back.requests[0]).contains(&format!("Authorization: {value}")));
    }
}

#[test]
fn duplicate_folder_suffixes_skip_existing_names_in_order() {
    let mut items = vec![json!({"name":"A (2)","item":[]})];
    items.extend((0..3000).map(|_| json!({"name":"A","item":[]})));
    let input = json!({"info":{"name":"Root"},"item":items}).to_string();
    let p = parse(&input).unwrap();
    assert_eq!(p.folders[2], "Root/A");
    assert_eq!(p.folders[3], "Root/A (3)");
    assert_eq!(p.folders.last().unwrap(), "Root/A (3001)");
    assert_eq!(p.folder_ids.len(), p.folders.len());
}

#[test]
fn incomplete_urlencoded_bodies_are_omitted_with_a_warning() {
    for body in [
        json!({"mode":"urlencoded"}),
        json!({"mode":"urlencoded","urlencoded":false}),
    ] {
        let input = json!({"info":{"name":"Forms"},"item":[{"name":"Incomplete","request":{
            "method":"POST","url":"https://example.test","body":body}}]});
        let p = parse(&input.to_string()).unwrap();
        assert_eq!(p.requests[0].body_kind, Body::None);
        assert!(p.warnings.iter().any(|w| w.contains("URL-encoded")));
    }
}

#[test]
fn raw_editor_form_credentials_are_removed_before_recovery_or_export() {
    let mut r = model::Request {
        url: "https://example.test/".into(),
        body_kind: Body::Raw,
        body: "pass%77ord=private-literal&x=%2f".into(),
        headers: vec![model::Row {
            key: "Content-Type".into(),
            value: "application/x-www-form-urlencoded; charset=utf-8".into(),
            enabled: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    assert_eq!(r.unsafe_fields(), ["Form credential"]);
    assert_eq!(r.recovery_copy().body, "x=%2f");
    assert!(!curl(&r).contains("private-literal"));
    r.headers[0].enabled = false;
    assert!(r.unsafe_fields().is_empty());
    assert_eq!(r.recovery_copy().body, r.body);
}

#[test]
fn structured_query_templates_resolve_the_original_variable_name() {
    let input = json!({"info":{"name":"Search"},"item":[{"name":"Query","request":{"url":{
    "raw":"https://example.test/find","query":[
        {"key":"q","value":"a & {{ café id }}!"},{"key":"flag","value":"{{disabled}}","disabled":true}
    ]}}}]});
    let ws = workspace(parse(&input.to_string()).unwrap());
    let p = parse(&postman_workspace(&ws, None)).unwrap();
    let r = &p.requests[0];
    assert_eq!(r.missing(&Default::default()), ["café id"]);
    let vars = [("café id".into(), "42".into())].into();
    assert_eq!(
        model::expand(&r.url, &vars).unwrap(),
        "https://example.test/find?q=a+%26+42%21"
    );
}

#[test]
fn postman_already_encoded_query_values_are_not_encoded_twice() {
    let input = json!({"info":{"name":"Search"},"item":[{"name":"Query","request":{"url":{
    "raw":"https://example.test/find?sort%5B%5D=a%2Fb&q=tea+time&%74oken=private-value&override=old","query":[
        {"key":"sort%5B%5D","value":"a%2Fb"},{"key":"q","value":"tea+time"},
        {"key":"%74oken","value":"private-value"},{"key":"override","value":"new"}
    ]}}}]});
    let ws = workspace(parse(&input.to_string()).unwrap());
    assert_eq!(
        ws.requests[0].url,
        "https://example.test/find?sort%5B%5D=a%2Fb&q=tea+time&override=new"
    );
    assert_eq!(ws.requests[0].params[0].key, "sort[]");
    assert_eq!(ws.requests[0].params[0].value, "a/b");
    let output = postman_workspace(&ws, None);
    assert!(!output.contains("private-value"));
    assert_eq!(parse(&output).unwrap().requests[0].url, ws.requests[0].url);
}

#[test]
fn dropped_manual_authorization_never_activates_parent_credentials() {
    let input = json!({"info":{"name":"Accounts"},
        "variable":[{"key":"pin","value":"private-literal"}],
        "auth":{"type":"bearer","bearer":[{"key":"token","value":"{{parent}}"}]},
        "item":[{"name":"Manual","request":{"url":"https://example.test",
            "header":[{"key":"Authorization","value":"Custom {{pin}}"}]}}]});
    let p = parse(&input.to_string()).unwrap();
    assert!(p.warnings.iter().any(|w| w.contains("Authorization")));
    assert!(!p.warnings.join(" ").contains("private-literal"));
    let ws = workspace(p);
    let mut request = ws.requests[0].clone();
    ws.resolve_auth(&mut request);
    assert_eq!(request.auth, Auth::None);
    assert!(request.headers.is_empty());
    let saved = postman_workspace(&ws, None);
    assert!(!saved.contains("private-literal"));
    assert_eq!(parse(&saved).unwrap().requests[0].auth, Auth::None);
}

#[test]
fn manual_auth_does_not_keep_managed_credentials_in_drafts_or_exports() {
    for location in ["header", "query"] {
        let mut request = json!({
            "url":"https://example.test/items?keep=42",
            "header":[{"key":"Authorization","value":"Custom {{pin}}"}]
        });
        if location == "header" {
            request["header"].as_array_mut().unwrap().extend([
                json!({"key":"x-team","value":"literal-fixture"}),
                json!({"key":"X-Team","value":"{{child}}","disabled":true}),
            ]);
        } else {
            request["url"] =
                json!("https://example.test/items?keep=42&X-Team=literal-fixture&X-Team={{child}}");
        }
        let input = json!({"info":{"name":"Accounts"},
            "variable":[{"key":"child","value":"variable-fixture"},{"key":"pin","value":"override-fixture"}],
            "auth":{"type":"apikey","apikey":[{"key":"key","value":"X-Team"},
                {"key":"value","value":"{{parent}}"},{"key":"in","value":location}]},
            "item":[{"name":"Manual","request":request}]});
        let preview = parse(&input.to_string()).unwrap();
        let r = &preview.requests[0];
        assert_eq!(r.auth, Auth::None);
        assert!(r.headers.is_empty());
        assert_eq!(r.url, "https://example.test/items?keep=42");
        assert!(!preview.warnings.join(" ").contains("-fixture"));
        let export = postman_workspace(&workspace(preview), None);
        assert!(!export.contains("-fixture"));
    }
}

#[test]
fn form_credentials_with_reserved_characters_in_the_reference_are_withheld() {
    for key in ["a+b", "a%2Bb", "a&b", "a=b#x", "é query"] {
        let reference = format!("{{{{{key}}}}}");
        let input = json!({"info":{"name":"Forms"},
            "variable":[{"key":key,"value":"fixture-private"}],
            "item":[{"name":"Form","request":{"method":"POST","url":"https://example.test/",
                "header":[{"key":"Content-Type","value":"application/x-www-form-urlencoded"}],
                "body":{"mode":"raw","raw":format!("note=a+b&password={reference}")}}}]});
        let ws = workspace(parse(&input.to_string()).unwrap());
        let output = postman_workspace(&ws, None);
        assert!(!output.contains("fixture-private"), "{key}");
        assert!(output.contains(&reference), "{key}");
        let r = &parse(&output).unwrap().requests[0];
        assert_eq!(r.missing(&Default::default()), [key]);
        assert_eq!(r.body, format!("note=a+b&password={reference}"));
    }
}

#[test]
fn malformed_templates_do_not_hide_credentials_or_echo_their_contents() {
    let damaged = "x={{oops&password=fixture-private&next={{ok}}";
    let mut request = model::Request {
        body_kind: Body::Form,
        body: damaged.into(),
        ..Default::default()
    };
    request.set_url(format!("https://example.test/?{damaged}"));
    assert!(
        request
            .unsafe_fields()
            .iter()
            .any(|name| name == "Form credential")
    );
    assert!(
        request
            .unsafe_fields()
            .iter()
            .any(|name| name == "URL credentials")
    );
    assert!(
        !request
            .missing(&Default::default())
            .join(" ")
            .contains("fixture-private")
    );
    for result in [
        model::expand_url(&request.url, &Default::default()),
        model::expand_form(damaged, &Default::default()),
        model::expand(damaged, &Default::default()),
    ] {
        assert_eq!(result.unwrap_err(), "Invalid variable reference");
    }
    let copy = request.recovery_copy();
    assert_eq!(copy.body, "x={{oops&next={{ok}}");
    assert!(!copy.url.contains("fixture-private"));
    assert!(!curl(&request).contains("fixture-private"));
    let input =
        json!({"info":{"name":"Broken"},"item":[{"name":"Query","request":{"url":request.url}}]});
    let preview = parse(&input.to_string()).unwrap();
    assert!(!preview.warnings.join(" ").contains("fixture-private"));
    assert!(!postman_workspace(&workspace(preview), None).contains("fixture-private"));
}

#[test]
fn explicit_noauth_removes_parent_keys_on_both_import_and_independent_export() {
    for location in ["header", "query"] {
        let mut request = json!({"url":"https://example.test/?keep=1","auth":{"type":"noauth"},
            "header":[{"key":"Authorization","value":"Custom {{pin}}"}]});
        if location == "header" {
            request["header"]
                .as_array_mut()
                .unwrap()
                .push(json!({"key":"x-team","value":"fixture-private"}));
        } else {
            request["url"] = json!("https://example.test/?keep=1&X-Team=fixture-private");
        }
        let input = json!({"info":{"name":"Accounts"},
            "auth":{"type":"apikey","apikey":{"key":"X-Team","value":"{{parent}}","in":location}},
            "item":[{"name":"Public","request":request}]});
        let mut ws = workspace(parse(&input.to_string()).unwrap());
        let mut r = ws.requests[0].clone();
        ws.resolve_auth(&mut r);
        assert_eq!(r.auth, Auth::None);
        assert!(r.headers.is_empty());
        assert_eq!(r.url, "https://example.test/?keep=1");
        // Reintroduce a duplicate as a local edit to exercise export independently.
        if location == "header" {
            r.headers.push(model::Row {
                key: "X-Team".into(),
                value: "fixture-private".into(),
                enabled: true,
                ..Default::default()
            });
        } else {
            r.set_url("https://example.test/?keep=1&X-Team=fixture-private".into());
        }
        ws.requests[0] = r;
        let output = postman_workspace(&ws, None);
        assert!(!output.contains("fixture-private"));
        assert_eq!(parse(&output).unwrap().requests[0].auth, Auth::None);
    }
}

#[test]
fn mixed_form_credentials_withhold_references_before_literal_removal() {
    for mode in ["urlencoded", "formdata"] {
        let input = json!({"info":{"name":"Forms"},
            "variable":[{"key":"one","value":"fixture-private"},{"key":"two","value":"fixture-private"}],
            "item":[{"name":"Mixed","request":{"method":"POST","url":"https://example.test/",
                "body":{"mode":mode,(mode):[
                    {"key":"password","value":"prefix{{one}}"},
                    {"key":"password","value":"{{two}}suffix","disabled":true},
                    {"key":"note","value":"hello"}]}}}]});
        let ws = workspace(parse(&input.to_string()).unwrap());
        assert!(ws.vars_for("Forms").is_empty());
        assert_eq!(ws.requests[0].parts.len(), 1);
        assert_eq!(ws.requests[0].parts[0].name, "note");
        let output = postman_workspace(&ws, None);
        for omitted in ["fixture-private", "prefix", "suffix"] {
            assert!(!output.contains(omitted));
        }
    }
}

#[test]
fn disabled_raw_query_rows_do_not_shift_encoded_credentials_or_templates() {
    for prefix in ["", "q=off&", "q=old&"] {
        let input = json!({"info":{"name":"Search"},"item":[{"name":"Query","request":{"url":{
            "raw":format!("https://example.test/?{prefix}%74oken=fixture-private&flag&q=%7B%7Btag%7D%7D&literal=%7B%7Btag%7D%7D&sort%5B%5D=a%2fb"),
            "query":[{"key":"q","value":"off","disabled":true},
                {"key":"%74oken","value":"fixture-private"},{"key":"flag","value":""},
                {"key":"q","value":"{{tag}}"},{"key":"literal","value":"%7B%7Btag%7D%7D"},
                {"key":"sort%5B%5D","value":"a%2fb"}]
        }}}]});
        let ws = workspace(parse(&input.to_string()).unwrap());
        let output = postman_workspace(&ws, None);
        assert!(!output.contains("fixture-private"));
        let second = parse(&output).unwrap();
        for r in [&ws.requests[0], &second.requests[0]] {
            assert!(!r.params[0].enabled);
            assert_eq!(r.missing(&Default::default()), ["tag"]);
            let vars = [("tag".into(), "a+b&c".into())].into();
            assert_eq!(
                model::expand_url(&r.url, &vars).unwrap(),
                "https://example.test/?flag&q=a%2Bb%26c&literal=%7B%7Btag%7D%7D&sort%5B%5D=a%2fb"
            );
        }
    }
}

#[test]
fn restoring_a_query_template_keeps_the_other_column_literal() {
    let input = json!({"info":{"name":"Search"},"item":[{"name":"Query","request":{"url":{
        "raw":"https://example.test/?%7B%7Bfield%7D%7D=%7B%7Bliteral%7D%7D&%7B%7Bliteral%7D%7D=%7B%7Btag%7D%7D",
        "query":[{"key":"{{field}}","value":"%7B%7Bliteral%7D%7D"},
                 {"key":"%7B%7Bliteral%7D%7D","value":"{{tag}}"}]
    }}}]});
    let ws = workspace(parse(&input.to_string()).unwrap());
    let second = parse(&postman_workspace(&ws, None)).unwrap();
    for r in [&ws.requests[0], &second.requests[0]] {
        assert_eq!(r.missing(&Default::default()), ["field", "tag"]);
        assert_eq!(
            r.url,
            "https://example.test/?{{field}}=%7B%7Bliteral%7D%7D&%7B%7Bliteral%7D%7D={{tag}}"
        );
    }
}

#[test]
fn ancestor_keys_are_scrubbed_even_when_a_folder_stops_inheritance() {
    let input = json!({"info":{"name":"Accounts"},
    "variable":[{"key":"child","value":"fixture-private"}],
    "auth":{"type":"apikey","apikey":{"key":"X-Team","value":"{{parent}}","in":"header"}},
    "item":[{"name":"Team","auth":{"type":"apikey","apikey":{"key":"ticket","value":"{{other}}","in":"query"}},
      "item":[{"name":"Public","auth":{"type":"noauth"},"item":[{"name":"Ping","request":{
        "url":{"raw":"https://example.test/?Ticket=public&X-Team=public","query":[
            {"key":"Ticket","value":"public"},{"key":"X-Team","value":"public"},
            {"key":"%74icket","value":"fixture-private"}]},
        "header":[{"key":"x-team","value":"fixture-private"},{"key":"X-Team","value":"{{child}}","disabled":true},
                  {"key":"ticket","value":"public"}]
      }}]}]}]});
    let mut ws = workspace(parse(&input.to_string()).unwrap());
    assert!(ws.vars_for("Accounts").is_empty());
    let mut r = ws.requests[0].clone();
    ws.resolve_auth(&mut r);
    assert_eq!(r.auth, Auth::None);
    assert_eq!(r.headers.len(), 1);
    assert_eq!(r.headers[0].key, "ticket");
    assert_eq!(r.url, "https://example.test/?Ticket=public&X-Team=public");

    // Exercise export independently of the import scrubber.
    let r = &mut ws.requests[0];
    r.headers.push(model::Row {
        key: "X-Team".into(),
        value: "fixture-private".into(),
        enabled: true,
        ..Default::default()
    });
    r.set_url("https://example.test/?ticket=fixture-private&Ticket=public".into());
    for output in [
        postman_workspace(&ws, Some("Accounts/Team/Public")),
        model::interchange::curl_for_workspace(&ws, &ws.requests[0]),
    ] {
        assert!(!output.contains("fixture-private"));
        assert!(output.contains("Ticket=public"));
    }
}

#[test]
fn discarded_credentials_withhold_variables_from_sibling_requests() {
    let input = json!({"info":{"name":"Accounts"},
        "variable":[{"key":"pin","value":"fixture-private"},{"key":"login","value":"fixture-private"},
                    {"key":"passcode","value":"fixture-private"},{"key":"client","value":"fixture-private"},
                    {"key":"scope","value":"public"}],
        "auth":{"type":"oauth2","oauth2":{"clientSecret":"{{client}}","scope":"{{scope}}"}},
        "item":[{"name":"OAuth","request":{"url":"https://example.test/",
            "auth":{"type":"oauth2","oauth2":[{"key":"accessToken","value":"{{pin}}"}]}}},
            {"name":"Bearer","request":{"url":"https://{{login}}:{{passcode}}@example.test/",
                "auth":{"type":"bearer","bearer":{"token":"{{other}}"}}}},
            {"name":"Sibling","request":{"url":"https://example.test/?debug={{pin}}-{{login}}-{{passcode}}-{{client}}"}}]});
    let ws = workspace(parse(&input.to_string()).unwrap());
    let vars = ws.vars_for("Accounts");
    assert_eq!(vars, [("scope".into(), "public".into())].into());
    assert_eq!(ws.requests[1].auth, Auth::Bearer);
    assert_eq!(ws.requests[1].url, "https://example.test/");
    assert_eq!(
        ws.requests[2].missing(&vars),
        ["client", "login", "passcode", "pin"]
    );
    assert!(!postman_workspace(&ws, None).contains("fixture-private"));
}

#[test]
fn raw_form_literal_braces_remain_inert_beside_live_references() {
    let input = json!({"info":{"name":"Forms"},"item":[{"name":"Send","request":{
        "url":"https://example.test/","method":"POST",
        "header":[{"key":"Content-Type","value":"application/x-www-form-urlencoded"}],
        "body":{"mode":"raw","raw":"message=%7B%7Bpin%7D%7D&to={{recipient}}&mixed=%7b%7bpin%7d%7d-{{recipient}}"}
    }}]});
    let mut ws = workspace(parse(&input.to_string()).unwrap());
    for _ in 0..2 {
        let p = parse(&postman_workspace(&ws, None)).unwrap();
        let r = &p.requests[0];
        assert_eq!(r.body_kind, Body::Form);
        assert_eq!(r.body, ws.requests[0].body);
        assert_eq!(r.missing(&Default::default()), ["recipient"]);
        assert_eq!(r.headers.len(), 1);
        ws.requests[0].headers.clear();
    }
}

#[test]
fn edited_disabled_query_rows_can_be_present_or_absent_in_raw_urls() {
    for raw in ["a=old&sort%5B%5D=a%2Fb", "sort%5B%5D=a%2Fb&z=off"] {
        let input = json!({"info":{"name":"Search"},"item":[{"name":"Query","request":{"url":{
            "raw":format!("https://example.test/?{raw}"),"query":[
                {"key":"a","value":"new","disabled":true},
                {"key":"sort%5B%5D","value":"a%2Fb"},
                {"key":"z","value":"off","disabled":true}]
        }}}]});
        let ws = workspace(parse(&input.to_string()).unwrap());
        let second = parse(&postman_workspace(&ws, None)).unwrap();
        for r in [&ws.requests[0], &second.requests[0]] {
            assert_eq!(r.url, "https://example.test/?sort%5B%5D=a%2Fb");
            assert_eq!(r.params[0].value, "new");
            assert_eq!(r.params[1].key, "sort[]");
            assert_eq!(r.params[1].value, "a/b");
        }
    }
}

#[test]
fn repeated_disabled_keys_do_not_claim_an_enabled_rows_escapes() {
    for (raw, expected, value) in [
        ("sort%5B%5D=a%2Fb&z=off", "sort%5B%5D=a%2Fb", "a/b"),
        (
            "sort%5B%5D=a%2Fb&sort%5B%5D=a%2Fb",
            "sort%5B%5D=a%2Fb",
            "a/b",
        ),
        (
            "sort%255B%255D=a%252Fb&z=off",
            "sort%255B%255D=a%252Fb",
            "a%2Fb",
        ),
        ("", "sort%255B%255D=a%252Fb", "a%2Fb"),
    ] {
        let input = json!({"info":{"name":"Search"},"item":[{"name":"Query","request":{"url":{
            "raw":format!("https://example.test/?{raw}"),"query":[
                {"key":"sort%5B%5D","value":"new","disabled":true},
                {"key":"unused","value":"off","disabled":true},
                {"key":"sort%5B%5D","value":"a%2Fb"},
                {"key":"z","value":"off","disabled":true}]
        }}}]});
        let ws = workspace(parse(&input.to_string()).unwrap());
        let second = parse(&postman_workspace(&ws, None)).unwrap();
        for r in [&ws.requests[0], &second.requests[0]] {
            assert_eq!(r.url, format!("https://example.test/?{expected}"));
            assert_eq!(r.params[2].value, value);
        }
    }
}
