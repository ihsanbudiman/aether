use super::{SharedAuth, SharedBody, SharedItem, SharedKind, SharedScheme};
use url::Url;

mod credentials;
use credentials::{check_field, check_form, check_text, reference, substitute};

const MAX_ROWS: usize = 1024;
const MAX_BYTES: usize = 1024 * 1024;

fn valid_id(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok_and(|uuid| !uuid.is_nil() && uuid.to_string() == id)
}

fn token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

impl SharedAuth {
    fn validate(&self, kind: &SharedKind) -> Result<(), String> {
        let valid = match self.scheme {
            SharedScheme::None | SharedScheme::Inherit => {
                self.key.is_empty() && self.value.is_empty()
            }
            SharedScheme::Bearer => self.key.is_empty() && reference(&self.value),
            SharedScheme::Basic => reference(&self.key) && reference(&self.value),
            SharedScheme::Header => token(&self.key) && reference(&self.value),
            SharedScheme::Query => {
                !self.key.is_empty()
                    && self
                        .key
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
                    && reference(&self.value)
            }
        };
        if !valid
            || self.key.len() > 256
            || self.value.len() > 256
            || self.key.contains(char::is_control)
            || self.value.contains(char::is_control)
            || matches!(kind, SharedKind::Grpc { .. }) && self.scheme == SharedScheme::Query
            || matches!(kind, SharedKind::WebSocket { .. })
                && !matches!(self.scheme, SharedScheme::None | SharedScheme::Inherit)
        {
            return Err(
                "Use a supported authorization scheme and variable references only.".into(),
            );
        }
        Ok(())
    }
}

impl SharedItem {
    /// Check the item in isolation. The owner of the snapshot checks the parent tree.
    pub fn validate(&self) -> Result<(), String> {
        if !valid_id(&self.id)
            || self
                .parent_id
                .as_deref()
                .is_some_and(|p| !valid_id(p) || p == self.id)
            || !self.is_folder() && self.parent_id.is_none()
        {
            return Err("Invalid shared item ID or parent.".into());
        }
        if self.name.trim().is_empty()
            || self.name.trim() != self.name
            || self.name.contains(char::is_control)
            || self.name.len() > 256
            || self.is_folder()
                && (self.name.contains('/') || matches!(self.name.as_str(), "." | ".."))
        {
            return Err("Invalid shared item name.".into());
        }
        let encoded = serde_json::to_string(self).map_err(|_| "Invalid shared item.")?;
        if self.description.len() > 64 * 1024 || encoded.len() > MAX_BYTES {
            return Err("Shared item or description is too large.".into());
        }
        if credentials::server_key(&encoded) {
            return Err("Never include a workspace server key in a shared item.".into());
        }
        check_text(&self.name)?;
        check_text(&self.description)?;
        self.auth.validate(&self.kind)?;
        match &self.kind {
            SharedKind::Folder {} => Ok(()),
            SharedKind::Http {
                method,
                url,
                params,
                headers,
                graphql,
                timeout,
                http_version,
                body,
            } => {
                if !token(method)
                    || method.len() > 64
                    || *timeout > 3600
                    || !matches!(http_version.as_str(), "Auto" | "HTTP/1.1" | "HTTP/2")
                    || *graphql && !matches!(body, SharedBody::Json { .. })
                    || params.len() > MAX_ROWS
                    || headers.len() > MAX_ROWS
                {
                    return Err("Invalid shared HTTP settings.".into());
                }
                check_endpoint(url, &self.kind)?;
                for row in headers {
                    check_header(&row.key, &row.value)?;
                    check_text(&row.description)?;
                }
                for row in params {
                    check_field(&row.key, &row.value)?;
                    check_text(&row.description)?;
                    if let Some(raw) = &row.raw {
                        check_form(raw)?;
                    }
                }
                body.validate()
            }
            SharedKind::Grpc {
                endpoint,
                method,
                metadata,
                timeout,
                message,
            } => {
                if !method.is_empty() && !grpc_method(method) {
                    return Err("Use a gRPC service and method name.".into());
                }
                check_protocol(&self.kind, endpoint, metadata, *timeout, message)
            }
            SharedKind::WebSocket {
                endpoint,
                headers,
                timeout,
                message,
                ..
            } => check_protocol(&self.kind, endpoint, headers, *timeout, message),
        }
    }
}

fn grpc_method(method: &str) -> bool {
    let identifier = |s: &str| {
        s.as_bytes().first().is_some_and(|c| !c.is_ascii_digit())
            && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    };
    method.len() <= 512
        && method
            .split_once('/')
            .is_some_and(|(service, call)| service.split('.').all(identifier) && identifier(call))
}

fn check_protocol(
    kind: &SharedKind,
    endpoint: &str,
    headers: &str,
    timeout: u64,
    message: &str,
) -> Result<(), String> {
    check_endpoint(endpoint, kind)?;
    if !(1..=3600).contains(&timeout) || headers.lines().count() > MAX_ROWS {
        return Err("Invalid shared protocol settings.".into());
    }
    for line in headers.lines().filter(|s| !s.trim().is_empty()) {
        let (key, value) = line
            .split_once(':')
            .ok_or("Invalid header or metadata line.")?;
        if line.contains(['\r', '\0']) {
            return Err("Invalid header or metadata line.".into());
        }
        check_header(key.trim(), value)?;
    }
    check_text(message)
}

fn check_header(name: &str, value: &str) -> Result<(), String> {
    if !token(name) || name.len() > 256 || value.contains(['\r', '\n', '\0']) {
        return Err("Use a static header name and a single-line value.".into());
    }
    check_field(name, value)
}

fn check_endpoint(text: &str, kind: &SharedKind) -> Result<(), String> {
    let invalid = "Use a valid endpoint without credentials.";
    if text.len() > 16 * 1024
        || text.contains('\\')
        || text.contains(char::is_control)
        || !matches!(kind, SharedKind::Http { .. }) && text.contains('@')
    {
        return Err(invalid.into());
    }
    // Check query values before replacing variables. The template need not have a literal origin.
    let template = substitute(text, "{{v}}")?;
    if let Some((_, query)) = template.split_once('?') {
        check_form(query.split('#').next().unwrap_or_default())?;
    }
    let mut target = template.replace("{{v}}", "1");
    let grpc = matches!(kind, SharedKind::Grpc { .. });
    let socket = matches!(kind, SharedKind::WebSocket { .. });
    if text.starts_with("{{") || grpc && !target.contains("://") {
        target.insert_str(0, if socket { "ws://" } else { "http://" });
    }
    let url = Url::parse(&target).map_err(|_| invalid)?;
    let valid = match kind {
        SharedKind::Http { .. } => matches!(url.scheme(), "http" | "https"),
        SharedKind::WebSocket { .. } => {
            matches!(url.scheme(), "ws" | "wss") && url.fragment().is_none()
        }
        SharedKind::Grpc { .. } => {
            matches!(url.scheme(), "http" | "https" | "grpc" | "grpcs")
                && matches!(url.path(), "" | "/")
                && url.query().is_none()
                && url.fragment().is_none()
        }
        SharedKind::Folder {} => false,
    };
    if !valid
        || !url.has_host()
        || url.port() == Some(0)
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid.into());
    }
    check_text(text)
}

impl SharedBody {
    fn validate(&self) -> Result<(), String> {
        match self {
            Self::Empty {} => Ok(()),
            Self::Json { text } | Self::Raw { text } => check_text(text),
            Self::Form { parts, .. } | Self::Multipart { parts } => {
                if let Self::Form { text, .. } = self {
                    check_form(text)?;
                }
                if parts.len() > MAX_ROWS {
                    return Err("Too many shared form fields.".into());
                }
                for part in parts {
                    if part.content_type.contains(char::is_control) {
                        return Err("Invalid content type.".into());
                    }
                    check_field(&part.name, &part.value)?;
                    check_text(&part.content_type)?;
                }
                Ok(())
            }
        }
    }
}
