//! Editable templates only. A descriptor, session or response is never part of a request.
use super::{Auth, FolderAuth, Request, Row, literal, sensitive};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ProtocolKind {
    Grpc { proto_path: String, method: String },
    WebSocket { binary: bool },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Protocol {
    pub kind: ProtocolKind,
    pub endpoint: String,
    pub headers: String,
    pub auth: FolderAuth,
    pub timeout: String,
    pub message: String,
}

fn header_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

fn safe_headers(raw: &str) -> bool {
    raw.lines().filter(|l| !l.trim().is_empty()).all(|line| {
        let Some((key, value)) = line.split_once(':') else {
            return false;
        };
        let key = key.trim();
        !line.contains(['\r', '\0'])
            && header_name(key)
            && !literal(&Row {
                key: key.into(),
                value: value.into(),
                ..Default::default()
            })
    })
}

pub(super) fn safe_endpoint(raw: &str) -> bool {
    // Also handle bare gRPC hosts and templated origins which URL parsers reject.
    if raw.contains(['@', '\\']) || raw.contains(char::is_control) {
        return false;
    }
    let Some((_, query)) = raw.split_once('?') else {
        return true;
    };
    url::form_urlencoded::parse(query.as_bytes()).all(|(key, value)| {
        !key.contains(['{', '}']) && (!sensitive(&key) || super::reference(&value))
    })
}

impl Protocol {
    pub fn label(&self) -> &'static str {
        match self.kind {
            ProtocolKind::Grpc { .. } => "gRPC",
            ProtocolKind::WebSocket { .. } => "WS",
        }
    }

    pub(super) fn sanitize(&mut self) {
        if !safe_endpoint(&self.endpoint) {
            self.endpoint.clear();
        }
        if !safe_headers(&self.headers) {
            self.headers.clear();
        }
        if !self.safe_auth() {
            self.auth = FolderAuth::default();
        }
        if !matches!(self.timeout.trim().parse::<u64>(), Ok(1..=3600)) {
            self.timeout = "30".into();
        }
    }

    fn safe_auth(&self) -> bool {
        self.auth.valid()
            && self.auth.scheme != Auth::Query
            && (self.auth.scheme != Auth::Header || header_name(&self.auth.key))
            && !self.auth.key.contains(char::is_control)
            && !self.auth.value.contains(char::is_control)
            && (!matches!(self.kind, ProtocolKind::WebSocket { .. })
                || matches!(self.auth.scheme, Auth::None | Auth::Inherit))
    }

    pub(super) fn validation_errors(&self, request: &Request) -> Vec<String> {
        let mut errors = Vec::new();
        if !safe_endpoint(&self.endpoint) {
            errors.push("Remove URL user info, dynamic query keys or literal credentials".into());
        }
        if !safe_headers(&self.headers) {
            errors.push("Use static header names and variable references for credentials".into());
        }
        if !self.safe_auth() {
            errors
                .push("Use variable references for authorization and a static API key name".into());
        }
        if !matches!(self.timeout.trim().parse::<u64>(), Ok(1..=3600)) {
            errors.push("Enter a timeout of 1–3600 seconds".into());
        }
        // Reject hidden HTTP state even when a caller bypasses the desktop editor.
        if request.method != self.label()
            || !request.url.is_empty()
            || !request.params.is_empty()
            || !request.headers.is_empty()
            || !request.parts.is_empty()
            || !request.file_path.is_empty()
            || !request.pre_script.is_empty()
            || !request.post_script.is_empty()
            || request.body_kind != super::Body::None
            || !request.body.is_empty()
            || request.auth != Auth::None
            || !request.auth_key.is_empty()
            || !request.auth_value.is_empty()
            || request.options != Default::default()
        {
            errors.push("Remove inactive HTTP fields".into());
        }
        errors
    }
}
