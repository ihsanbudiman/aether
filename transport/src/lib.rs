//! HTTP(S) execution for the native client. No dependency on UI or persistent storage.
#![forbid(unsafe_code)]

use std::{
    collections::BTreeMap,
    error::Error,
    io::{self, Write},
    path::PathBuf,
    time::{Duration, Instant},
};

use model::Request;
use reqwest::header;
use tokio::runtime::{Builder, Runtime};
use tokio_util::sync::CancellationToken;

mod cookies;
mod download;
use download::Download;
mod local;
mod options;
mod prepare;
mod redirects;
mod timing;
pub use timing::{Connection, Hop};

pub use local::MAX_UPLOAD_BYTES;

pub const MAX_PREVIEW_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_JSON_BYTES: usize = 1024 * 1024;

/// Headers and body stay in memory unless the user explicitly saves the response.
pub struct Response {
    pub status: u16,
    pub redirect: Option<String>,
    pub reason: String,
    pub elapsed_ms: u64,
    pub headers_ms: u64,
    pub redirects: Vec<u16>,
    pub hops: Vec<Hop>,
    pub bytes: usize,
    pub headers: Vec<(String, String)>,
    pub raw: String,
    // Text normally owns its exact bytes through raw. Keep the original buffer
    // only when displaying it as text would lose data.
    pub binary_body: Option<Vec<u8>>,
    pub pretty: Option<String>,
    pub truncated: bool,
    pub binary: bool,
    pub protocol: String,
}

impl Response {
    /// Decoded response bytes held in memory, capped at MAX_PREVIEW_BYTES.
    /// For a truncated download only the file contains the complete response.
    pub fn body_bytes(&self) -> &[u8] {
        self.binary_body.as_deref().unwrap_or(self.raw.as_bytes())
    }
}

#[derive(Clone)]
pub struct Client {
    runtime: std::sync::Arc<Runtime>,
    http: reqwest::Client,
    cookies: cookies::SessionCookies,
    recent: timing::Recent,
}

/// Cancelling stops the local operation. A server may have already accepted a write.
pub struct Cancel(CancellationToken);

impl Cancel {
    pub fn cancel(&self) {
        self.0.cancel();
    }
}

impl Client {
    pub fn new() -> Result<Self, String> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("api-transport")
            .enable_all()
            .build()
            .map_err(|_| "Could not start the HTTP runtime.")?;
        Ok(Self {
            runtime: std::sync::Arc::new(runtime),
            http: options::base()?,
            cookies: Default::default(),
            recent: Default::default(),
        })
    }

    pub fn clear_cookies(&self) {
        self.cookies.clear();
    }

    /// Returns just the cookies applicable to this URL, including its path.
    pub fn cookies_for(&self, url: &str) -> Vec<(String, String)> {
        cookies::origin(url)
            .map(|u| self.cookies.values(&u))
            .unwrap_or_default()
    }

    /// Set-Cookie syntax, including Max-Age=0 to remove a matching cookie.
    pub fn set_cookie(&self, url: &str, set_cookie: &str) -> Result<(), String> {
        self.cookies.set(&cookies::origin(url)?, set_cookie)
    }

    /// Takes a snapshot and runs it entirely off the UI thread. The completion callback
    /// also runs on a worker. The caller fences it by tab and run ID when applying it.
    pub fn send(
        &self,
        request: Request,
        vars: BTreeMap<String, String>,
        timeout_secs: u64,
        complete: impl FnOnce(Result<Response, String>) + Send + 'static,
    ) -> Cancel {
        self.execute(
            request,
            vars,
            timeout_secs,
            None,
            MAX_PREVIEW_BYTES,
            complete,
        )
    }

    /// Metadata queries have a smaller decoded response ceiling than the viewer.
    pub fn send_metadata(
        &self,
        request: Request,
        vars: BTreeMap<String, String>,
        timeout_secs: u64,
        complete: impl FnOnce(Result<Response, String>) + Send + 'static,
    ) -> Cancel {
        self.execute(request, vars, timeout_secs, None, MAX_JSON_BYTES, complete)
    }

    /// Stream a decoded HTTP response to a new, private file. The result
    /// includes the complete byte count and a bounded in-memory preview.
    pub fn download(
        &self,
        request: Request,
        vars: BTreeMap<String, String>,
        timeout_secs: u64,
        path: PathBuf,
        complete: impl FnOnce(Result<Response, String>) + Send + 'static,
    ) -> Cancel {
        self.execute(
            request,
            vars,
            timeout_secs,
            Some(path),
            MAX_PREVIEW_BYTES,
            complete,
        )
    }

    fn execute(
        &self,
        request: Request,
        vars: BTreeMap<String, String>,
        timeout_secs: u64,
        path: Option<PathBuf>,
        limit: usize,
        complete: impl FnOnce(Result<Response, String>) + Send + 'static,
    ) -> Cancel {
        let token = CancellationToken::new();
        let cancelled = token.clone();
        let http = self.http.clone();
        let jar = self.cookies.clone();
        let recent = self.recent.clone();
        let timeout_secs = match request.options.timeout {
            0 => timeout_secs,
            secs => secs,
        };
        self.runtime.spawn(async move {
            let operation = async {
                if request.protocol.is_some() {
                    return Err("HTTP transport cannot send protocol requests.".into());
                }
                // Reading uploads and initializing a private TLS pool may block.
                // Keep network execution outside this job so cancellation or a
                // timeout during preparation never starts the transfer.
                let (http, request, opts, download) = tokio::task::spawn_blocking(move || {
                    let opts = request.options.clone();
                    let http = options::configure(http, &opts)?;
                    let wire = prepare::build(&http, request, &vars)?;
                    let download = path.map(Download::new).transpose()?;
                    Ok::<_, String>((http, wire, opts, download))
                })
                .await
                .map_err(|_| "Could not prepare the request.")??;
                let started = Instant::now();
                let (response, hops, final_start) =
                    redirects::execute(&http, request, &opts, &jar, &recent).await?;
                read(response, started, download, hops, final_start, limit).await
            };
            let result = tokio::select! {
                biased;
                _ = cancelled.cancelled() => Err("Request cancelled.".into()),
                result = tokio::time::timeout(Duration::from_secs(timeout_secs), operation) => {
                    result.unwrap_or_else(|_| Err("Request timed out.".into()))
                }
            };
            complete(result);
        });
        Cancel(token)
    }
}

/// Inspect the error chain for a category only. Never surface a library error
/// verbatim because URLs, hostnames and even query strings can contain secrets.
fn classify(error: reqwest::Error) -> String {
    if error.is_timeout() {
        return "Request timed out.".into();
    }
    if error.is_connect() {
        let mut source = error.source();
        while let Some(inner) = source {
            if let Some(io) = inner.downcast_ref::<std::io::Error>() {
                use std::io::ErrorKind;
                match io.kind() {
                    ErrorKind::ConnectionRefused => return "Connection refused. Check that the service is listening on this port.".into(),
                    ErrorKind::NetworkUnreachable | ErrorKind::HostUnreachable => return "Network unreachable. Check your connection or VPN.".into(),
                    ErrorKind::ConnectionReset => return "Connection reset by the peer. Check the scheme and port.".into(),
                    _ => {}
                }
            }
            let message = inner.to_string().to_ascii_lowercase();
            if message.contains("dns")
                || message.contains("lookup address")
                || message.contains("name resolution")
            {
                return "DNS lookup failed. Check the host name.".into();
            }
            if message.contains("certificate")
                || message.contains("tls")
                || message.contains("handshake")
            {
                return "TLS handshake failed. Check the server certificate.".into();
            }
            source = inner.source();
        }
        return "Connection failed. Check the address and port.".into();
    }
    if error.is_decode() || error.is_body() {
        return "Could not read or decode the response body.".into();
    }
    "HTTP transfer failed.".into()
}

async fn read(
    mut res: reqwest::Response,
    started: Instant,
    mut download: Option<Download>,
    mut hops: Vec<Hop>,
    final_start: Instant,
    limit: usize,
) -> Result<Response, String> {
    let headers_ms = started.elapsed().as_millis() as u64;
    let (last, followed) = hops.split_last_mut().expect("a response has a final hop");
    let redirects = followed.iter().map(|hop| hop.status).collect();
    let status = res.status();
    let redirect = redirects::target(&res).map(String::from);
    let protocol = format!("{:?}", res.version());
    let headers = res
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_owned(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect();
    let mut bytes = Vec::new();
    let mut truncated = false;
    let mut total = 0usize;
    while let Some(part) = res.chunk().await.map_err(classify)? {
        if !part.is_empty() && last.first_body.is_none() {
            last.first_body = Some(final_start.elapsed());
        }
        if let Some(file) = &mut download {
            total = total
                .checked_add(part.len())
                .ok_or("The download exceeds the supported file size.")?;
            file.append(&part).await?;
        }
        let remaining = limit - bytes.len();
        bytes.extend_from_slice(&part[..part.len().min(remaining)]);
        if part.len() > remaining {
            truncated = true;
            if download.is_none() {
                break;
            }
        }
    }
    last.body = Some(final_start.elapsed().saturating_sub(last.headers));
    let size = if let Some(file) = download {
        file.finish().await?;
        total
    } else {
        bytes.len()
    };
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let mime = res
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let binary_type = matches!(
        mime.as_str(),
        "application/octet-stream" | "application/pdf" | "application/zip"
    ) || (mime.starts_with("image/") && mime != "image/svg+xml")
        || mime.starts_with("audio/")
        || mime.starts_with("video/");
    let (raw, binary_body, binary) = if binary_type || bytes.contains(&0) {
        (String::new(), Some(bytes), true)
    } else {
        match String::from_utf8(bytes) {
            Ok(text) => (text, None, false),
            Err(e) if truncated && e.utf8_error().error_len().is_none() => {
                let valid = e.utf8_error().valid_up_to();
                let preview = String::from_utf8_lossy(&e.as_bytes()[..valid]).into_owned();
                (preview, Some(e.into_bytes()), false)
            }
            Err(e) => (String::new(), Some(e.into_bytes()), true),
        }
    };
    let pretty = if !truncated && !binary && size <= MAX_JSON_BYTES {
        pretty_json(&raw)
    } else {
        None
    };
    Ok(Response {
        status: status.as_u16(),
        redirect,
        reason: status.canonical_reason().unwrap_or_default().into(),
        elapsed_ms,
        headers_ms,
        redirects,
        hops,
        bytes: size,
        headers,
        raw,
        binary_body,
        pretty,
        truncated,
        binary,
        protocol,
    })
}

/// Even a small, deeply nested JSON array can produce a very large amount of
/// indentation. Fall back to raw text before the formatted view exceeds the cap.
fn pretty_json(raw: &str) -> Option<String> {
    struct Preview(Vec<u8>);

    impl Write for Preview {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if bytes.len() > MAX_PREVIEW_BYTES - self.0.len() {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let value = serde_json::from_str::<serde_json::Value>(raw).ok()?;
    let mut out = Preview(Vec::with_capacity(raw.len()));
    serde_json::to_writer_pretty(&mut out, &value).ok()?;
    String::from_utf8(out.0).ok()
}
