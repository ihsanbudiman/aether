//! The loopback redirect listener exits on completion, cancellation or timeout.
use super::grant::{self, Code, Form};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{Duration, Instant},
};
use url::Url;

pub(super) struct Login {
    pub url: String,
    pub redirect: String,
    pub result: Receiver<Result<Code, &'static str>>,
    _lifetime: mpsc::Sender<()>,
}

pub(super) fn start(form: &Form) -> Result<Login, &'static str> {
    form.check()?;
    let port = match form.port.trim() {
        "" => 0,
        value => value
            .parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or("Use a callback port from 1 to 65535 or leave blank.")?,
    };
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|_| "Callback port is unavailable. Try a different port.")?;
    let error = "Could not start the loopback callback listener.";
    listener.set_nonblocking(true).map_err(|_| error)?;
    let host = listener.local_addr().map_err(|_| error)?.to_string();
    let redirect = format!("http://{host}/callback");
    let verifier = grant::random()?;
    let state = grant::random()?;
    let url = form.login(&redirect, &state, &verifier)?;
    let (send, result) = mpsc::channel();
    let (lifetime, cancelled) = mpsc::channel();
    let uri = redirect.clone();
    thread::Builder::new()
        .name("oauth-loopback".into())
        .spawn(move || {
            let started = Instant::now();
            let result = loop {
                if !matches!(cancelled.try_recv(), Err(TryRecvError::Empty)) {
                    return;
                }
                if started.elapsed() > Duration::from_secs(300) {
                    break Err("Authorization timed out. Start again.");
                }
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        if let Some(outcome) = receive(&mut stream, &host, &state) {
                            break outcome.map(|value| Code {
                                value,
                                redirect: uri,
                                verifier,
                            });
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(45));
                    }
                    Err(_) => break Err("Could not receive the authorization callback."),
                }
            };
            let _ = send.send(result);
        })
        .map_err(|_| error)?;
    Ok(Login {
        url,
        redirect,
        result,
        _lifetime: lifetime,
    })
}

fn receive(
    stream: &mut TcpStream,
    host: &str,
    state: &str,
) -> Option<Result<String, &'static str>> {
    // BSD sockets can inherit the listener's nonblocking flag. The bounded
    // reads below must wait for the browser to finish writing its headers.
    stream.set_nonblocking(false).ok()?;
    stream
        .set_write_timeout(Some(Duration::from_secs(1)))
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut data = [0; 16 * 1024];
    let mut end = 0;
    while end < data.len() && Instant::now() < deadline {
        stream
            .set_read_timeout(Some(deadline.saturating_duration_since(Instant::now())))
            .ok()?;
        let n = stream.read(&mut data[end..]).ok()?;
        if n == 0 {
            return None;
        }
        end += n;
        if data[..end].windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    let result = std::str::from_utf8(&data[..end])
        .ok()
        .and_then(|s| parse(s, host, state));
    let (status, body) = match &result {
        Some(Ok(_)) => (
            "200 OK",
            "Authorization received. Return to Aether API Client.",
        ),
        Some(Err(_)) => (
            "400 Bad Request",
            "Authorization declined. Return to Aether API Client.",
        ),
        None => (
            "400 Bad Request",
            "Invalid callback. Return to the authorization page.",
        ),
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    result
}

// Ignore unrelated local traffic and stale callbacks without consuming the flow.
fn parse(request: &str, host: &str, state: &str) -> Option<Result<String, &'static str>> {
    let mut lines = request.split_once("\r\n\r\n")?.0.lines();
    let target = lines
        .next()?
        .strip_prefix("GET /callback?")?
        .strip_suffix(" HTTP/1.1")?;
    let mut hosts = lines
        .filter_map(|line| line.split_once(':'))
        .filter(|(k, _)| k.eq_ignore_ascii_case("host"));
    if hosts.next()?.1.trim() != host || hosts.next().is_some() || target.contains('#') {
        return None;
    }
    let url = Url::parse(&format!("http://{host}/callback?{target}")).ok()?;
    let mut returned = None;
    let mut code = None;
    let mut rejected = false;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "state" if returned.is_none() => returned = Some(value),
            "code" if code.is_none() && !value.is_empty() => code = Some(value.into_owned()),
            "state" | "code" => return None,
            "error" => rejected = true,
            _ => (),
        }
    }
    if returned? != state {
        return None;
    }
    if rejected {
        Some(Err(
            "Authorization was declined. Check the grant and try again.",
        ))
    } else {
        code.map(Ok)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_waits_for_a_fragmented_browser_request_on_nonblocking_sockets() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let mut browser = TcpStream::connect(&host).unwrap();
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_nonblocking(true).unwrap();
        browser
            .write_all(b"GET /callback?code=ok&state=nonce HTTP/1.1\r\n")
            .unwrap();
        let writer = thread::spawn({
            let host = host.clone();
            move || {
                thread::sleep(Duration::from_millis(30));
                write!(browser, "Host: {host}\r\n\r\n").unwrap();
                let mut reply = String::new();
                browser.read_to_string(&mut reply).unwrap();
                reply
            }
        });
        let outcome = receive(&mut stream, &host, "nonce");
        drop(stream);
        assert_eq!(outcome, Some(Ok("ok".into())));
        assert!(writer.join().unwrap().starts_with("HTTP/1.1 200 OK"));
    }

    #[test]
    fn callback_requires_exact_host_nonce_and_one_code() {
        let parse_query = |query: &str, host: &str| {
            parse(
                &format!("GET /callback?{query} HTTP/1.1\r\nHost: {host}\r\n\r\n"),
                "127.0.0.1:42",
                "nonce",
            )
        };
        for query in [
            "code=a",
            "code=a&state=wrong",
            "code=a&code=b&state=nonce",
            "state=nonce&state=nonce&code=a",
        ] {
            assert!(parse_query(query, "127.0.0.1:42").is_none());
        }
        assert!(parse_query("code=a&state=nonce", "untrusted").is_none());
        assert_eq!(
            parse_query("state=nonce&code=ok%2B", "127.0.0.1:42")
                .unwrap()
                .unwrap(),
            "ok+"
        );
        assert!(
            parse_query("state=nonce&error=denied", "127.0.0.1:42")
                .unwrap()
                .is_err()
        );
    }
}
