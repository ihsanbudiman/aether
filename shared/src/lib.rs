//! Version 1 of the Aether workspace API. Never serialize the local workspace here.
#![forbid(unsafe_code)]

mod item;
pub use item::*;

use serde::{Deserialize, Serialize};
use std::fmt;

pub const API_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    #[default]
    Viewer,
    Editor,
}

fn default_viewer() -> Role {
    Role::Viewer
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Info {
    pub instance_id: String,
    pub name: String,
    pub versions: Vec<u32>,
    #[serde(default)]
    pub setup_required: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assignment {
    pub id: String,
    pub name: String,
    pub role: Role,
    pub revision: u64,
    #[serde(default = "default_viewer")]
    pub default_role: Role,
    #[serde(default)]
    pub is_admin: bool,
    #[serde(default)]
    pub owner_id: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Memberships {
    pub member_id: String,
    #[serde(default)]
    pub member_name: String,
    #[serde(default)]
    pub member_email: String,
    #[serde(default)]
    pub is_server_admin: bool,
    #[serde(default)]
    pub must_change_password: bool,
    pub workspaces: Vec<Assignment>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub otp: Option<String>,
}

impl fmt::Debug for LoginRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoginRequest")
            .field("email", &self.email)
            .field("password", &"<redacted>")
            .field("otp", &self.otp.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupRequest {
    pub email: String,
    #[serde(default)]
    pub name: Option<String>,
    pub password: String,
    #[serde(default)]
    pub server_name: Option<String>,
}

impl fmt::Debug for SetupRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SetupRequest")
            .field("email", &self.email)
            .field("name", &self.name)
            .field("password", &"<redacted>")
            .field("server_name", &self.server_name)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthSession {
    pub token: String,
    pub expires_at: Option<i64>,
    pub member_id: String,
    pub member_name: String,
    pub member_email: String,
    pub is_server_admin: bool,
    pub must_change_password: bool,
}

impl fmt::Debug for AuthSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthSession")
            .field("token", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .field("member_id", &self.member_id)
            .field("member_name", &self.member_name)
            .field("member_email", &self.member_email)
            .field("is_server_admin", &self.is_server_admin)
            .field("must_change_password", &self.must_change_password)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub otp: Option<String>,
}

impl fmt::Debug for ChangePasswordRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChangePasswordRequest")
            .field("current_password", &"<redacted>")
            .field("new_password", &"<redacted>")
            .field("otp", &self.otp.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateWorkspaceRequest {
    pub name: String,
    pub default_role: Role,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateWorkspaceRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub default_role: Option<Role>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceMember {
    pub member_id: String,
    pub name: String,
    pub email: String,
    pub is_owner: bool,
    pub is_server_admin: bool,
    pub role_override: Option<Role>,
    pub effective_role: Role,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceAccess {
    pub workspace_id: String,
    pub default_role: Role,
    pub owner_id: Option<String>,
    pub members: Vec<WorkspaceMember>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InviteMemberRequest {
    pub email: String,
    #[serde(default)]
    pub role: Option<Role>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateMemberRoleRequest {
    #[serde(deserialize_with = "Option::deserialize")]
    pub role: Option<Role>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountKey {
    pub id: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub created_at: Option<i64>,
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub last_used_at: Option<i64>,
    pub revoked: bool,
    pub kind: String,
    #[serde(default)]
    pub current: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateKeyRequest {
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub days: Option<i64>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedKey {
    pub key: String,
    pub id: String,
    #[serde(default)]
    pub label: Option<String>,
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub created_at: Option<i64>,
}

impl fmt::Debug for CreatedKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreatedKey")
            .field("key", &"<redacted>")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("expires_at", &self.expires_at)
            .field("created_at", &self.created_at)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_structs_redact_secrets_in_debug_output() {
        let login = LoginRequest {
            email: "mira@example.com".into(),
            password: "synthetic-login-password".into(),
            otp: Some("123456".into()),
        };
        let setup = SetupRequest {
            email: "admin@example.com".into(),
            name: None,
            password: "synthetic-setup-password".into(),
            server_name: None,
        };
        let session = AuthSession {
            token: "synthetic-session-token".into(),
            expires_at: None,
            member_id: "m".into(),
            member_name: "Mira".into(),
            member_email: "mira@example.com".into(),
            is_server_admin: false,
            must_change_password: false,
        };
        let change = ChangePasswordRequest {
            current_password: "synthetic-current".into(),
            new_password: "synthetic-new".into(),
            otp: Some("654321".into()),
        };
        let created = CreatedKey {
            key: "synthetic-created-key".into(),
            id: "id".into(),
            label: None,
            expires_at: None,
            created_at: None,
        };
        let combined = format!("{login:?} {setup:?} {session:?} {change:?} {created:?}");
        for secret in [
            "synthetic-login-password",
            "synthetic-setup-password",
            "synthetic-session-token",
            "synthetic-current",
            "synthetic-new",
            "synthetic-created-key",
            "123456",
            "654321",
        ] {
            assert!(!combined.contains(secret), "{secret} leaked in {combined}");
        }
        assert!(combined.contains("<redacted>"));
    }

    #[test]
    fn account_keys_default_current_for_older_servers_and_serialize_it() {
        let old = serde_json::json!({
            "id": "key",
            "expires_at": null,
            "revoked": false,
            "kind": "api_key",
        });
        let key: AccountKey = serde_json::from_value(old).unwrap();
        assert!(!key.current);
        let value = serde_json::to_value(&key).unwrap();
        assert_eq!(value["current"], false);
        let newer: AccountKey = serde_json::from_value(serde_json::json!({
            "id": "key",
            "expires_at": null,
            "revoked": false,
            "kind": "api_key",
            "current": true,
        }))
        .unwrap();
        assert!(newer.current);
    }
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
