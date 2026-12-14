//! A session is shared only by requests that opt in. No disk persistence.
use cookie_store::{Cookie, CookieDomain, CookieStore};
use reqwest::{
    Url,
    header::{HeaderName, HeaderValue},
};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub(super) struct SessionCookies(Arc<Mutex<CookieStore>>);

const COOKIE_LIMIT: usize = 1024;

pub(super) fn origin(url: &str) -> Result<Url, String> {
    Url::parse(url.trim())
        .ok()
        .filter(|u| {
            matches!(u.scheme(), "http" | "https")
                && u.has_host()
                && u.username().is_empty()
                && u.password().is_none()
        })
        .ok_or_else(|| "Enter an HTTP or HTTPS URL without embedded credentials.".into())
}

impl SessionCookies {
    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }

    pub fn set(&self, url: &Url, text: &str) -> Result<(), String> {
        let invalid =
            "Invalid cookie for this URL. Check the name, domain and security attributes.";
        if text.len() > 4096 || text.chars().any(char::is_control) {
            return Err(invalid.into());
        }
        let cookie = Cookie::parse(text, url).map_err(|_| invalid)?;
        let secure = cookie.secure() == Some(true);
        let host_cookie = cookie.name().starts_with("__Host-");
        if HeaderName::from_bytes(cookie.name().as_bytes()).is_err()
            || (secure && url.scheme() != "https")
            || ((host_cookie || cookie.name().starts_with("__Secure-")) && !secure)
            || (host_cookie && (cookie.domain().is_some() || cookie.path() != Some("/")))
            || matches!(&cookie.domain, CookieDomain::Suffix(s) if psl::domain_str(s).is_none())
        {
            return Err(invalid.into());
        }
        let domain = cookie.domain.as_cow().ok_or(invalid)?;
        let mut store = self.0.lock().unwrap();
        let existing = store.get_any(&domain, &cookie.path, cookie.name());
        if url.scheme() != "https" && existing.is_some_and(|old| old.secure() == Some(true)) {
            return Err(invalid.into());
        }
        if existing.is_none() && store.iter_any().count() >= COOKIE_LIMIT {
            *store =
                CookieStore::from_cookies(store.iter_unexpired().cloned().map(Ok::<_, ()>), false)
                    .unwrap();
            if store.iter_any().count() >= COOKIE_LIMIT {
                return Err("The session cookie jar is full. Clear cookies and retry.".into());
            }
        }
        store
            .insert(cookie.into_owned(), url)
            .map_err(|_| invalid)?;
        Ok(())
    }

    pub fn values(&self, url: &Url) -> Vec<(String, String)> {
        let store = self.0.lock().unwrap();
        let mut matched = store.matches(url);
        matched.retain(|c| url.scheme() == "https" || c.secure() != Some(true));
        matched.sort_by(|a, b| {
            b.path
                .len()
                .cmp(&a.path.len())
                .then_with(|| a.name().cmp(b.name()))
        });
        matched
            .into_iter()
            .map(|c| (c.name().to_owned(), c.value().to_owned()))
            .collect()
    }

    pub fn header(&self, url: &Url) -> Result<Option<HeaderValue>, String> {
        let pairs = self.values(url);
        if pairs.is_empty() {
            return Ok(None);
        }
        let value = pairs
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        if value.len() > 32 * 1024 {
            return Err("Too many matching cookies. Clear cookies and retry.".into());
        }
        let mut value = HeaderValue::from_str(&value).map_err(|_| "Invalid session cookie.")?;
        value.set_sensitive(true);
        Ok(Some(value))
    }
}
