//! Only editable team fields. A collection is a folder without a parent.
use serde::{Deserialize, Serialize};

mod validation;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedItem {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub description: String,
    pub auth: SharedAuth,
    pub kind: SharedKind,
}

impl SharedItem {
    pub fn is_folder(&self) -> bool {
        matches!(self.kind, SharedKind::Folder {})
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum SharedKind {
    Folder {},
    Http {
        method: String,
        url: String,
        params: Vec<SharedParam>,
        headers: Vec<SharedHeader>,
        graphql: bool,
        /// Zero uses the local workspace timeout.
        timeout: u64,
        http_version: String,
        body: SharedBody,
    },
    Grpc {
        endpoint: String,
        method: String,
        metadata: String,
        timeout: u64,
        message: String,
    },
    WebSocket {
        endpoint: String,
        headers: String,
        timeout: u64,
        binary: bool,
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum SharedBody {
    Empty {},
    Json {
        text: String,
    },
    Raw {
        text: String,
    },
    Form {
        text: String,
        parts: Vec<SharedPart>,
    },
    Multipart {
        parts: Vec<SharedPart>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedPart {
    pub name: String,
    pub value: String,
    pub enabled: bool,
    pub content_type: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedHeader {
    pub key: String,
    pub value: String,
    pub description: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedParam {
    pub key: String,
    pub value: String,
    pub description: String,
    pub enabled: bool,
    /// Preserve flags, duplicate keys and the original percent encoding.
    pub raw: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedAuth {
    pub scheme: SharedScheme,
    pub key: String,
    pub value: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SharedScheme {
    #[default]
    None,
    Inherit,
    Bearer,
    Basic,
    Header,
    Query,
}
