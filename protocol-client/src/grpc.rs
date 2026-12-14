use super::*;
use prost::Message;
use prost_reflect::{
    DescriptorPool, DynamicMessage, MessageDescriptor, prost_types::FileDescriptorProto,
};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};
use tonic::{
    Code, Request, Status,
    client::Grpc,
    codec::{Codec, DecodeBuf, Decoder, EncodeBuf, Encoder},
    metadata::MetadataMap,
    transport::{Channel, ClientTlsConfig, Endpoint},
};
use tonic_reflection::pb::v1::{
    ServerReflectionRequest, ServerReflectionResponse,
    server_reflection_request::MessageRequest as Query,
    server_reflection_response::MessageResponse as Reply,
};

struct DynamicCodec(MessageDescriptor);
impl Codec for DynamicCodec {
    type Encode = DynamicMessage;
    type Decode = DynamicMessage;
    type Encoder = Self;
    type Decoder = Self;
    fn encoder(&mut self) -> Self {
        Self(self.0.clone())
    }
    fn decoder(&mut self) -> Self {
        Self(self.0.clone())
    }
}
impl Encoder for DynamicCodec {
    type Item = DynamicMessage;
    type Error = Status;
    fn encode(
        &mut self,
        item: Self::Item,
        dst: &mut EncodeBuf<'_>,
    ) -> std::result::Result<(), Status> {
        item.encode(dst)
            .map_err(|_| Status::invalid_argument("Failed to encode the request."))
    }
}
impl Decoder for DynamicCodec {
    type Item = DynamicMessage;
    type Error = Status;
    fn decode(
        &mut self,
        src: &mut DecodeBuf<'_>,
    ) -> std::result::Result<Option<Self::Item>, Status> {
        DynamicMessage::decode(self.0.clone(), src)
            .map(Some)
            .map_err(|_| Status::data_loss("Response does not match the selected schema."))
    }
}
fn json_message(method: &Method, text: &str) -> Result<DynamicMessage> {
    if text.len() > MAX_MESSAGE {
        return Err("Message exceeds 4 MiB.".into());
    }
    let mut de = serde_json::Deserializer::from_str(text);
    let msg = DynamicMessage::deserialize(method.0.input(), &mut de).map_err(|e| {
        format!(
            "Invalid {} at line {}, column {}.",
            method.0.input().full_name(),
            e.line(),
            e.column()
        )
    })?;
    de.end().map_err(|_| "Enter one JSON message at a time.")?;
    Ok(msg)
}
fn methods(pool: DescriptorPool, services: Option<&HashSet<String>>) -> Result<Vec<Method>> {
    let mut list = Vec::new();
    for service in pool.services() {
        if service.full_name().starts_with("grpc.reflection.")
            || services.is_some_and(|s| !s.contains(service.full_name()))
        {
            continue;
        }
        list.extend(service.methods().map(Method));
    }
    list.sort_by_key(Method::name);
    if list.is_empty() {
        return Err("No callable services found.".into());
    }
    Ok(list)
}
fn local(path: &str) -> Result<Vec<Method>> {
    let path = Path::new(path.trim());
    if !path.is_absolute() || !path.is_file() || path.extension().is_none_or(|v| v != "proto") {
        return Err("Select an existing absolute .proto path.".into());
    }
    let root = path.parent().ok_or("Missing import directory.")?;
    let mut compiler =
        protox::Compiler::new([root]).map_err(|_| "Cannot access the proto directory.")?;
    compiler
        .open_file(path)
        .map_err(|e| clip(format!("Schema: {e}")))?;
    methods(compiler.descriptor_pool(), None)
}
pub(super) fn server_uri(endpoint: &str) -> Result<http::Uri> {
    let invalid = "Enter host:port or https://host:port without a path or credentials.";
    let endpoint = endpoint.trim();
    let parts = endpoint.split_once("://");
    let (scheme, host) = match parts {
        Some((scheme, host)) => match scheme.to_ascii_lowercase().as_str() {
            "grpc" | "http" => ("http", host),
            "grpcs" | "https" => ("https", host),
            _ => return Err(invalid.into()),
        },
        None => ("http", endpoint),
    };
    let host = host.strip_suffix('/').unwrap_or(host);
    if host.contains('@') {
        return Err(invalid.into());
    }
    let authority = host.parse::<http::uri::Authority>().map_err(|_| invalid)?;
    // Authority also accepts non-numeric ports. Never silently use a default
    // port for a mistyped address, or guess a port for a bare host.
    if authority.host().is_empty()
        || authority.port_u16() == Some(0)
        || (authority.port().is_none() && (authority.host() != host || parts.is_none()))
    {
        return Err(invalid.into());
    }
    http::Uri::builder()
        .scheme(scheme)
        .authority(authority)
        .path_and_query("/")
        .build()
        .map_err(|_| invalid.into())
}

async fn connect(endpoint: &str, raw: &str) -> Result<(Channel, MetadataMap)> {
    let mut map = headers(raw, false)?;
    if map.contains_key("content-type") {
        return Err("Content-Type is managed by gRPC.".into());
    }
    map.remove("user-agent");
    let address = server_uri(endpoint)?;
    let tls = address.scheme_str() == Some("https");
    let mut endpoint = Endpoint::from(address);
    if tls {
        endpoint = endpoint
            .tls_config(ClientTlsConfig::new().with_native_roots())
            .map_err(|_| "Cannot load TLS trust roots.")?
    }
    let ch = endpoint
        .connect()
        .await
        .map_err(|_| "gRPC connection failed. Check the endpoint, HTTP/2 and TLS.")?;
    Ok((ch, MetadataMap::from_headers(map)))
}

fn with_meta<T>(msg: T, meta: &MetadataMap) -> Request<T> {
    let mut req = Request::new(msg);
    *req.metadata_mut() = meta.clone();
    req
}

async fn reflect(
    channel: Channel,
    meta: &MetadataMap,
    alpha: bool,
) -> std::result::Result<Vec<Method>, Status> {
    let path = if alpha {
        "/grpc.reflection.v1alpha.ServerReflection/ServerReflectionInfo"
    } else {
        "/grpc.reflection.v1.ServerReflection/ServerReflectionInfo"
    };
    let mut client = Grpc::new(channel);
    client
        .ready()
        .await
        .map_err(|_| Status::unavailable("Cannot start reflection."))?;
    let (out, rx) = mpsc::channel(2);
    let stream =
        futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|x| (x, rx)) });
    let query = |q| ServerReflectionRequest {
        host: String::new(),
        message_request: Some(q),
    };
    let failed = || Status::unavailable("Reflection ended early. Try a local .proto file.");
    out.send(query(Query::ListServices(String::new())))
        .await
        .map_err(|_| failed())?;
    let mut replies = client
        .streaming(
            with_meta(stream, meta),
            http::uri::PathAndQuery::from_static(path),
            tonic_prost::ProstCodec::<ServerReflectionRequest, ServerReflectionResponse>::default(),
        )
        .await?
        .into_inner();
    let mut files = HashMap::new();
    let mut services = HashSet::new();
    let mut queue = Vec::new();
    let mut asked = HashSet::new();
    let mut byte_count = 0;
    for _ in 0..512 {
        let reply = replies
            .message()
            .await?
            .and_then(|r| r.message_response)
            .ok_or_else(failed)?;
        match reply {
            Reply::ListServicesResponse(list) if services.is_empty() => {
                for service in list.service {
                    if !service.name.starts_with("grpc.reflection.")
                        && services.insert(service.name.clone())
                    {
                        queue.push(Query::FileContainingSymbol(service.name))
                    }
                }
            }
            Reply::FileDescriptorResponse(set) => {
                for bytes in set.file_descriptor_proto {
                    byte_count += bytes.len();
                    if byte_count > 16 * 1024 * 1024 {
                        return Err(Status::resource_exhausted("Schema exceeds 16 MiB."));
                    }
                    let file = FileDescriptorProto::decode(&*bytes)
                        .map_err(|_| Status::data_loss("Invalid file descriptor."))?;
                    files.insert(file.name().to_owned(), file);
                }
            }
            Reply::ErrorResponse(e) => {
                return Err(Status::new(Code::from_i32(e.error_code), e.error_message));
            }
            _ => return Err(Status::data_loss("Unexpected reflection response.")),
        }
        if queue.is_empty() {
            for file in files.values() {
                for dep in &file.dependency {
                    if !files.contains_key(dep) && asked.insert(dep.clone()) {
                        queue.push(Query::FileByFilename(dep.clone()))
                    }
                }
            }
        }
        let Some(next) = queue.pop() else {
            let mut pool = DescriptorPool::new();
            pool.add_file_descriptor_protos(files.into_values())
                .map_err(|e| {
                    Status::invalid_argument(format!("Invalid service definitions: {e}"))
                })?;
            return methods(pool, Some(&services)).map_err(Status::not_found);
        };
        out.send(query(next)).await.map_err(|_| failed())?;
    }
    Err(Status::resource_exhausted(
        "Too many services. Select a local .proto file.",
    ))
}

fn metadata(map: MetadataMap) -> String {
    display_headers(&map.into_headers())
}
fn status(e: Status) -> String {
    let headers = metadata(e.metadata().clone());
    clip(
        format!("{:?} · {}\n{}", e.code(), e.message(), headers)
            .trim_end()
            .to_owned(),
    )
}

// Stop pretty-printing once the preview is full. A repeated field can expand
// far beyond the wire size when rendered as indented JSON.
fn preview(message: &DynamicMessage) -> Result<String> {
    struct Limited(Vec<u8>);

    impl std::io::Write for Limited {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let len = bytes.len().min(MAX_EVENT - self.0.len());
            self.0.extend_from_slice(&bytes[..len]);
            Ok(len)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut buf = Limited(Vec::new());
    let error = "Cannot render this response as JSON.";
    match serde_json::to_writer_pretty(&mut buf, message) {
        Ok(()) => String::from_utf8(buf.0).map_err(|_| error.into()),
        Err(e) if e.io_error_kind() == Some(std::io::ErrorKind::WriteZero) => {
            if let Err(e) = std::str::from_utf8(&buf.0) {
                buf.0.truncate(e.valid_up_to());
            }
            let mut text = String::from_utf8(buf.0).map_err(|_| error)?;
            text.push_str(TRUNCATED);
            text.shrink_to_fit();
            Ok(text)
        }
        Err(_) => Err(error.into()),
    }
}

async fn invoke(
    channel: Channel,
    meta: MetadataMap,
    method: Method,
    first: DynamicMessage,
    timeout: Duration,
    mut rx: mpsc::Receiver<Command>,
    tx: &Events,
) -> Result<String> {
    let path = format!("/{}", method.name())
        .parse()
        .map_err(|_| "Invalid method name.")?;
    let mut client = Grpc::new(channel)
        .max_decoding_message_size(MAX_MESSAGE)
        .max_encoding_message_size(MAX_MESSAGE);
    client.ready().await.map_err(|_| "Channel not ready.")?;
    let streaming = method.can_send_more();
    let single_response = !method.0.is_server_streaming();
    let descriptor = method.0.output();
    let (out, messages) = mpsc::channel(4);
    out.send(first).await.map_err(|_| "Cannot start stream.")?;
    let messages = futures_util::stream::unfold(messages, |mut rx| async move {
        rx.recv().await.map(|x| (x, rx))
    });
    let mut req = with_meta(messages, &meta);
    req.set_timeout(timeout);
    let write = async move {
        let _ = tx.send(Event::Sent).await;
        if streaming {
            let _ = tx.send(Event::Connected).await;
            while let Some(Command::Text(body)) = rx.recv().await {
                match json_message(&method, &body) {
                    Ok(msg) => {
                        if out.send(msg).await.is_err() {
                            break;
                        }
                        let _ = tx.send(Event::Sent).await;
                    }
                    Err(err) => {
                        let _ = tx.send(Event::Invalid(err)).await;
                    }
                }
            }
        }
        drop(out);
        std::future::pending::<()>().await
    };
    let read = async {
        let response = client
            .streaming(req, path, DynamicCodec(descriptor))
            .await
            .map_err(status)?;
        let headers = metadata(response.metadata().clone());
        if !headers.is_empty() {
            let _ = tx.send(Event::Info(format!("Headers\n{headers}"))).await;
        }
        let mut responses = response.into_inner();
        let mut count = 0;
        while let Some(msg) = responses.message().await.map_err(status)? {
            count += 1;
            if single_response && count > 1 {
                return Err(
                    "Received multiple responses. Check the selected method’s schema.".into(),
                );
            }
            let _ = tx.send(Event::Message(preview(&msg)?)).await;
        }
        if let Some(trailers) = responses.trailers().await.map_err(status)? {
            let trailers = metadata(trailers);
            if !trailers.is_empty() {
                let _ = tx.send(Event::Info(format!("Trailers\n{trailers}"))).await;
            }
        }
        if single_response && count == 0 {
            return Err("Expected one gRPC response, but the server sent none.".into());
        }
        Ok(format!("OK · {count} received"))
    };
    tokio::select! {result=read=>result,_=write=>Err("Stream ended.".into())}
}

pub(super) async fn run(
    job: Job,
    timeout: Duration,
    rx: mpsc::Receiver<Command>,
    tx: &Events,
) -> Result<String> {
    match job {
        Job::Discover {
            endpoint,
            metadata,
            proto_path,
        } => {
            let catalog = if !proto_path.trim().is_empty() {
                local(&proto_path)?
            } else {
                let (ch, map) = connect(&endpoint, &metadata).await?;
                match reflect(ch.clone(), &map, false).await {
                    Err(e) if e.code() == Code::Unimplemented => reflect(ch, &map, true).await,
                    result => result,
                }
                .map_err(|e| match e.code() {
                    Code::Unimplemented => {
                        "Server reflection is unavailable. Load the service’s .proto file instead."
                            .to_owned()
                    }
                    _ => status(e),
                })?
            };
            let count = catalog.len();
            let _ = tx.send(Event::Catalog(catalog)).await;
            Ok(format!("{count} methods"))
        }
        Job::Invoke {
            endpoint,
            metadata,
            method,
            json,
        } => {
            let first = json_message(&method, &json)?;
            let (ch, map) = connect(&endpoint, &metadata).await?;
            invoke(ch, map, method, first, timeout, rx, tx).await
        }
        _ => Err("Expected a gRPC operation.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_json_matches_the_full_render_at_utf8_boundaries() {
        let pool = DescriptorPool::decode(tonic_health::pb::FILE_DESCRIPTOR_SET).unwrap();
        let descriptor = pool
            .get_message_by_name("grpc.health.v1.HealthCheckRequest")
            .unwrap();
        for size in [
            3,
            MAX_EVENT - 21,
            MAX_EVENT - 17,
            MAX_EVENT - 16,
            2 * MAX_EVENT,
        ] {
            let mut msg = DynamicMessage::new(descriptor.clone());
            let value = format!("{}🧪", "a".repeat(size));
            msg.set_field_by_name("service", prost_reflect::Value::String(value));
            assert_eq!(
                preview(&msg).unwrap(),
                clip(serde_json::to_string_pretty(&msg).unwrap())
            );
        }
    }

    #[test]
    fn grpc_addresses_preserve_transport_and_reject_invalid_authorities() {
        for (input, expected) in [
            (" localhost:50051 ", "http://localhost:50051/"),
            ("grpc://[::1]:8080/", "http://[::1]:8080/"),
            ("grpcs://api.test:443", "https://api.test:443/"),
            ("https://api.test", "https://api.test/"),
            ("http://api.test/", "http://api.test/"),
        ] {
            assert_eq!(server_uri(input).unwrap(), expected);
        }
        for input in [
            "",
            "localhost",
            ":80",
            "localhost:0",
            "localhost:65536",
            "http://host:bad",
            "ftp://host:1234",
            "host:50051/service",
            "https://user:pass@host",
            "grpc://host?x=1",
            "host:123#fragment",
            "grpcs://host//",
        ] {
            assert!(server_uri(input).is_err(), "{input}");
        }
    }

    #[tokio::test]
    async fn interactive_stream_rejects_bad_message_then_half_closes() {
        exercise_stream(true).await;
    }

    #[tokio::test]
    async fn client_stream_rejects_multiple_responses_for_a_single_result() {
        exercise_stream(false).await;
    }

    async fn exercise_stream(server_streaming: bool) {
        // Reflection itself is a real bidirectional gRPC method. Use its
        // descriptor as a fixture without exposing internal RPCs in the UI.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let reflection = tonic_reflection::server::Builder::configure()
            .build_v1()
            .unwrap();
        let server = tokio::spawn(
            tonic::transport::Server::builder()
                .add_service(reflection)
                .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener)),
        );
        let mut schema = prost_reflect::prost_types::FileDescriptorSet::decode(
            tonic_reflection::pb::v1::FILE_DESCRIPTOR_SET,
        )
        .unwrap();
        // A mismatched local schema can declare a single reply for a streaming server.
        schema.file[0].service[0].method[0].server_streaming = Some(server_streaming);
        let descriptor = DescriptorPool::from_file_descriptor_set(schema).unwrap();
        let method = Method(
            descriptor
                .get_service_by_name("grpc.reflection.v1.ServerReflection")
                .unwrap()
                .methods()
                .next()
                .unwrap(),
        );
        assert!(method.can_send_more());
        let json = r#"{"listServices":""}"#;
        let job = Job::Invoke {
            endpoint,
            method,
            json: json.into(),
            metadata: String::new(),
        };
        let (commands, rx) = mpsc::channel(8);
        let (tx, mut events) = mpsc::channel(16);
        commands
            .send(Command::Text("invalid".into()))
            .await
            .unwrap();
        commands.send(Command::Text(json.into())).await.unwrap();
        commands.send(Command::Close).await.unwrap();
        let deadline = Duration::from_secs(4);
        let result = tokio::time::timeout(deadline, run(job, deadline, rx, &tx))
            .await
            .unwrap();
        if !server_streaming {
            assert!(result.unwrap_err().contains("multiple responses"));
            server.abort();
            return;
        }
        assert_eq!(result.unwrap(), "OK · 2 received");
        let mut invalid = 0;
        let mut received = 0;
        while let Ok(e) = events.try_recv() {
            match e {
                Event::Invalid(_) => invalid += 1,
                Event::Message(body) => {
                    assert!(body.contains("listServicesResponse"));
                    received += 1;
                }
                _ => (),
            }
        }
        assert_eq!(invalid, 1);
        assert_eq!(received, 2);
        server.abort();
    }
}
