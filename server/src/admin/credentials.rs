use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    digest, hmac,
    rand::{SecureRandom, SystemRandom},
};

use super::{Error, Result};

pub(super) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| Error::INTERNAL)?;
    Ok(bytes)
}

pub(super) fn token() -> Result<String> {
    Ok(URL_SAFE_NO_PAD.encode(random::<32>()?))
}

pub(super) fn sha256(text: &str) -> Vec<u8> {
    digest::digest(&digest::SHA256, text.as_bytes())
        .as_ref()
        .to_vec()
}

fn tag(key: &str, purpose: &[u8]) -> Vec<u8> {
    let key = hmac::Key::new(hmac::HMAC_SHA256, key.as_bytes());
    hmac::sign(&key, purpose).as_ref().to_vec()
}

fn matches_tag(key: &str, purpose: &[u8], expected: &[u8]) -> bool {
    let key = hmac::Key::new(hmac::HMAC_SHA256, key.as_bytes());
    hmac::verify(&key, purpose, expected).is_ok()
}

pub(super) fn csrf(cookie: &str) -> String {
    URL_SAFE_NO_PAD.encode(tag(cookie, b"admin csrf"))
}

pub(super) fn valid_csrf(cookie: &str, csrf: &str) -> bool {
    URL_SAFE_NO_PAD
        .decode(csrf)
        .is_ok_and(|tag| matches_tag(cookie, b"admin csrf", &tag))
}

pub(super) async fn hash_password(password: String) -> Result<String> {
    let salt = SaltString::encode_b64(&random::<16>()?).map_err(|_| Error::INTERNAL)?;
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map(|hash| hash.to_string())
            .map_err(|_| Error::INTERNAL)
    })
    .await
    .map_err(|_| Error::INTERNAL)?
}

pub(super) async fn verify_password(password: String, hash: String) -> Result<bool> {
    tokio::task::spawn_blocking(move || {
        let parsed = PasswordHash::new(&hash).map_err(|_| Error::INTERNAL)?;
        Ok(Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok())
    })
    .await
    .map_err(|_| Error::INTERNAL)?
}

pub(super) struct RecoverySet {
    pub codes: Vec<String>,
    pub hashes: Vec<Vec<u8>>,
}

impl RecoverySet {
    pub fn generate() -> Result<Self> {
        let codes: Vec<String> = (0..10)
            .map(|_| {
                let raw = random::<10>()?;
                let encoded = URL_SAFE_NO_PAD.encode(raw);
                Ok(format!("{}-{}", &encoded[..7], &encoded[7..14]))
            })
            .collect::<Result<_>>()?;
        let hashes = codes
            .iter()
            .map(|code| tag(code, b"admin recovery"))
            .collect();
        Ok(Self { codes, hashes })
    }
}

pub(super) fn consume_recovery(hashes: &[Vec<u8>], candidate: &str) -> Option<Vec<Vec<u8>>> {
    let trimmed = candidate.trim();
    if trimmed.is_empty() || trimmed.len() > 64 || trimmed.bytes().any(|b| b.is_ascii_control()) {
        return None;
    }
    let idx = hashes
        .iter()
        .position(|hash| matches_tag(trimmed, b"admin recovery", hash))?;
    let mut remaining = hashes.to_vec();
    remaining.remove(idx);
    Some(remaining)
}

// RFC 4648: a 160-bit TOTP seed has exactly 32 base32 digits and no padding.
pub(super) fn base32(secret: &[u8; 20]) -> String {
    const DIGITS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut result = String::with_capacity(32);
    for chunk in secret.as_chunks::<5>().0 {
        let block = chunk
            .iter()
            .fold(0_u64, |bits, &byte| (bits << 8) | u64::from(byte));
        for shift in (0..8).rev() {
            result.push(DIGITS[((block >> (shift * 5)) & 31) as usize] as char);
        }
    }
    result
}

fn totp(secret: &[u8], step: i64) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
    let mac = hmac::sign(&key, &step.to_be_bytes());
    let bytes = mac.as_ref();
    let offset = (bytes[19] & 15) as usize;
    let value = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) & 0x7fff_ffff;
    format!("{:06}", value % 1_000_000)
}

pub(super) fn unused_step(secret: &[u8], last: i64, now: i64, otp: &str) -> Option<i64> {
    let cleaned: String = otp.chars().filter(|c| !c.is_whitespace()).collect();
    if cleaned.len() != 6 || !cleaned.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let current = now / 30;
    let supplied = tag(&cleaned, b"admin totp");
    (current - 1..=current + 1)
        .rev()
        .find(|&step| step > last && matches_tag(&totp(secret, step), b"admin totp", &supplied))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6238_sha1_vectors_keep_leading_zeroes_and_reject_replays() {
        let secret = b"12345678901234567890";
        assert_eq!(base32(secret), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        for (time, code) in [
            (59, "287082"),
            (1111111109, "081804"),
            (1234567890, "005924"),
        ] {
            let step = time / 30;
            assert_eq!(unused_step(secret, -1, time, code), Some(step));
            assert_eq!(unused_step(secret, step, time, code), None);
            assert_eq!(unused_step(secret, -1, time + 60, code), None);
        }
        assert_eq!(unused_step(secret, -1, 59, "287 082"), Some(1));
        assert!(unused_step(secret, -1, 59, "287082\0").is_none());
    }

    #[test]
    fn recovery_consumes_only_the_matched_code() {
        let set = RecoverySet::generate().unwrap();
        assert_eq!(set.codes.len(), 10);
        assert_eq!(set.hashes.len(), 10);
        let first = &set.codes[0];
        let remaining = consume_recovery(&set.hashes, first).unwrap();
        assert_eq!(remaining.len(), 9);
        assert!(consume_recovery(&remaining, first).is_none());
        assert!(consume_recovery(&remaining, &set.codes[1]).is_some());
        assert!(consume_recovery(&set.hashes, &format!("{first}\0")).is_none());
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
