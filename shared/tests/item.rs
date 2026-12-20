use serde_json::{Value, json};
use shared::{SharedAuth, SharedItem, SharedKind, SharedScheme};

fn http() -> Value {
    json!({
        "id": "bcaca230-6749-4bd3-a1a7-0303f7f66309",
        "parent_id": "b8a926e3-9eb1-45cf-bbc9-a8b9c22bb44d",
        "name": "GET /payments", "description": "List payments",
        "auth": {"scheme": "inherit", "key": "", "value": ""},
        "kind": {
            "type": "http", "method": "GET", "url": "{{base}}/payments?limit=25",
            "params": [{"key": "limit", "value": "25", "raw": "limit=25", "enabled": true, "description": ""}],
            "headers": [{"key": "Authorization", "value": "Bearer {{token}}", "enabled": false, "description": ""}],
            "timeout": 0, "http_version": "Auto", "graphql": false,
            "body": {"type": "multipart", "parts": [{"name": "password", "value": "{{secret}}", "enabled": false, "content_type": ""}]}
        }
    })
}

fn validate(data: Value) -> Result<(), String> {
    serde_json::from_value::<SharedItem>(data)
        .unwrap()
        .validate()
}

#[test]
fn unknown_fields_cannot_smuggle_local_state_in_any_variant() {
    validate(http()).unwrap();
    for path in [
        "",
        "/auth",
        "/kind",
        "/kind/headers/0",
        "/kind/params/0",
        "/kind/body",
        "/kind/body/parts/0",
    ] {
        let mut data = http();
        data.pointer_mut(path).unwrap()["file"] = json!(true);
        assert!(
            serde_json::from_value::<SharedItem>(data).is_err(),
            "{path}"
        );
    }
    for kind in [
        json!({"type":"folder", "scripts": []}),
        json!({"type":"binary"}),
        json!({"type":"folder", "url":"https://invalid.test"}),
    ] {
        let mut data = http();
        data["kind"] = kind;
        assert!(serde_json::from_value::<SharedItem>(data).is_err());
    }
    let mut data = http();
    data["kind"]["body"] = json!({"type":"empty", "text":"inactive"});
    assert!(serde_json::from_value::<SharedItem>(data).is_err());
}

#[test]
fn enforce_ids_parents_folder_names_and_sizes_on_both_sides() {
    let mut item: SharedItem = serde_json::from_value(http()).unwrap();
    item.parent_id = None;
    assert!(item.validate().is_err());
    item.kind = SharedKind::Folder {};
    item.name = "Payments".into();
    item.validate().unwrap();
    for name in ["", " ", "a/b", "..", "a\nb"] {
        let bad = SharedItem {
            name: name.into(),
            ..item.clone()
        };
        assert!(bad.validate().is_err());
    }
    item.parent_id = Some(item.id.clone());
    assert!(item.validate().is_err());
    for (path, value) in [
        ("/id", json!("not-an-id")),
        ("/parent_id", json!("../x")),
        ("/kind/method", json!("POST\r\n")),
        ("/kind/timeout", json!(3601)),
        ("/kind/http_version", json!("HTTP/3")),
        ("/kind/graphql", json!(true)),
        ("/description", json!("a".repeat(65537))),
        ("/kind/body/parts/0/value", json!("a".repeat(1024 * 1024))),
    ] {
        let mut data = http();
        *data.pointer_mut(path).unwrap() = value;
        assert!(validate(data).is_err(), "{path}");
    }
}

#[test]
fn auth_allows_only_public_names_and_complete_references() {
    let mut item: SharedItem = serde_json::from_value(http()).unwrap();
    item.kind = SharedKind::Folder {};
    item.name = "Folder".into();
    for (scheme, key, value, accepted) in [
        (SharedScheme::None, "", "", true),
        (SharedScheme::Inherit, "", "hidden", false),
        (SharedScheme::Basic, "user", "{{password}}", false),
        (SharedScheme::Basic, "{{user}}", "{{password}}", true),
        (SharedScheme::Bearer, "", "{{token}}extra", false),
        (SharedScheme::Bearer, "", "{{}}", false),
        (SharedScheme::Header, "{{name}}", "{{token}}", false),
        (SharedScheme::Header, "X-Api-Key", "{{token}}", true),
        (SharedScheme::Query, "name&extra", "{{token}}", false),
    ] {
        item.auth = SharedAuth {
            scheme,
            key: key.into(),
            value: value.into(),
        };
        assert_eq!(item.validate().is_ok(), accepted);
    }
}

#[test]
fn block_known_literals_even_in_disabled_raw_or_independently_edited_fields() {
    for (path, value) in [
        ("/kind/url", "https://name:private@test.invalid"),
        ("/kind/url", "{{host}}?%70assword=private"),
        ("/kind/url", "https://test.invalid?token={{missing"),
        ("/kind/params/0/raw", "client%5Fsecret=private"),
        ("/kind/headers/0/value", "Bearer private"),
        ("/kind/headers/0/value", "{{token}}\nX-Test: private"),
        ("/kind/body/parts/0/value", "private"),
        ("/description", "Authorization: Basic private"),
    ] {
        let mut data = http();
        *data.pointer_mut(path).unwrap() = json!(value);
        let error = validate(data).unwrap_err();
        assert!(!error.contains("private"));
    }
    for text in [
        r#"{"nested":[{"accessToken":"private"}]}"#,
        r#"{"pass\u0077ord":"private"}"#,
        r#"{"token":"private","token":"{{t}}"}"#,
        "client_secret=private",
        "password: private",
        "api%5fkey=private",
        "Bearer private",
        "Basic dXNlcjpwYXNz",
        "bcaca230-6749-4bd3-a1a7-0303f7f66309.aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    ] {
        for kind in ["json", "raw"] {
            let mut data = http();
            data["kind"]["body"] = json!({"type":kind, "text":text});
            assert!(validate(data).is_err(), "{text}");
        }
    }
}

#[test]
fn check_protocol_messages_headers_and_endpoints_before_delivery() {
    for mut kind in [
        json!({"type":"grpc", "endpoint":"grpcs://example.test:443", "method":"example.Echo/Reply", "metadata":"x-api-key: {{key}}", "message":"{{message}}", "timeout":5}),
        json!({"type":"websocket", "endpoint":"wss://example.test/events", "binary":true, "headers":"Sec-WebSocket-Protocol: v1", "message":"{{message}}", "timeout":5}),
    ] {
        let mut data = http();
        data["kind"] = kind.clone();
        validate(data.clone()).unwrap();
        let header = if kind["type"] == "grpc" {
            "metadata"
        } else {
            "headers"
        };
        for (key, value) in [
            (header, "Cookie: private"),
            ("message", r#"{"token":"private"}"#),
            ("endpoint", "file:///tmp/private"),
        ] {
            data["kind"][key] = json!(value);
            assert!(validate(data.clone()).is_err());
            data["kind"] = kind.clone();
        }
        kind["proto_path"] = json!("/must/not/read.proto");
        data["kind"] = kind;
        assert!(serde_json::from_value::<SharedItem>(data).is_err());
    }
}
