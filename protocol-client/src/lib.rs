//! In-memory sessions for the native protocol workbench. Each worker owns its
//! runtime and connections. Dropping a session cancels pending network I/O.
#![forbid(unsafe_code)]

mod grpc;
mod websocket;

use http::{HeaderMap, HeaderName, HeaderValue};
use prost_reflect::MethodDescriptor;
use std::{
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot};

const MAX_MESSAGE: usize = 4 * 1024 * 1024;
const MAX_EVENT: usize = 64 * 1024;
const TRUNCATED: &str = "\n… preview limited to 64 KiB";
type Result<T> = std::result::Result<T, String>;
type Events = mpsc::Sender<Event>;

#[derive(Clone, Debug)]
pub struct Method(MethodDescriptor);

/// Use the same authority parsing as the wire client; never present a query or userinfo.
pub fn origin(endpoint: &str, socket: bool) -> Result<String> {
    let uri = if socket {
        websocket::server_uri(endpoint)?
    } else {
        grpc::server_uri(endpoint)?
    };
    let scheme = uri.scheme_str().ok_or("Missing endpoint scheme.")?;
    let authority = uri.authority().ok_or("Missing server address.")?;
    Ok(format!("{scheme}://{authority}"))
}

impl Method {
    pub fn name(&self) -> String {
        format!("{}/{}", self.0.parent_service().full_name(), self.0.name())
    }
    pub fn mode(&self) -> &'static str {
        match (self.0.is_client_streaming(), self.0.is_server_streaming()) {
            (false, false) => "Unary",
            (true, false) => "Client stream",
            (false, true) => "Server stream",
            (true, true) => "Bidirectional",
        }
    }
    pub fn can_send_more(&self) -> bool {
        self.0.is_client_streaming()
    }
    /// Emit the input message's protobuf JSON defaults, including zero-valued scalars.
    pub fn example_json(&self) -> std::result::Result<String, String> {
        let message = prost_reflect::DynamicMessage::new(self.0.input());
        let options = prost_reflect::SerializeOptions::new().skip_default_fields(false);
        let mut json = Vec::new();
        message
            .serialize_with_options(&mut serde_json::Serializer::pretty(&mut json), &options)
            .map_err(|_| "Cannot generate an example for this message.")?;
        String::from_utf8(json).map_err(|_| "Invalid JSON output.".into())
    }
    pub fn signature(&self) -> String {
        format!(
            "{} → {}",
            self.0.input().full_name(),
            self.0.output().full_name()
        )
    }
}

pub enum Job {
    Discover {
        endpoint: String,
        metadata: String,
        proto_path: String,
    },
    Invoke {
        endpoint: String,
        metadata: String,
        method: Method,
        json: String,
    },
    WebSocket {
        endpoint: String,
        headers: String,
    },
}
pub enum Command {
    Text(String),
    BinaryBase64(String),
    Close,
}
#[derive(Debug)]
pub enum Event {
    Catalog(Vec<Method>),
    Connected,
    Info(String),
    Message(String),
    Sent,
    Invalid(String),
    Finished(Result<String>),
}
pub struct Session {
    started: Instant,
    duration: Arc<OnceLock<Duration>>,
    events: mpsc::Receiver<Event>,
    commands: mpsc::Sender<Command>,
    cancel: Option<oneshot::Sender<()>>,
}

impl Session {
    pub fn start(job: Job, timeout: Duration) -> Result<Self> {
        let (tx, events) = mpsc::channel(16);
        let (commands, rx) = mpsc::channel(8);
        let (cancel, cancelled) = oneshot::channel();
        let started = Instant::now();
        let duration = Arc::new(OnceLock::new());
        let timing = duration.clone();
        std::thread::Builder::new()
            .name("protocol-session".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                let Ok(runtime) = runtime else {
                    let _ = tx.blocking_send(Event::Finished(Err(
                        "Cannot start network runtime.".into()
                    )));
                    return;
                };
                runtime.block_on(async {
                    let work = async {
                        let result = match job {
                            Job::WebSocket { endpoint, headers } => {
                                websocket::run(endpoint, &headers, timeout, rx, &tx).await
                            }
                            grpc_job => match tokio::time::timeout(
                                timeout,
                                grpc::run(grpc_job, timeout, rx, &tx),
                            )
                            .await
                            {
                                Ok(out) => out,
                                Err(_) => Err("Deadline exceeded.".into()),
                            },
                        };
                        // Stop the timer here so the next UI poll doesn't add its own delay.
                        let _ = timing.set(started.elapsed());
                        let _ = tx.send(Event::Finished(result)).await;
                    };
                    tokio::select! { _ = cancelled => (), _ = work => () }
                });
            })
            .map_err(|_| "Could not start the protocol worker.")?;
        Ok(Self {
            started,
            duration,
            events,
            commands,
            cancel: Some(cancel),
        })
    }
    pub fn elapsed(&self) -> Duration {
        self.duration
            .get()
            .copied()
            .unwrap_or_else(|| self.started.elapsed())
    }
    pub fn send(&self, command: Command) -> Result<()> {
        self.commands
            .try_send(command)
            .map_err(|_| "Session closed or busy. Try again.".into())
    }
    pub fn poll(&mut self) -> Option<Event> {
        self.cancel.as_ref()?;
        let event = match self.events.try_recv() {
            Ok(event) => event,
            Err(mpsc::error::TryRecvError::Empty) => return None,
            Err(mpsc::error::TryRecvError::Disconnected) => {
                Event::Finished(Err("Session ended unexpectedly.".into()))
            }
        };
        if matches!(event, Event::Finished(_)) {
            self.cancel.take();
        }
        Some(event)
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(());
        }
    }
}

fn headers(raw: &str, websocket: bool) -> Result<HeaderMap> {
    if raw.len() > 32768 {
        return Err("Headers exceed 32 KiB.".into());
    }
    let mut map = HeaderMap::new();
    for (index, line) in raw.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let error = || format!("Invalid header on line {}. Use name: value.", index + 1);
        let (k, v) = line.split_once(':').ok_or_else(error)?;
        let name = HeaderName::from_bytes(k.trim().as_bytes()).map_err(|_| error())?;
        if matches!(
            name.as_str(),
            "host"
                | "connection"
                | "upgrade"
                | "transfer-encoding"
                | "content-length"
                | "te"
                | "trailer"
        ) || (name.as_str().starts_with("sec-websocket-")
            && !(websocket && name.as_str() == "sec-websocket-protocol"))
            || name.as_str().starts_with("grpc-")
        {
            return Err(format!(
                "Header on line {} is managed by the protocol.",
                index + 1
            ));
        }
        let value = HeaderValue::from_str(v.trim()).map_err(|_| error())?;
        map.append(name, value);
    }
    Ok(map)
}
fn clip(mut text: String) -> String {
    if text.len() > MAX_EVENT {
        text.truncate(text.floor_char_boundary(MAX_EVENT));
        text.push_str(TRUNCATED);
        text.shrink_to_fit();
    }
    text
}
fn display_headers(map: &HeaderMap) -> String {
    let mut lines = Vec::new();
    for (name, value) in map {
        let value = if matches!(
            name.as_str(),
            "authorization" | "proxy-authorization" | "cookie" | "set-cookie" | "x-api-key"
        ) {
            "[redacted]"
        } else {
            value.to_str().unwrap_or("[binary]")
        };
        lines.push(format!("{name}: {value}"));
    }
    clip(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipped_events_release_the_full_message_allocation() {
        let text = format!(
            "{}🧪{}",
            "x".repeat(MAX_EVENT - 1),
            "y".repeat(MAX_MESSAGE - MAX_EVENT)
        );
        let preview = clip(text);
        assert!(preview.ends_with("x\n… preview limited to 64 KiB"));
        assert!(
            preview.capacity() <= 2 * MAX_EVENT,
            "retained {} bytes",
            preview.capacity()
        );
    }
}
