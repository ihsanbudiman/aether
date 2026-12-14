use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{Message, client::IntoClientRequest, protocol::WebSocketConfig},
};

pub(super) fn server_uri(endpoint: &str) -> Result<http::Uri> {
    let invalid = "Enter a ws:// or wss:// URL without credentials.";
    let uri = endpoint.trim().parse::<http::Uri>().map_err(|_| invalid)?;
    let authority = uri.authority().ok_or(invalid)?;
    if !matches!(uri.scheme_str(), Some("ws" | "wss"))
        || authority.as_str().contains('@')
        || authority.host().is_empty()
    {
        return Err(invalid.into());
    }
    // The connector falls back to 80/443 when an explicit port fails to parse.
    if authority.port_u16() == Some(0)
        || (authority.port().is_none() && authority.host() != authority.as_str())
    {
        return Err("Enter a WebSocket port from 1 to 65535.".into());
    }
    Ok(uri)
}

fn binary_preview(bytes: &[u8]) -> String {
    // Three input bytes yield four base64 characters.
    let prefix = &bytes[..bytes.len().min(MAX_EVENT / 4 * 3)];
    clip(format!(
        "{} bytes · base64\n{}",
        bytes.len(),
        STANDARD.encode(prefix)
    ))
}

pub(super) async fn run(
    endpoint: String,
    raw: &str,
    timeout: Duration,
    mut rx: mpsc::Receiver<Command>,
    tx: &Events,
) -> Result<String> {
    let mut request = server_uri(&endpoint)?
        .into_client_request()
        .map_err(|_| "Enter a ws:// or wss:// URL.")?;
    for (k, v) in &headers(raw, true)? {
        request.headers_mut().append(k, v.clone());
    }
    let config = WebSocketConfig::default()
        .max_frame_size(Some(MAX_MESSAGE))
        .max_message_size(Some(MAX_MESSAGE));
    let (socket, handshake) = tokio::time::timeout(
        timeout,
        connect_async_with_config(request, Some(config), true),
    )
    .await
    .map_err(|_| "Handshake timed out.")?
    .map_err(|e| match e {
        tokio_tungstenite::tungstenite::Error::Http(response) => {
            format!("Server refused the handshake: {}", response.status())
        }
        _ => "WebSocket handshake failed. Check the URL, TLS and headers.".into(),
    })?;
    let _ = tx
        .send(Event::Info(format!(
            "{}\n{}",
            handshake.status(),
            display_headers(handshake.headers())
        )))
        .await;
    let _ = tx.send(Event::Connected).await;
    // A large frame can fill the peer's receive window. Keep polling inbound
    // frames while that write is pending, without dropping or retrying it.
    let (mut writer, mut reader) = socket.split();
    let outgoing = async {
        loop {
            let message = match rx.recv().await {
                Some(Command::Text(text)) if text.len() <= MAX_MESSAGE => {
                    Message::Text(text.into())
                }
                Some(Command::BinaryBase64(b64)) if b64.len() <= MAX_MESSAGE * 2 => {
                    match STANDARD.decode(b64.trim()) {
                        Ok(bytes) if bytes.len() <= MAX_MESSAGE => Message::Binary(bytes.into()),
                        _ => {
                            let _ = tx
                                .send(Event::Invalid("Enter valid base64 for up to 4 MiB.".into()))
                                .await;
                            continue;
                        }
                    }
                }
                Some(Command::Close) | None => {
                    writer.close().await.map_err(|_| "Close failed.")?;
                    return Ok("Disconnected".into());
                }
                _ => {
                    let _ = tx
                        .send(Event::Invalid("Message exceeds 4 MiB.".into()))
                        .await;
                    continue;
                }
            };
            writer
                .send(message)
                .await
                .map_err(|_| "Could not send the WebSocket message.")?;
            let _ = tx.send(Event::Sent).await;
        }
    };
    let incoming = async {
        while let Some(message) = reader.next().await {
            let event = match message
                .map_err(|_| "WebSocket connection interrupted or message exceeds 4 MiB.")?
            {
                Message::Text(s) => Event::Message(if s.len() > MAX_EVENT {
                    format!("{}{TRUNCATED}", &s[..s.floor_char_boundary(MAX_EVENT)])
                } else {
                    s.to_string()
                }),
                Message::Binary(bytes) => Event::Message(binary_preview(&bytes)),
                Message::Close(reason) => {
                    return Ok(reason.map_or_else(
                        || "Disconnected".into(),
                        |f| format!("Closed · {} {}", u16::from(f.code), f.reason),
                    ));
                }
                // Tungstenite flushes its automatic pong on the next read.
                _ => continue,
            };
            if tx.send(event).await.is_err() {
                break;
            }
        }
        Ok("Disconnected".into())
    };
    let result = tokio::select! {
        sent = outgoing => return sent,
        received = incoming => received,
    };
    // Finish a peer-initiated close, but don't strand the session if the
    // remote endpoint has already stopped reading.
    if result.is_ok() {
        let _ = tokio::time::timeout(Duration::from_secs(1), writer.flush()).await;
    }
    result
}
