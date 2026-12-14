use crate::{classify, cookies::SessionCookies};
use model::RequestOptions;
use reqwest::{Client, Method, Request, Response, Url, header};
use std::time::Instant;

pub(super) fn target(response: &Response) -> Option<Url> {
    if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    let location = response
        .headers()
        .get(header::LOCATION)?
        .to_str()
        .ok()?
        .trim();
    if location.is_empty() || location.chars().any(char::is_control) {
        return None;
    }
    let url = response.url().join(location).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

/// Only replay bodyless reads. A write can become a fresh GET when the
/// server explicitly redirects it that way. Never replay an upload.
pub(super) async fn execute(
    http: &Client,
    mut request: Request,
    options: &RequestOptions,
    jar: &SessionCookies,
    recent: &crate::timing::Recent,
) -> Result<(Response, Vec<crate::Hop>, Instant), String> {
    let mut cookies = options.cookies;
    let mut hops = Vec::new();
    loop {
        let mut headers = request.headers().clone();
        let method = request.method().clone();
        let has_body = request.body().is_some();
        if cookies
            && !headers.contains_key(header::COOKIE)
            && let Some(value) = jar.header(request.url())?
        {
            request
                .headers_mut()
                .try_insert(header::COOKIE, value)
                .map_err(|_| "Too many request headers.")?;
        }
        let start = Instant::now();
        let response = http.execute(request).await.map_err(classify)?;
        hops.push(crate::Hop {
            status: response.status().as_u16(),
            headers: start.elapsed(),
            first_body: None,
            body: None,
            connection: recent.observe(&response),
        });
        if cookies {
            for h in response.headers().get_all(header::SET_COOKIE) {
                if let Ok(text) = h.to_str() {
                    let _ = jar.set(response.url(), text);
                }
            }
        }
        if !options.follow_redirects {
            return Ok((response, hops, start));
        }
        let Some(next) = target(&response) else {
            return Ok((response, hops, start));
        };
        let same = response.url().origin() == next.origin();
        if (response.url().scheme() == "https" && next.scheme() != "https")
            || (!same && (!options.identity_path.is_empty() || !options.ca_path.is_empty()))
        {
            return Ok((response, hops, start));
        }
        let status = response.status().as_u16();
        let next_method =
            if status == 303 || (matches!(status, 301 | 302) && method == Method::POST) {
                if method == Method::HEAD {
                    Method::HEAD
                } else {
                    Method::GET
                }
            } else if !has_body && matches!(method, Method::GET | Method::HEAD) {
                method
            } else {
                return Ok((response, hops, start));
            };
        if hops.len() > usize::from(options.max_redirects) {
            return Err(
                "Redirect limit reached. Check the URL or change the redirect limit.".into(),
            );
        }
        request = Request::new(next_method, next);
        if same {
            for key in [
                header::HOST,
                header::CONTENT_LENGTH,
                header::CONTENT_TYPE,
                header::CONTENT_ENCODING,
                header::TRANSFER_ENCODING,
                header::EXPECT,
            ] {
                headers.remove(key);
            }
            *request.headers_mut() = headers;
        } else {
            // Even an arbitrary custom header may carry a credential. Start
            // with no user headers and leave session cookies off from now on.
            cookies = false;
        }
    }
}
