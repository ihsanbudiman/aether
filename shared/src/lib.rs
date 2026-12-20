//! Version 1 of the Aether workspace API. Never serialize the local workspace here.
#![forbid(unsafe_code)]

mod item;
pub use item::*;

use serde::{Deserialize, Serialize};

pub const API_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Viewer,
    Editor,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Info {
    pub instance_id: String,
    pub name: String,
    pub versions: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assignment {
    pub id: String,
    pub name: String,
    pub role: Role,
    pub revision: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Memberships {
    pub member_id: String,
    #[serde(default)]
    pub member_name: String,
    pub workspaces: Vec<Assignment>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionedItem {
    pub id: String,
    pub version: u64,
    #[serde(default)]
    pub author: String,
    /// Server time in Unix seconds. Older copies have no timestamp.
    #[serde(default)]
    pub saved_at: i64,
    /// None is a deletion marker.
    pub item: Option<SharedItem>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub revision: u64,
    pub items: Vec<VersionedItem>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mutation {
    pub operation_id: String,
    pub action: Action,
    pub item: Option<SharedItem>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Create,
    Update,
    Delete,
    Restore,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Receipt {
    pub revision: u64,
    pub version: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Revision {
    pub revision: u64,
    pub author: String,
    pub saved_at: i64,
    pub action: Action,
    pub entry: VersionedItem,
}
