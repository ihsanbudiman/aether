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

async fn local_items_catalog(case: &str) -> Vec<Method> {
    let dir = std::env::temp_dir().join(format!("rune-proto-{case}-{}", std::process::id()));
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
    catalog
}

#[tokio::test]
async fn local_proto_imports_and_input_validation_without_a_connection() {
    let catalog = local_items_catalog("imports").await;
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
    for cmd in [
        Command::Text(format!("{}🧪", "a".repeat(65535))),
        Command::BinaryBase64("AQID".repeat(32768)),
    ] {
        s.send(cmd).unwrap();
        assert!(matches!(event(&mut s).await, Event::Sent));
        let Event::Message(body) = event(&mut s).await else {
            panic!("missing echo")
        };
        let prefix = body.strip_suffix("\n… preview limited to 64 KiB").unwrap();
        assert!(prefix.len() <= 65536);
        assert!(body.capacity() <= 131072);
        assert!(prefix.ends_with('a') || prefix.starts_with("98304 bytes · base64\nAQID"));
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

mod uploads {
    use super::*;
    use std::{
        convert::Infallible,
        task::{Context, Poll},
    };
    use tonic::{
        Request, Response, Status, Streaming,
        body::Body,
        codegen::{BoxFuture, Service},
    };

    #[derive(Clone, prost::Message)]
    struct Item {
        #[prost(int32, tag = "1")]
        id: i32,
    }

    #[derive(Clone)]
    struct Sum;

    impl tonic::server::NamedService for Sum {
        const NAME: &'static str = "test.Items";
    }

    impl Service<http::Request<Body>> for Sum {
        type Response = http::Response<Body>;
        type Error = Infallible;
        type Future = BoxFuture<Self::Response, Self::Error>;

        fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
            Poll::Ready(Ok(()))
        }

        fn call(&mut self, request: http::Request<Body>) -> Self::Future {
            Box::pin(async move {
                assert_eq!(request.uri().path(), "/test.Items/Sum");
                if request.headers().contains_key("x-no-reply") {
                    return Ok(Status::ok("").into_http());
                }
                let mut server = tonic::server::Grpc::new(tonic_prost::ProstCodec::default());
                Ok(server.client_streaming(Sum, request).await)
            })
        }
    }

    impl tonic::server::ClientStreamingService<Item> for Sum {
        type Response = Item;
        type Future = BoxFuture<Response<Item>, Status>;

        fn call(&mut self, request: Request<Streaming<Item>>) -> Self::Future {
            Box::pin(async move {
                assert_eq!(request.metadata().get("x-client").unwrap(), "test");
                assert!(request.metadata().contains_key("grpc-timeout"));
                let mut input = request.into_inner();
                let mut id = 0;
                while let Some(item) = input.message().await? {
                    id += item.id;
                }
                let mut response = Response::new(Item { id });
                response
                    .metadata_mut()
                    .insert("x-upload", "done".parse().unwrap());
                response
                    .metadata_mut()
                    .insert("set-cookie", "synthetic-cookie".parse().unwrap());
                Ok(response)
            })
        }
    }

    #[tokio::test]
    async fn client_stream_validates_messages_and_reads_response_after_half_close() {
        let methods = local_items_catalog("upload").await;
        let sum = methods
            .iter()
            .find(|method| method.name() == "test.Items/Sum")
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(
            tonic::transport::Server::builder()
                .add_service(Sum)
                .serve_with_incoming(TcpListenerStream::new(listener)),
        );
        let mut session = invoke(&address, sum, r#"{"id":12}"#);
        assert!(matches!(event(&mut session).await, Event::Sent));
        assert!(matches!(event(&mut session).await, Event::Connected));
        session.send(Command::Text("invalid".into())).unwrap();
        assert!(matches!(event(&mut session).await, Event::Invalid(_)));
        session.send(Command::Text(r#"{"id":30}"#.into())).unwrap();
        assert!(matches!(event(&mut session).await, Event::Sent));
        session.send(Command::Close).unwrap();
        let Event::Info(headers) = event(&mut session).await else {
            panic!("missing headers")
        };
        assert!(headers.contains("x-upload: done"));
        assert!(headers.contains("set-cookie: [redacted]"));
        assert!(!headers.contains("synthetic-cookie"));
        let Event::Message(body) = event(&mut session).await else {
            panic!("missing sum")
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap()["id"],
            42
        );
        loop {
            match event(&mut session).await {
                Event::Info(_) => continue,
                Event::Finished(result) => {
                    assert_eq!(result.unwrap(), "OK · 1 received");
                    break;
                }
                e => panic!("unexpected event {e:?}"),
            }
        }
        assert!(
            session.poll().is_none(),
            "completion should be emitted once"
        );
        let mut empty = Session::start(
            Job::Invoke {
                endpoint: address,
                method: sum.clone(),
                metadata: "x-no-reply: true".into(),
                json: "{}".into(),
            },
            TIMEOUT,
        )
        .unwrap();
        loop {
            if let Event::Finished(result) = event(&mut empty).await {
                assert!(result.unwrap_err().contains("server sent none"));
                break;
            }
        }
        server.abort();
    }
}

#[test]
fn websocket_origin_rejects_malformed_ports_and_omits_private_queries() {
    for endpoint in [
        "ws://127.0.0.1:bad",
        "ws://localhost:",
        "wss://localhost:65536",
        "ws://localhost:0",
        "ws://user@localhost/",
    ] {
        assert!(
            protocol_client::origin(endpoint, true).is_err(),
            "{endpoint}"
        );
    }
    for endpoint in ["ws://localhost", "wss://[::1]", "ws://127.0.0.1:8080"] {
        assert_eq!(
            protocol_client::origin(&format!("{endpoint}/chat?token=private"), true).unwrap(),
            endpoint
        );
    }
}

fn stalled_job(listener: &TcpListener, socket: bool) -> Job {
    let addr = listener.local_addr().unwrap();
    if socket {
        Job::WebSocket {
            endpoint: format!("ws://{addr}/"),
            headers: String::new(),
        }
    } else {
        Job::Discover {
            endpoint: addr.to_string(),
            metadata: String::new(),
            proto_path: String::new(),
        }
    }
}

#[tokio::test]
async fn dropping_discovery_or_websocket_handshake_closes_the_connection() {
    use tokio::io::AsyncReadExt;
    for socket in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let job = stalled_job(&listener, socket);
        let session = Session::start(job, Duration::from_secs(30)).unwrap();
        tokio::time::timeout(TIMEOUT, async {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut bytes = [0; 4096];
            assert!(stream.read(&mut bytes).await.unwrap() > 0);
            drop(session);
            loop {
                match stream.read(&mut bytes).await {
                    Ok(0) => break,
                    Ok(_) => continue,
                    Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => break,
                    Err(e) => panic!("{e}"),
                }
            }
        })
        .await
        .expect("cancelled session left the socket open");
    }
}

#[tokio::test]
async fn stalled_servers_report_handshake_or_discovery_deadline() {
    for socket in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let job = stalled_job(&listener, socket);
        let mut session = Session::start(job, Duration::from_millis(200)).unwrap();
        let Event::Finished(Err(err)) = event(&mut session).await else {
            panic!("missing deadline")
        };
        assert_eq!(
            err,
            if socket {
                "Handshake timed out."
            } else {
                "Deadline exceeded."
            }
        );
    }
}

#[tokio::test]
async fn reflection_falls_back_to_alpha_or_suggests_local_schema() {
    for alpha in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        let (_reporter, health) = tonic_health::server::health_reporter();
        let reflection = tonic_reflection::server::Builder::configure()
            .register_encoded_file_descriptor_set(tonic_health::pb::FILE_DESCRIPTOR_SET)
            .build_v1alpha()
            .unwrap();
        let server = tokio::spawn(
            tonic::transport::Server::builder()
                .add_service(health)
                .add_optional_service(alpha.then_some(reflection))
                .serve_with_incoming(TcpListenerStream::new(listener)),
        );
        if alpha {
            let catalog = discover(endpoint, String::new()).await;
            assert!(
                catalog
                    .iter()
                    .any(|m| m.name() == "grpc.health.v1.Health/Check")
            );
        } else {
            let mut worker = Session::start(
                Job::Discover {
                    endpoint,
                    metadata: String::new(),
                    proto_path: String::new(),
                },
                TIMEOUT,
            )
            .unwrap();
            let Event::Finished(Err(err)) = event(&mut worker).await else {
                panic!("expected reflection failure")
            };
            assert!(err.contains(".proto"), "{err}");
        }
        server.abort();
    }
}

#[tokio::test]
async fn stalled_websocket_write_allows_incoming_data_and_drop_cancels_the_send() {
    use tokio::io::AsyncReadExt;
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(16 * 1024).unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let listener = socket.listen(1).unwrap();
    let endpoint = format!("ws://{}/", listener.local_addr().unwrap());
    let mut session = Session::start(
        Job::WebSocket {
            endpoint,
            headers: String::new(),
        },
        TIMEOUT,
    )
    .unwrap();
    let (stream, _) = listener.accept().await.unwrap();
    let mut server = tokio_tungstenite::accept_async(stream).await.unwrap();
    assert!(matches!(event(&mut session).await, Event::Info(_)));
    assert!(matches!(event(&mut session).await, Event::Connected));
    session
        .send(Command::Text("a".repeat(4 * 1024 * 1024)))
        .unwrap();
    // Wait for data in the server's receive buffer without draining it.
    let mut buf = [0; 16 * 1024];
    assert!(
        tokio::time::timeout(TIMEOUT, server.get_ref().peek(&mut buf))
            .await
            .unwrap()
            .unwrap()
            > 0
    );
    server
        .send(Message::Text("still here".into()))
        .await
        .unwrap();
    loop {
        match event(&mut session).await {
            Event::Message(message) => {
                assert_eq!(message, "still here");
                break;
            }
            Event::Sent => continue, // Some systems can buffer a whole frame.
            other => panic!("unexpected event: {other:?}"),
        }
    }
    drop(session);
    tokio::time::timeout(TIMEOUT, async {
        while let Ok(n) = server.get_mut().read(&mut buf).await {
            if n == 0 {
                break;
            }
        }
    })
    .await
    .expect("dropping a session must release a blocked write");
}

#[tokio::test]
async fn idle_websocket_answers_pings_and_acknowledges_peer_close() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("ws://{}/", listener.local_addr().unwrap());
    let mut session = Session::start(
        Job::WebSocket {
            endpoint,
            headers: String::new(),
        },
        TIMEOUT,
    )
    .unwrap();
    let (stream, _) = listener.accept().await.unwrap();
    let mut server = tokio_tungstenite::accept_async(stream).await.unwrap();
    assert!(matches!(event(&mut session).await, Event::Info(_)));
    assert!(matches!(event(&mut session).await, Event::Connected));
    server
        .send(Message::Ping(b"hello"[..].to_vec().into()))
        .await
        .unwrap();
    let next = tokio::time::timeout(TIMEOUT, server.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(next, Message::Pong(bytes) if bytes.as_ref() == b"hello"));
    server.close(None).await.unwrap();
    let next = tokio::time::timeout(TIMEOUT, server.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(next, Message::Close(_)));
    assert!(matches!(event(&mut session).await, Event::Finished(Ok(_))));
}
