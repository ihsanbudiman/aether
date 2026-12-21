use crate::local::{MAX_UPLOAD_BYTES, upload};
use model::{Auth, Body, Request, expand};
use reqwest::{
    Method, Url,
    header::{self, HeaderMap, HeaderName, HeaderValue},
    multipart::{Form, Part},
};
use std::collections::BTreeMap;

/// Build a fresh wire request from the tab snapshot. Never resolve a placeholder twice.
pub(super) fn build(
    client: &reqwest::Client,
    draft: Request,
    vars: &BTreeMap<String, String>,
) -> Result<reqwest::Request, String> {
    if draft.auth == Auth::Inherit {
        return Err("Resolve parent authorization before sending.".into());
    }
    let resolve = |text: &str| expand(text, vars);
    let method = Method::from_bytes(draft.method.as_bytes()).map_err(|_| "Invalid HTTP method.")?;
    let address = model::expand_url(draft.url.trim(), vars)?;
    let mut url = Url::parse(&address).map_err(|_| "Enter a complete HTTP or HTTPS URL.")?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || address.contains(['\n', '\r', '\0'])
    {
        return Err("Enter a complete HTTP or HTTPS URL.".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Remove credentials from the URL and use Authorization.".into());
    }

    if !draft.options.identity_path.is_empty() && url.scheme() != "https" {
        return Err("Client certificates require an HTTPS URL.".into());
    }
    let mut headers = HeaderMap::new();
    for row in draft.headers.iter().filter(|row| row.enabled) {
        if row.key.is_empty() && row.value.is_empty() {
            continue;
        }
        let name = name(&resolve(&row.key)?)?;
        if name == header::AUTHORIZATION
            && (draft.auth != Auth::None || headers.contains_key(&name))
        {
            return Err(
                "Choose one authorization source. Remove the duplicate Authorization header."
                    .into(),
            );
        }
        if name == header::TRANSFER_ENCODING || name == header::CONTENT_LENGTH {
            return Err("Remove Content-Length and Transfer-Encoding. The HTTP client sets message framing.".into());
        }
        headers
            .try_append(name, value(&resolve(&row.value)?)?)
            .map_err(|_| "Too many request headers.")?;
    }

    let (mut username, mut credential) = (String::new(), String::new());
    if draft.auth != Auth::None {
        credential = resolve(&draft.auth_value)?;
        if draft.auth != Auth::Basic && credential.trim().is_empty() {
            return Err("An authorization value is required.".into());
        }
        match draft.auth {
            Auth::Header => {
                let key = name(&resolve(&draft.auth_key)?)?;
                if headers.contains_key(&key) {
                    return Err("The API key conflicts with a request header.".into());
                }
                if key == header::TRANSFER_ENCODING || key == header::CONTENT_LENGTH {
                    return Err("Choose a different API key header.".into());
                }
                headers
                    .try_insert(key, value(&credential)?)
                    .map_err(|_| "Too many request headers.")?;
            }
            Auth::Query => {
                let key = resolve(&draft.auth_key)?;
                if key.trim().is_empty() {
                    return Err("Enter the API key parameter name.".into());
                }
                if url.query_pairs().any(|(name, _)| name == key) {
                    return Err("The API key conflicts with a query parameter.".into());
                }
                // Append the new pair without re-encoding the user's original query.
                url.query_pairs_mut().append_pair(&key, &credential);
            }
            Auth::Basic => {
                username = resolve(&draft.auth_key)?;
                if username.is_empty() || username.contains(':') {
                    return Err("Enter a Basic username with no colon.".into());
                }
            }
            Auth::None | Auth::Inherit | Auth::Bearer => {}
        }
    }

    if draft.body_kind == Body::Multipart {
        // reqwest supplies both the framing and a matching random boundary.
        if headers
            .get_all(header::CONTENT_TYPE)
            .iter()
            .any(|v| !v.as_bytes().eq_ignore_ascii_case(b"multipart/form-data"))
        {
            return Err("Remove the Content-Type header. The multipart boundary is generated automatically.".into());
        }
        headers.remove(header::CONTENT_TYPE);
    }
    let has_content_type = headers.contains_key(header::CONTENT_TYPE);
    let mut builder = client.request(method, url).headers(headers);
    builder = match draft.auth {
        Auth::Bearer => builder.bearer_auth(credential),
        Auth::Basic => builder.basic_auth(username, Some(credential)),
        _ => builder,
    };
    if draft.body_kind == Body::Multipart {
        builder = builder.multipart(multipart(&draft.parts, vars)?);
    } else if draft.body_kind == Body::Binary {
        if !has_content_type {
            builder = builder.header(header::CONTENT_TYPE, "application/octet-stream");
        }
        builder = builder.body(upload(&draft.file_path, MAX_UPLOAD_BYTES)?);
    } else if draft.body_kind != Body::None {
        let text = match draft.body_kind {
            Body::Form => model::expand_form(&draft.body, vars)?,
            Body::Json => resolve(&model::json_body::strip_comments(&draft.body)?)?,
            _ => resolve(&draft.body)?,
        };
        let mime = match draft.body_kind {
            Body::Json => {
                serde_json::from_str::<serde_json::Value>(&text).map_err(|e| {
                    format!(
                        "Invalid JSON at line {}, column {}. Use Raw to send it unchanged.",
                        e.line(),
                        e.column()
                    )
                })?;
                "application/json"
            }
            Body::Form => "application/x-www-form-urlencoded",
            Body::Raw => "text/plain; charset=utf-8",
            Body::None | Body::Multipart | Body::Binary => unreachable!(),
        };
        if !has_content_type {
            builder = builder.header(header::CONTENT_TYPE, mime);
        }
        builder = builder.body(text);
    }
    builder
        .build()
        .map_err(|_| "Invalid request headers or authorization value.".into())
}

fn name(key: &str) -> Result<HeaderName, String> {
    HeaderName::from_bytes(key.trim().as_bytes()).map_err(|_| "Invalid header name.".into())
}

fn value(text: &str) -> Result<HeaderValue, String> {
    let mut value = HeaderValue::from_str(text).map_err(|_| "Invalid header value.".to_string())?;
    value.set_sensitive(true);
    Ok(value)
}

fn multipart(parts: &[model::Part], vars: &BTreeMap<String, String>) -> Result<Form, String> {
    let mut form = Form::new();
    let mut remaining = MAX_UPLOAD_BYTES;
    let mut count = 0;
    for field in parts.iter().filter(|p| p.enabled) {
        count += 1;
        if count > 1024 {
            return Err("Choose at most 1024 multipart fields.".into());
        }
        let name = expand(&field.name, vars)?;
        if name.trim().is_empty() || name.len() > 1024 || name.chars().any(char::is_control) {
            return Err("Enter a valid multipart field name.".into());
        }
        let mut part = if field.file {
            let filename = std::path::Path::new(&field.value)
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.chars().any(char::is_control))
                .ok_or("Select an upload with a valid file name.")?;
            let data = upload(&field.value, remaining)?;
            remaining -= data.len();
            Part::bytes(data).file_name(filename.to_owned())
        } else {
            let text = expand(&field.value, vars)?;
            remaining = remaining
                .checked_sub(text.len())
                .ok_or("The upload exceeds the size limit.")?;
            Part::text(text)
        };
        let mime = if field.content_type.is_empty() && field.file {
            "application/octet-stream"
        } else {
            field.content_type.trim()
        };
        if !mime.is_empty() {
            if mime.len() > 512 || mime.chars().any(char::is_control) {
                return Err("Invalid multipart content type.".into());
            }
            part = part
                .mime_str(mime)
                .map_err(|_| "Invalid multipart content type.")?;
        }
        form = form.part(name, part);
    }
    if count == 0 {
        return Err("Add at least one enabled multipart field.".into());
    }
    Ok(form)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_encodes_only_substitutions_once() {
        let request = Request {
            url: "http://127.0.0.1/".into(),
            body_kind: Body::Form,
            body: "literal=%2f%20%2B&{{name}}=a%20{{value}}+b&flag&next={{next}}".into(),
            ..Default::default()
        };
        let vars = BTreeMap::from([
            ("name".into(), "a&b".into()),
            ("value".into(), "a &=+%2F".into()),
            ("next".into(), "{{value}}".into()),
        ]);
        let wire = build(&reqwest::Client::new(), request, &vars).unwrap();
        assert_eq!(
            wire.body().unwrap().as_bytes().unwrap(),
            b"literal=%2f%20%2B&a%26b=a%20a+%26%3D%2B%252F+b&flag&next=%7B%7Bvalue%7D%7D"
        );
    }
}
