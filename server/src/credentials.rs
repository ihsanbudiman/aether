//! Shared credential primitives and account validation used by the admin site and desktop API.
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use std::sync::OnceLock;

#[cfg(test)]
thread_local! {
    static HASH_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn reset_hash_calls() {
    HASH_CALLS.with(|calls| calls.set(0));
}

#[cfg(test)]
pub(crate) fn hash_calls() -> usize {
    HASH_CALLS.with(|calls| calls.get())
}

pub(crate) fn random<const N: usize>() -> Result<[u8; N], ()> {
    let mut bytes = [0; N];
    SystemRandom::new().fill(&mut bytes).map_err(|_| ())?;
    Ok(bytes)
}

pub(crate) fn token() -> Result<String, ()> {
    Ok(URL_SAFE_NO_PAD.encode(random::<32>()?))
}

pub(crate) fn sha256(text: &str) -> Vec<u8> {
    digest::digest(&digest::SHA256, text.as_bytes())
        .as_ref()
        .to_vec()
}

pub(crate) async fn hash_password(password: String) -> Result<String, ()> {
    #[cfg(test)]
    HASH_CALLS.with(|calls| calls.set(calls.get() + 1));
    let salt = SaltString::encode_b64(&random::<16>()?).map_err(|_| ())?;
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map(|hash| hash.to_string())
            .map_err(|_| ())
    })
    .await
    .map_err(|_| ())?
}

pub(crate) async fn verify_password(password: String, hash: String) -> Result<bool, ()> {
    tokio::task::spawn_blocking(move || {
        let parsed = PasswordHash::new(&hash).map_err(|_| ())?;
        Ok(Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok())
    })
    .await
    .map_err(|_| ())?
}

/// Burn the same Argon2id cost for unknown accounts so login timing does not reveal emails.
pub(crate) async fn dummy_verify_password(password: String) {
    static DUMMY_HASH: OnceLock<String> = OnceLock::new();
    let Ok(hash) = tokio::task::spawn_blocking(move || {
        DUMMY_HASH
            .get_or_init(|| {
                let salt = SaltString::encode_b64(&[0u8; 16]).expect("static salt");
                Argon2::default()
                    .hash_password(b"aether-dummy-password", &salt)
                    .map(|hash| hash.to_string())
                    .unwrap_or_default()
            })
            .clone()
    })
    .await
    else {
        return;
    };
    if !hash.is_empty() {
        let _ = verify_password(password, hash).await;
    }
}

pub(crate) async fn advisory_lock(
    db: &mut sqlx::PgConnection,
    key: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(key)
        .execute(db)
        .await?;
    Ok(())
}

pub(crate) fn valid_password(password: &str) -> bool {
    (8..=256).contains(&password.len())
}

pub(crate) fn normalize_email(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if !(3..=254).contains(&trimmed.len()) {
        return None;
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let mut parts = lower.split('@');
    let local = parts.next()?;
    let domain = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if local.is_empty() || local.len() > 64 || domain.is_empty() || domain.len() > 253 {
        return None;
    }
    if domain != "localhost"
        && (!domain.contains('.')
            || domain.starts_with('.')
            || domain.ends_with('.')
            || domain.contains(".."))
    {
        return None;
    }
    Some(lower)
}

pub(crate) fn normalize_name(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 128 || input.chars().any(char::is_control) {
        return None;
    }
    Some(trimmed.to_owned())
}

pub(crate) fn default_name_from_email(email: &str) -> String {
    let local = email.split('@').next().unwrap_or(email);
    let name: String = local.chars().take(128).collect();
    if name.trim().is_empty() {
        "User".into()
    } else {
        name
    }
}

/// Create the singleton admin account and its linked server-admin member atomically.
/// Returns `Ok(None)` when setup already happened.
pub(crate) async fn create_initial_admin(
    db: &mut sqlx::PgConnection,
    username: &str,
    email: Option<&str>,
    member_name: &str,
    password_hash: &str,
    server_name: Option<&str>,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query("SELECT instance_id FROM server_identity WHERE singleton FOR UPDATE")
        .execute(&mut *db)
        .await?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM admin_account WHERE singleton)")
            .fetch_one(&mut *db)
            .await?;
    if exists {
        return Ok(None);
    }
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO members (id, name, email, password_hash, disabled, must_change_password, is_server_admin)
         VALUES ($1, $2, $3, $4, false, false, true)",
    )
    .bind(&id)
    .bind(member_name)
    .bind(email)
    .bind(password_hash)
    .execute(&mut *db)
    .await?;
    let created = sqlx::query(
        "INSERT INTO admin_account (username, password_hash, totp_secret, recovery_hashes, member_id)
         VALUES ($1, $2, NULL, '{}', $3) ON CONFLICT (singleton) DO NOTHING",
    )
    .bind(username)
    .bind(password_hash)
    .bind(&id)
    .execute(&mut *db)
    .await?;
    if created.rows_affected() != 1 {
        sqlx::query("DELETE FROM members WHERE id = $1")
            .bind(&id)
            .execute(&mut *db)
            .await?;
        return Ok(None);
    }
    if let Some(server_name) = server_name {
        sqlx::query("UPDATE server_identity SET name = $1 WHERE singleton")
            .bind(server_name)
            .execute(&mut *db)
            .await?;
    }
    Ok(Some(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emails_normalize_and_reject_malformed_values() {
        assert_eq!(
            normalize_email("  Mira.Dev@Example.COM ").as_deref(),
            Some("mira.dev@example.com")
        );
        assert_eq!(
            normalize_email("root@localhost").as_deref(),
            Some("root@localhost")
        );
        for bad in [
            "",
            "a@b",
            "no-at.example",
            "two@@example.com",
            "a@b@example.com",
            "user@example",
            "user@.example.com",
            "user@example.com.",
            "user@example..com",
            "user name@example.com",
            "user\n@example.com",
            &format!("{}@example.com", "a".repeat(65)),
        ] {
            assert!(normalize_email(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn names_and_default_names_are_bounded() {
        assert_eq!(normalize_name("  Mira  ").as_deref(), Some("Mira"));
        assert!(normalize_name("   ").is_none());
        assert!(normalize_name("bad\nname").is_none());
        assert!(normalize_name(&"x".repeat(129)).is_none());
        assert_eq!(
            default_name_from_email("mira.dev@example.com"),
            "mira.dev".to_owned()
        );
        assert_eq!(
            default_name_from_email(&format!("{}@x.com", "a".repeat(200))).len(),
            128
        );
        assert!(valid_password("12345678"));
        assert!(!valid_password("1234567"));
        assert!(!valid_password(&"a".repeat(257)));
    }

    #[tokio::test]
    async fn passwords_use_salted_argon2id() {
        let input = "synthetic passphrase".to_owned();
        let hash = hash_password(input.clone()).await.unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert_ne!(hash, hash_password(input.clone()).await.unwrap());
        assert!(verify_password(input, hash.clone()).await.unwrap());
        assert!(!verify_password("different".into(), hash).await.unwrap());
    }
}
