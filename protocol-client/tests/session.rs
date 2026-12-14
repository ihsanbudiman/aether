use futures_util::{SinkExt, StreamExt};
use protocol_client::{Command, Event, Job, Method, Session};
use std::{fs, time::Duration};
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::{
        Message,
        handshake::server::{Request, Response},
    },
};

const TIMEOUT: Duration = Duration::from_secs(5);

async fn event(session: &mut Session) -> Event {
    tokio::time::timeout(TIMEOUT, async {
        loop {
            if let Some(e) = session.poll() {
                return e;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("session did not emit an event")
}

async fn discover(endpoint: String, proto_path: String) -> Vec<Method> {
    let mut worker = Session::start(
        Job::Discover {
            endpoint,
            proto_path,
            metadata: "x-client: test".into(),
        },
        TIMEOUT,
    )
    .unwrap();
    let first = event(&mut worker).await;
    let Event::Catalog(catalog) = first else {
        panic!("Expected catalog, got {first:?}")
    };
    assert!(matches!(event(&mut worker).await, Event::Finished(Ok(_))));
    catalog
}

fn invoke(endpoint: &str, method: &Method, json: &str) -> Session {
    Session::start(
        Job::Invoke {
            endpoint: endpoint.into(),
            method: method.clone(),
            metadata: "x-client: test".into(),
            json: json.into(),
        },
        TIMEOUT,
    )
    .unwrap()
}

#[tokio::test]
async fn reflect_and_call_health_service() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let (_reporter, health) = tonic_health::server::health_reporter();
    let reflection = tonic_reflection::server::Builder::configure()
        .register_encoded_file_descriptor_set(tonic_health::pb::FILE_DESCRIPTOR_SET)
        .build_v1()
        .unwrap();
    let server = tokio::spawn(
        tonic::transport::Server::builder()
            .add_service(reflection)
            .add_service(health)
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );
    let catalog = discover(addr.clone(), String::new()).await;
    let check = catalog
        .iter()
        .find(|m| m.name() == "grpc.health.v1.Health/Check")
        .unwrap();
    assert_eq!(check.mode(), "Unary");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&check.example_json().unwrap()).unwrap(),
        serde_json::json!({"service": ""})
    );
    let mut session = invoke(&addr, check, "{}");
    let mut messages = Vec::new();
    loop {
        match event(&mut session).await {
            Event::Message(body) => messages.push(body),
            Event::Finished(result) => {
                assert_eq!(result.unwrap(), "OK · 1 received");
                break;
            }
            _ => {}
        }
    }
    assert_eq!(messages.len(), 1);
    assert!(messages[0].contains("SERVING"));
    let mut session = invoke(&format!("grpc://{addr}"), check, r#"{"service":"absent"}"#);
    loop {
        if let Event::Finished(result) = event(&mut session).await {
            assert!(result.unwrap_err().contains("NotFound"));
            break;
        }
    }
    let watch = catalog
        .iter()
        .find(|m| m.name().ends_with("/Watch"))
        .unwrap();
    assert_eq!(watch.mode(), "Server stream");
    let mut session = invoke(&addr, watch, "{}");
    loop {
        match event(&mut session).await {
            Event::Message(body) => {
                assert!(body.contains("SERVING"));
                break;
            }
            Event::Finished(result) => panic!("Stream ended prematurely {result:?}"),
            _ => {}
        }
    }
    drop(session);
    server.abort();
}

#[tokio::test]
async fn local_proto_imports_and_input_validation_without_a_connection() {
    let dir = std::env::temp_dir().join(format!("rune-proto-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let file = dir.join("service.proto");
    fs::write(
        dir.join("types.proto"),
        r#"syntax="proto3"; package test; message Item { int32 id = 1; }"#,
    )
    .unwrap();
    fs::write(&file,r#"syntax="proto3"; package test; import "types.proto"; service Items { rpc Chat(stream Item) returns (stream Item); rpc Sum(stream Item) returns (Item); }"#).unwrap();
    let catalog = discover(String::new(), file.to_str().unwrap().into()).await;
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(catalog[0].name(), "test.Items/Chat");
    assert_eq!(catalog[0].mode(), "Bidirectional");
    assert_eq!(catalog[1].mode(), "Client stream");
    assert!(catalog.iter().all(Method::can_send_more));
    let mut session = invoke("", &catalog[0], r#"{"id":"sensitive"}"#);
    let Event::Finished(Err(err)) = event(&mut session).await else {
        panic!()
    };
    assert!(err.contains("Invalid test.Item"));
    assert!(!err.contains("sensitive"));
}

#[tokio::test]
async fn socket_text_binary_validation_and_close() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("ws://{}/test", listener.local_addr().unwrap());
    let echo = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut conn = accept_hdr_async(stream, |req: &Request, mut res: Response| {
            assert_eq!(req.headers()["x-client"], "local");
            assert_eq!(req.headers()["sec-websocket-protocol"], "chat, v2");
            res.headers_mut()
                .insert("sec-websocket-protocol", "chat".parse().unwrap());
            Ok(res)
        })
        .await
        .unwrap();
        while let Some(message) = conn.next().await {
            match message.unwrap() {
                Message::Close(_) => return,
                msg => conn.send(msg).await.unwrap(),
            }
        }
        panic!("missing close frame")
    });
    let mut s = Session::start(
        Job::WebSocket {
            endpoint,
            headers: "x-client: local\nSec-WebSocket-Protocol: chat, v2".into(),
        },
        TIMEOUT,
    )
    .unwrap();
    assert!(matches!(event(&mut s).await,Event::Info(info) if info.contains("101")));
    assert!(matches!(event(&mut s).await, Event::Connected));
    s.send(Command::BinaryBase64("***".into())).unwrap();
    assert!(matches!(event(&mut s).await, Event::Invalid(_)));
    for (cmd, expected) in [
        (Command::Text("Hello".into()), "Hello"),
        (
            Command::BinaryBase64("AQI=".into()),
            "2 bytes · base64\nAQI=",
        ),
    ] {
        s.send(cmd).unwrap();
        assert!(matches!(event(&mut s).await, Event::Sent));
        assert!(matches!(event(&mut s).await,Event::Message(body) if body==expected));
    }
    s.send(Command::Close).unwrap();
    assert!(matches!(event(&mut s).await, Event::Finished(Ok(_))));
    tokio::time::timeout(TIMEOUT, echo).await.unwrap().unwrap();
}

#[tokio::test]
async fn managed_headers_are_rejected_before_connecting() {
    let mut s = Session::start(
        Job::WebSocket {
            endpoint: "ws://127.0.0.1:1".into(),
            headers: "Host: private-value".into(),
        },
        TIMEOUT,
    )
    .unwrap();
    let Event::Finished(Err(error)) = event(&mut s).await else {
        panic!()
    };
    assert!(error.contains("managed"));
    assert!(!error.contains("private-value"));
}
