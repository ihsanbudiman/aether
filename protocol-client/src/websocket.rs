use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{Message, client::IntoClientRequest, protocol::WebSocketConfig},
};

pub(super) async fn run(
    endpoint: String,
    raw: &str,
    timeout: Duration,
    mut rx: mpsc::Receiver<Command>,
    tx: &Events,
) -> Result<String> {
    let mut request = endpoint
        .trim()
        .into_client_request()
        .map_err(|_| "Enter a ws:// or wss:// URL.")?;
    if !matches!(request.uri().scheme_str(), Some("ws" | "wss"))
        || request
            .uri()
            .authority()
            .is_none_or(|a| a.as_str().contains('@'))
    {
        return Err("Enter a ws:// or wss:// URL without credentials.".into());
    }
    for (k, v) in &headers(raw, true)? {
        request.headers_mut().append(k, v.clone());
    }
    let config = WebSocketConfig::default()
        .max_frame_size(Some(MAX_MESSAGE))
        .max_message_size(Some(MAX_MESSAGE));
    let (mut socket, handshake) = tokio::time::timeout(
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
    loop {
        tokio::select! {
            command=rx.recv()=>{
                let message=match command {
                    Some(Command::Text(text)) if text.len()<=MAX_MESSAGE=>Message::Text(text.into()),
                    Some(Command::BinaryBase64(b64)) if b64.len()<=MAX_MESSAGE*2=>match STANDARD.decode(b64.trim()) {
                        Ok(bytes) if bytes.len()<=MAX_MESSAGE=>Message::Binary(bytes.into()),
                        _=>{let _=tx.send(Event::Invalid("Enter valid base64 for up to 4 MiB.".into())).await;continue}
                    },
                    Some(Command::Close)|None=> {
                        socket.close(None).await.map_err(|_|"Close failed.")?;
                        return Ok("Disconnected".into())
                    },
                    _=>{let _=tx.send(Event::Invalid("Message exceeds 4 MiB.".into())).await;continue}
                };
                socket.send(message).await.map_err(|_|"Could not send the WebSocket message.")?;
                let _=tx.send(Event::Sent).await;
            }
            incoming=socket.next()=>{
                let Some(message)=incoming else{return Ok("Disconnected".into())};
                let event=match message.map_err(|_|"WebSocket connection interrupted or message exceeds 4 MiB.")? {
                    Message::Text(s)=>Event::Message(clip(s.to_string())),
                    Message::Binary(bytes)=>Event::Message(clip(format!("{} bytes · base64\n{}",bytes.len(),STANDARD.encode(bytes)))),
                    Message::Close(reason)=>{
                        let _=socket.flush().await;
                        return Ok(reason.map_or_else(||"Disconnected".into(), |f|format!("Closed · {} {}",u16::from(f.code),f.reason)))
                    }
                    Message::Ping(_)=>{socket.flush().await.map_err(|_|"Cannot send pong.")?;continue},
                    _=>continue,
                };
                if tx.send(event).await.is_err(){return Ok("Disconnected".into())}
            }
        }
    }
}
