//! A workspace row lock covers replay, the tree checks and the complete save.
use std::collections::HashMap;

use axum::http::{HeaderMap, Method, StatusCode, header};
use ring::digest;
use shared::{Action, Mutation, Receipt, SharedItem, SharedKind};
use sqlx::{PgConnection, types::Json};

use crate::{
    api::{CURRENT_ITEMS, Error, Result, valid_id},
    auth::Session,
};

#[cfg(test)]
mod tests;

// Keep the whole snapshot readable by sync-client, including deletion markers.
const SNAPSHOT_LIMIT: i64 = 64 * 1024 * 1024;
const ENVELOPE: i64 = 100;
// Field names, delimiters and an i64 timestamp. Count the JSON author string separately.
const ATTRIBUTION: i64 = 44;

pub struct Change {
    id: String,
    base: Option<i64>,
    mutation: Mutation,
    fingerprint: digest::Digest,
}

#[derive(sqlx::FromRow)]
struct Existing {
    version: i64,
    kind: String,
    item: Option<Json<SharedItem>>,
    has_children: bool,
}

#[derive(sqlx::FromRow)]
struct Recorded {
    fingerprint: Vec<u8>,
    status: i16,
    revision: Option<i64>,
    version: Option<i64>,
}

impl Recorded {
    fn retry(self, fingerprint: &[u8]) -> Result<Receipt> {
        if self.fingerprint != fingerprint {
            return Err(Error::CONFLICT);
        }
        match (self.status, self.revision, self.version) {
            (200, Some(revision), Some(version)) => Ok(Receipt {
                revision: revision as u64,
                version: version as u64,
            }),
            (409, None, None) => Err(Error::CONFLICT),
            (412, None, None) => Err(Error::STALE),
            _ => Err(Error::INTERNAL),
        }
    }
}

fn condition(headers: &HeaderMap, create: bool) -> Result<Option<i64>> {
    let (required, forbidden) = if create {
        (header::IF_NONE_MATCH, header::IF_MATCH)
    } else {
        (header::IF_MATCH, header::IF_NONE_MATCH)
    };
    let mut values = headers.get_all(required).iter();
    let value = values
        .next()
        .ok_or(Error::new(StatusCode::PRECONDITION_REQUIRED))?;
    if values.next().is_some() || headers.contains_key(forbidden) {
        return Err(Error::BAD_INPUT);
    }
    if create {
        return if value == "*" {
            Ok(None)
        } else {
            Err(Error::BAD_INPUT)
        };
    }
    let tag = value.to_str().map_err(|_| Error::BAD_INPUT)?;
    let version = tag
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|v| *v > 0 && tag == format!("\"{v}\""))
        .ok_or(Error::BAD_INPUT)?;
    Ok(Some(version))
}

fn kind(item: &SharedItem) -> &'static str {
    match &item.kind {
        SharedKind::Folder {} => "folder",
        SharedKind::Http { .. } => "http",
        SharedKind::Grpc { .. } => "grpc",
        SharedKind::WebSocket { .. } => "websocket",
    }
}

#[derive(sqlx::FromRow)]
struct Folder {
    id: String,
    parent_id: Option<String>,
    name: String,
}

// Evaluate the proposed tree, not just the path to the moving folder. A valid
// destination for that folder can still put a descendant beyond level 32.
fn check_tree(item: &SharedItem, folders: &[Folder]) -> Result<()> {
    let mut parents = HashMap::new();
    for folder in folders.iter().filter(|folder| folder.id != item.id) {
        if item.is_folder() && folder.parent_id == item.parent_id && folder.name == item.name {
            return Err(Error::CONFLICT);
        }
        parents.insert(folder.id.as_str(), folder.parent_id.as_deref());
    }
    if item.is_folder() {
        parents.insert(item.id.as_str(), item.parent_id.as_deref());
    } else if !item
        .parent_id
        .as_deref()
        .is_some_and(|id| parents.contains_key(id))
    {
        return Err(Error::CONFLICT);
    }

    for &id in parents.keys() {
        let mut cursor = Some(id);
        for _ in 0..32 {
            let Some(id) = cursor else { break };
            cursor = *parents.get(id).ok_or(Error::CONFLICT)?;
        }
        if cursor.is_some() {
            return Err(Error::CONFLICT);
        }
    }
    Ok(())
}

fn snapshot_entry_bytes(
    item: Option<&SharedItem>,
    author: &str,
    other_bytes: i64,
    other_count: i64,
) -> Result<i32> {
    // entry_bytes reserves space for the UUID, version and delimiters, as in older rows.
    let entry_bytes = serde_json::to_vec(&item)
        .map_err(|_| Error::INTERNAL)?
        .len() as i64
        + ENVELOPE;
    let author_bytes = serde_json::to_vec(author)
        .map_err(|_| Error::INTERNAL)?
        .len() as i64;
    let metadata = ATTRIBUTION * (other_count + 1) + author_bytes;
    if ENVELOPE + other_bytes + entry_bytes + metadata > SNAPSHOT_LIMIT {
        return Err(Error::new(StatusCode::PAYLOAD_TOO_LARGE));
    }
    Ok(entry_bytes as i32)
}

impl Change {
    pub fn new(
        method: &Method,
        headers: &HeaderMap,
        id: String,
        mutation: Mutation,
    ) -> Result<Self> {
        let expected = match mutation.action {
            Action::Create => Method::PUT,
            Action::Update | Action::Restore => Method::PATCH,
            Action::Delete => Method::DELETE,
        };
        if method != expected
            || !valid_id(&id)
            || !valid_id(&mutation.operation_id)
            || (mutation.action == Action::Delete) != mutation.item.is_none()
        {
            return Err(Error::BAD_INPUT);
        }
        if let Some(item) = &mutation.item {
            if item.parent_id.as_ref() == Some(&id) {
                return Err(Error::CONFLICT);
            }
            if item.id != id || item.validate().is_err() {
                return Err(Error::new(StatusCode::UNPROCESSABLE_ENTITY));
            }
        }
        let base = condition(headers, method == Method::PUT)?;
        // Serialize the typed DTO, not the original bytes: object key order and
        // whitespace may differ on a retry. The operation log stores only the hash.
        let canonical = serde_json::to_vec(&(method.as_str(), &id, base, &mutation))
            .map_err(|_| Error::BAD_INPUT)?;
        let fingerprint = digest::digest(&digest::SHA256, &canonical);
        Ok(Self {
            id,
            base,
            mutation,
            fingerprint,
        })
    }

    fn changed(&self, existing: Option<&Existing>) -> Result<bool> {
        if existing.map(|row| row.version) != self.base {
            return Err(Error::STALE);
        }
        let Some(row) = existing else { return Ok(true) };
        if (self.mutation.action == Action::Restore) != row.item.is_none()
            || self
                .mutation
                .item
                .as_ref()
                .is_some_and(|next| row.kind != kind(next))
            || self.mutation.action == Action::Delete && row.has_children
        {
            return Err(Error::CONFLICT);
        }
        Ok(row.item.as_deref() != self.mutation.item.as_ref())
    }

    async fn check(&self, db: &mut PgConnection, workspace: &str) -> Result<bool> {
        let existing = sqlx::query_as::<_, Existing>(
            "SELECT version, kind, item,
                EXISTS(SELECT 1 FROM items WHERE workspace_id = $1 AND parent_id = $2 AND item IS NOT NULL) AS has_children
             FROM items WHERE workspace_id = $1 AND id = $2",
        ).bind(workspace).bind(&self.id).fetch_optional(&mut *db).await?;
        if !self.changed(existing.as_ref())? {
            return Ok(false);
        }
        if let Some(item) = &self.mutation.item {
            let folders = sqlx::query_as::<_, Folder>(
                "SELECT id, parent_id, item->>'name' AS name FROM items
                 WHERE workspace_id = $1 AND kind = 'folder' AND item IS NOT NULL",
            )
            .bind(workspace)
            .fetch_all(db)
            .await?;
            check_tree(item, &folders)?;
        }
        Ok(true)
    }

    async fn save(&self, session: &mut Session, workspace: &str) -> Result<Receipt> {
        let db = &mut *session.tx;
        let version = self
            .base
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(Error::INTERNAL)?;
        let item = self.mutation.item.as_ref();
        // Each current version contributes its own JSON-escaped author name.
        let (other_bytes, other_count): (i64, i64) = sqlx::query_as(&format!(
            "SELECT COALESCE(sum(i.entry_bytes + octet_length(to_json(r.author)::text)), 0), count(*)
             {CURRENT_ITEMS} AND i.id <> $2"
        ))
        .bind(workspace)
        .bind(&self.id)
        .fetch_one(&mut *db)
        .await?;
        let entry_bytes = snapshot_entry_bytes(item, &session.name, other_bytes, other_count)?;
        sqlx::query(
            "INSERT INTO items (workspace_id, id, version, kind, parent_id, item, entry_bytes)
             VALUES ($1, $2, $3, COALESCE($4, (SELECT kind FROM items WHERE workspace_id = $1 AND id = $2)), $5, $6, $7)
             ON CONFLICT (workspace_id, id) DO UPDATE
             SET version = EXCLUDED.version, parent_id = EXCLUDED.parent_id,
                 item = EXCLUDED.item, entry_bytes = EXCLUDED.entry_bytes",
        )
        .bind(workspace)
        .bind(&self.id)
        .bind(version)
        .bind(item.map(kind))
        .bind(item.and_then(|i| i.parent_id.as_deref()))
        .bind(item.map(Json))
        .bind(entry_bytes)
        .execute(&mut *db)
        .await?;
        let revision: i64 = sqlx::query_scalar(
            "UPDATE workspaces SET revision = revision + 1 WHERE id = $1 RETURNING revision",
        )
        .bind(workspace)
        .fetch_one(&mut *db)
        .await?;
        let action = match self.mutation.action {
            Action::Create => "create",
            Action::Update => "update",
            Action::Delete => "delete",
            Action::Restore => "restore",
        };
        let saved_at: i64 = sqlx::query_scalar(
            "INSERT INTO revisions (workspace_id, revision, author, saved_at, action, item_id, version, item)
             VALUES ($1, $2, $3, floor(extract(epoch FROM clock_timestamp()))::bigint, $4, $5, $6, $7)
             RETURNING saved_at",
        ).bind(workspace).bind(revision).bind(&session.name).bind(action).bind(&self.id).bind(version)
            .bind(item.map(Json)).fetch_one(&mut *db).await?;
        sqlx::query(
            "INSERT INTO activity (at, actor, action, target, result) VALUES ($1,$2,$3,$4,$5)",
        )
        .bind(saved_at)
        .bind(&session.member)
        .bind(format!("item.{action}"))
        .bind(workspace)
        .bind(format!("revision {revision}"))
        .execute(db)
        .await?;
        Ok(Receipt {
            revision: revision as u64,
            version: version as u64,
        })
    }

    // An outer error rolls the transaction back. Commit a deterministic 409/412 as
    // well as success, so a lost reply cannot turn a refusal into a later save.
    pub async fn apply(
        &self,
        session: &mut Session,
        workspace: &str,
        revision: i64,
    ) -> Result<Result<Receipt>> {
        let prior = sqlx::query_as::<_, Recorded>(
            "SELECT fingerprint, status, revision, version FROM operations
             WHERE workspace_id = $1 AND member_id = $2 AND operation_id = $3",
        )
        .bind(workspace)
        .bind(&session.member)
        .bind(&self.mutation.operation_id)
        .fetch_optional(&mut *session.tx)
        .await?;
        if let Some(recorded) = prior {
            return Ok(recorded.retry(self.fingerprint.as_ref()));
        }
        let result = match self.check(&mut session.tx, workspace).await {
            Ok(true) => Ok(self.save(session, workspace).await?),
            Ok(false) => Ok(Receipt {
                revision: revision as u64,
                version: self.base.ok_or(Error::INTERNAL)? as u64,
            }),
            Err(error) if error == Error::CONFLICT || error == Error::STALE => Err(error),
            Err(error) => return Err(error),
        };
        let (status, revision, version) = match &result {
            Ok(receipt) => (
                200_i16,
                Some(receipt.revision as i64),
                Some(receipt.version as i64),
            ),
            Err(error) => (error.status.as_u16() as i16, None, None),
        };
        sqlx::query(
            "INSERT INTO operations (workspace_id, member_id, operation_id, fingerprint, status, revision, version)
             VALUES ($1,$2,$3,$4,$5,$6,$7)",
        ).bind(workspace).bind(&session.member).bind(&self.mutation.operation_id)
            .bind(self.fingerprint.as_ref()).bind(status).bind(revision).bind(version)
            .execute(&mut *session.tx).await?;
        Ok(result)
    }
}
