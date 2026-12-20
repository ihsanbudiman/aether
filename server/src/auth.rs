use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    extract::{ConnectInfo, FromRequestParts},
    http::{HeaderMap, StatusCode, header::AUTHORIZATION, request::Parts},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::digest;
use shared::Role;
use sqlx::{PgPool, Postgres, Transaction};

use crate::api::{Error, Result};

#[cfg(test)]
mod tests;

const WINDOW: Duration = Duration::from_secs(60);
const MAX_FAILURES: u32 = 32;
const MAX_PEERS: usize = 4096;

#[derive(Default)]
struct Attempts(HashMap<IpAddr, (Instant, u32)>);

impl Attempts {
    // Charge before checking the key, so concurrent bad attempts cannot bypass the cap.
    fn reserve(&mut self, peer: IpAddr, now: Instant) -> Result<Instant> {
        if self.0.len() >= MAX_PEERS && !self.0.contains_key(&peer) {
            self.0
                .retain(|_, (start, _)| now.duration_since(*start) < WINDOW);
            if self.0.len() >= MAX_PEERS {
                return Err(Error(StatusCode::TOO_MANY_REQUESTS));
            }
        }
        let counter = self.0.entry(peer).or_insert((now, 0));
        if now.duration_since(counter.0) >= WINDOW {
            *counter = (now, 0);
        }
        if counter.1 >= MAX_FAILURES {
            return Err(Error(StatusCode::TOO_MANY_REQUESTS));
        }
        counter.1 += 1;
        Ok(counter.0)
    }

    fn refund(&mut self, peer: IpAddr, start: Instant) {
        if let Some((window, count)) = self.0.get_mut(&peer)
            && *window == start
        {
            *count -= 1;
            if *count == 0 {
                self.0.remove(&peer);
            }
        }
    }
}

#[derive(Clone)]
pub struct Auth {
    pool: PgPool,
    attempts: Arc<Mutex<Attempts>>,
}

impl Auth {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            attempts: Arc::default(),
        }
    }
}

pub struct Key {
    auth: Auth,
    peer: IpAddr,
    window: Instant,
    id: String,
    verifier: digest::Digest,
}

fn bearer(headers: &HeaderMap) -> Option<(&str, digest::Digest)> {
    let mut values = headers.get_all(AUTHORIZATION).iter();
    let (scheme, token) = values.next()?.to_str().ok()?.split_once(' ')?;
    let (id, secret) = token.split_once('.')?;
    if values.next().is_some()
        || !scheme.eq_ignore_ascii_case("bearer")
        || !crate::api::valid_id(id)
        || secret.len() != 43
        || URL_SAFE_NO_PAD.decode(secret).ok()?.len() != 32
    {
        return None;
    }
    Some((id, digest::digest(&digest::SHA256, token.as_bytes())))
}

impl FromRequestParts<Auth> for Key {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, auth: &Auth) -> Result<Self> {
        // Never trust Forwarded or X-Forwarded-For from an unknown proxy.
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|addr| addr.0.ip().to_canonical())
            .unwrap_or(Ipv4Addr::UNSPECIFIED.into());
        let window = auth
            .attempts
            .lock()
            .map_err(|_| Error::INTERNAL)?
            .reserve(peer, Instant::now())?;
        let (id, verifier) = bearer(&parts.headers).ok_or(Error(StatusCode::UNAUTHORIZED))?;
        Ok(Self {
            auth: auth.clone(),
            peer,
            window,
            id: id.into(),
            verifier,
        })
    }
}

pub struct Session {
    pub tx: Transaction<'static, Postgres>,
    pub member: String,
    pub name: String,
}

#[derive(sqlx::FromRow)]
struct Account {
    member: String,
    name: String,
    disabled: bool,
    revoked: bool,
    expires_at: Option<i64>,
    now: i64,
}

impl Account {
    fn active(&self) -> bool {
        !self.disabled && !self.revoked && self.expires_at.is_none_or(|exp| exp > self.now)
    }
}

impl Key {
    // Start the transaction only after Axum has buffered the bounded request body.
    pub async fn authenticate(self) -> Result<Session> {
        let mut tx = self.auth.pool.begin().await?;
        let account = sqlx::query_as::<_, Account>(
            "SELECT m.id AS member, m.name, m.disabled, k.revoked, k.expires_at,
                    floor(extract(epoch FROM clock_timestamp()))::bigint AS now
             FROM members m JOIN api_keys k ON m.id = k.member_id
             WHERE k.id = $1 AND k.verifier = $2 FOR SHARE OF m FOR UPDATE OF k",
        )
        .bind(self.id)
        .bind(self.verifier.as_ref())
        .fetch_optional(&mut *tx)
        .await?
        .filter(Account::active)
        .ok_or(Error(StatusCode::UNAUTHORIZED))?;
        self.auth
            .attempts
            .lock()
            .map_err(|_| Error::INTERNAL)?
            .refund(self.peer, self.window);
        sqlx::query("UPDATE api_keys SET last_used_at = $1 WHERE verifier = $2 AND last_used_at IS DISTINCT FROM $1")
            .bind(account.now).bind(self.verifier.as_ref()).execute(&mut *tx).await?;
        Ok(Session {
            tx,
            member: account.member,
            name: account.name,
        })
    }
}

pub fn role(text: &str) -> Result<Role> {
    match text {
        "viewer" => Ok(Role::Viewer),
        "editor" => Ok(Role::Editor),
        _ => Err(Error::INTERNAL),
    }
}

fn authorize(assignment: Option<(i64, String)>, write: bool) -> Result<i64> {
    let (revision, text) = assignment.ok_or(Error(StatusCode::NOT_FOUND))?;
    if role(&text)? != Role::Editor && write {
        return Err(Error(StatusCode::FORBIDDEN));
    }
    Ok(revision)
}

impl Session {
    pub async fn workspace(&mut self, id: &str, write: bool) -> Result<i64> {
        // Readers see a consistent revision and item set. Writers also exclude other
        // mutations while checking operation IDs, parents and folder contents.
        if !crate::api::valid_id(id) {
            return Err(Error(StatusCode::NOT_FOUND));
        }
        let locks = if write {
            "FOR UPDATE OF w FOR SHARE OF a"
        } else {
            "FOR SHARE OF w, a"
        };
        let assignment = sqlx::query_as(&format!(
            "SELECT w.revision, a.role FROM workspaces w JOIN memberships a ON a.workspace_id = w.id
             WHERE w.id = $1 AND a.member_id = $2 AND NOT w.archived {locks}"
        ))
        .bind(id)
        .bind(&self.member)
        .fetch_optional(&mut *self.tx)
        .await?;
        authorize(assignment, write)
    }
}
