use axum::{
    Json, Router,
    extract::{
        Path, Query,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::{Deserialize, Serialize};
use shared::{
    Action, Assignment, Info, Memberships, Mutation, Revision, SharedItem, Snapshot, VersionedItem,
};
use std::sync::{Arc, RwLock};

use sqlx::{PgPool, types::Json as DbJson};

use crate::{
    auth::{self, Auth, Key},
    changes,
};

#[cfg(test)]
mod tests;

pub fn router(pool: PgPool, info: Arc<RwLock<Info>>) -> Router {
    Router::new()
        .route(
            "/info",
            get(move || {
                let current = info.read().expect("server info lock poisoned").clone();
                async move { Json(current) }
            }),
        )
        .route("/workspaces", get(memberships))
        .route("/workspaces/{workspace}", get(snapshot))
        .route(
            "/workspaces/{workspace}/items/{id}",
            get(item).put(save).patch(save).delete(save),
        )
        .route("/workspaces/{workspace}/revisions", get(revisions))
        .route(
            "/workspaces/{workspace}/revisions/{revision}",
            get(revision),
        )
        .with_state(Auth::new(pool))
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, PartialEq, Eq)]
pub struct Error(pub StatusCode);

impl Error {
    pub const INTERNAL: Self = Self(StatusCode::INTERNAL_SERVER_ERROR);
    pub const BAD_INPUT: Self = Self(StatusCode::BAD_REQUEST);
    pub const CONFLICT: Self = Self(StatusCode::CONFLICT);
    pub const STALE: Self = Self(StatusCode::PRECONDITION_FAILED);
}

impl From<sqlx::Error> for Error {
    fn from(_: sqlx::Error) -> Self {
        Self::INTERNAL
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        // Neither SQL errors nor invalid JSON (possibly containing secrets) leave the service.
        match self.0 {
            StatusCode::UNAUTHORIZED => {
                (self.0, [(header::WWW_AUTHENTICATE, "Bearer")]).into_response()
            }
            StatusCode::TOO_MANY_REQUESTS => {
                (self.0, [(header::RETRY_AFTER, "60")]).into_response()
            }
            _ => self.0.into_response(),
        }
    }
}

pub fn valid_id(id: &str) -> bool {
    uuid::Uuid::try_parse(id).is_ok_and(|uuid| !uuid.is_nil() && uuid.to_string() == id)
}

async fn memberships(key: Key) -> Result<Json<Memberships>> {
    let mut session = key.authenticate().await?;
    let rows = sqlx::query_as::<_, (String, String, String, i64)>(
        "SELECT w.id, w.name, a.role, w.revision
         FROM memberships a JOIN workspaces w ON w.id = a.workspace_id
         WHERE a.member_id = $1 AND NOT w.archived ORDER BY w.name, w.id",
    )
    .bind(&session.member)
    .fetch_all(&mut *session.tx)
    .await?;
    let mut workspaces = Vec::with_capacity(rows.len());
    for (id, name, role, revision) in rows {
        workspaces.push(Assignment {
            id,
            name,
            role: auth::role(&role)?,
            revision: revision as u64,
        });
    }
    session.tx.commit().await?;
    Ok(Json(Memberships {
        member_id: session.member,
        member_name: session.name,
        workspaces,
    }))
}

// Match the exact saved version, including deletion markers, not the last workspace edit.
pub(super) const CURRENT_ITEMS: &str = "FROM items i JOIN revisions r
    ON r.workspace_id = i.workspace_id AND r.item_id = i.id AND r.version = i.version
    WHERE i.workspace_id = $1";
const ENTRY_COLUMNS: &str = "i.id, i.version, i.item, r.author, r.saved_at";

#[derive(sqlx::FromRow)]
struct Entry {
    id: String,
    version: i64,
    author: String,
    saved_at: i64,
    item: Option<DbJson<SharedItem>>,
}

impl From<Entry> for VersionedItem {
    fn from(row: Entry) -> Self {
        Self {
            id: row.id,
            version: row.version as u64,
            author: row.author,
            saved_at: row.saved_at,
            item: row.item.map(|json| json.0),
        }
    }
}

fn current(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|line| line.split(','))
        .map(str::trim)
        .any(|tag| tag == "*" || tag.strip_prefix("W/").unwrap_or(tag) == etag)
}

fn tagged(etag: String, value: impl Serialize) -> Response {
    ([(header::ETAG, etag)], Json(value)).into_response()
}

async fn snapshot(key: Key, Path(workspace): Path<String>, headers: HeaderMap) -> Result<Response> {
    let mut session = key.authenticate().await?;
    let revision = session.workspace(&workspace, false).await? as u64;
    let etag = format!("\"workspace-{revision}\"");
    if current(&headers, &etag) {
        session.tx.commit().await?;
        return Ok((StatusCode::NOT_MODIFIED, [(header::ETAG, etag)]).into_response());
    }
    let rows = sqlx::query_as::<_, Entry>(&format!(
        "SELECT {ENTRY_COLUMNS} {CURRENT_ITEMS} ORDER BY i.id"
    ))
    .bind(workspace)
    .fetch_all(&mut *session.tx)
    .await?;
    session.tx.commit().await?;
    let items = rows.into_iter().map(VersionedItem::from).collect();
    Ok(tagged(etag, Snapshot { revision, items }))
}

async fn item(
    key: Key,
    Path((workspace, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response> {
    let mut session = key.authenticate().await?;
    session.workspace(&workspace, false).await?;
    if !valid_id(&id) {
        return Err(Error(StatusCode::NOT_FOUND));
    }
    let row = sqlx::query_as::<_, Entry>(&format!(
        "SELECT {ENTRY_COLUMNS} {CURRENT_ITEMS} AND i.id = $2"
    ))
    .bind(workspace)
    .bind(id)
    .fetch_optional(&mut *session.tx)
    .await?
    .ok_or(Error(StatusCode::NOT_FOUND))?;
    session.tx.commit().await?;
    let etag = format!("\"{}\"", row.version);
    if current(&headers, &etag) {
        return Ok((StatusCode::NOT_MODIFIED, [(header::ETAG, etag)]).into_response());
    }
    Ok(tagged(etag, VersionedItem::from(row)))
}

async fn save(
    key: Key,
    Path((workspace, id)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
    payload: std::result::Result<Json<Mutation>, JsonRejection>,
) -> Result<Response> {
    let mut session = key.authenticate().await?;
    let revision = session.workspace(&workspace, true).await?;
    let Json(mutation) = payload.map_err(|rejection| Error(rejection.status()))?;
    let change = changes::Change::new(&method, &headers, id, mutation)?;
    let receipt = change.apply(&mut session, &workspace, revision).await?;
    session.tx.commit().await?;
    let receipt = receipt?;
    Ok(tagged(format!("\"{}\"", receipt.version), receipt))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    before: Option<u64>,
    limit: Option<u32>,
}

impl Page {
    fn bounds(self) -> Result<(Option<i64>, i64)> {
        let limit = self.limit.unwrap_or(20);
        if !(1..=100).contains(&limit) {
            return Err(Error::BAD_INPUT);
        }
        Ok((
            self.before.and_then(|id| i64::try_from(id).ok()),
            i64::from(limit),
        ))
    }
}

#[derive(sqlx::FromRow)]
struct History {
    revision: i64,
    action: DbJson<Action>,
    #[sqlx(flatten)]
    entry: Entry,
}

impl From<History> for Revision {
    fn from(row: History) -> Self {
        Self {
            revision: row.revision as u64,
            author: row.entry.author.clone(),
            saved_at: row.entry.saved_at,
            action: row.action.0,
            entry: row.entry.into(),
        }
    }
}

const HISTORY: &str = "SELECT revision, author, saved_at, to_jsonb(action) AS action,
         item_id AS id, version, item FROM revisions WHERE workspace_id = $1";

async fn revisions(
    key: Key,
    Path(workspace): Path<String>,
    page: std::result::Result<Query<Page>, QueryRejection>,
) -> Result<Json<Vec<Revision>>> {
    let mut session = key.authenticate().await?;
    session.workspace(&workspace, false).await?;
    let Query(page) = page.map_err(|_| Error::BAD_INPUT)?;
    let (before, limit) = page.bounds()?;
    let rows = sqlx::query_as::<_, History>(&format!(
        "{HISTORY} AND ($2::bigint IS NULL OR revision < $2) ORDER BY revision DESC LIMIT $3"
    ))
    .bind(workspace)
    .bind(before)
    .bind(limit)
    .fetch_all(&mut *session.tx)
    .await?;
    session.tx.commit().await?;
    Ok(Json(rows.into_iter().map(Revision::from).collect()))
}

async fn revision(
    key: Key,
    Path((workspace, id)): Path<(String, String)>,
) -> Result<Json<Revision>> {
    let mut session = key.authenticate().await?;
    session.workspace(&workspace, false).await?;
    let number: i64 = id.parse().map_err(|_| Error(StatusCode::NOT_FOUND))?;
    let row = sqlx::query_as::<_, History>(&format!("{HISTORY} AND revision = $2"))
        .bind(workspace)
        .bind(number)
        .fetch_optional(&mut *session.tx)
        .await?
        .ok_or(Error(StatusCode::NOT_FOUND))?;
    session.tx.commit().await?;
    Ok(Json(row.into()))
}
