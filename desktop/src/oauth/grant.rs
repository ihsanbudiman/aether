//! OAuth exchanges bypass the normal request draft, history and response viewer.
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use model::{Body, Request, Row};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use url::{Url, form_urlencoded::Serializer};

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum Grant {
    #[default]
    Pkce,
    Client,
    Refresh,
}
#[derive(Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Form {
    pub grant: Grant,
    pub authorize: String,
    pub token: String,
    pub id: String,
    pub secret: String,
    pub scope: String,
    pub port: String,
    pub manual_refresh: String,
    pub body_auth: bool,
}
pub(super) struct Tokens {
    pub access: String,
    pub refresh: String,
    pub expires: Option<u64>,
    pub expires_at: Option<u64>,
}
pub(super) struct Code {
    pub value: String,
    pub verifier: String,
    pub redirect: String,
}

fn endpoint(text: &str) -> Result<Url, &'static str> {
    let invalid = "Use an HTTPS endpoint or HTTP on loopback, without credentials or a fragment.";
    let url = Url::parse(text.trim()).map_err(|_| invalid)?;
    let local = match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(domain)) => domain == "localhost",
        _ => false,
    };
    if !url.has_host()
        || !(url.scheme() == "https" || (url.scheme() == "http" && local))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || text.contains("{{")
        || text.chars().any(char::is_control)
    {
        return Err(invalid);
    }
    if url.query_pairs().any(|(k, _)| {
        matches!(
            k.as_ref(),
            "client_id"
                | "client_secret"
                | "grant_type"
                | "code"
                | "code_challenge"
                | "code_challenge_method"
                | "code_verifier"
                | "redirect_uri"
                | "response_type"
                | "scope"
                | "state"
                | "access_token"
                | "refresh_token"
        )
    }) {
        return Err("Remove OAuth parameters from the endpoint URL. Use the form fields instead.");
    }
    Ok(url)
}

pub(super) fn random() -> Result<String, &'static str> {
    let mut bytes = [0; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "Could not initialize secure randomness.")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

impl Form {
    pub fn check(&self) -> Result<(), &'static str> {
        endpoint(&self.token)?;
        if self.id.trim().is_empty() {
            return Err("Enter the client ID.");
        }
        match self.grant {
            Grant::Pkce => {
                endpoint(&self.authorize)?;
            }
            Grant::Client if self.secret.is_empty() => {
                return Err("Client credentials require a client secret.");
            }
            Grant::Refresh if self.manual_refresh.trim().is_empty() => {
                return Err("Enter a refresh token.");
            }
            _ => (),
        }
        Ok(())
    }
    pub fn login(
        &self,
        redirect: &str,
        state: &str,
        verifier: &str,
    ) -> Result<String, &'static str> {
        let mut url = endpoint(&self.authorize)?;
        let challenge =
            URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA256, verifier.as_bytes()));
        {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("response_type", "code")
                .append_pair("client_id", self.id.trim())
                .append_pair("redirect_uri", redirect)
                .append_pair("state", state)
                .append_pair("code_challenge", &challenge)
                .append_pair("code_challenge_method", "S256");
            if !self.scope.trim().is_empty() {
                query.append_pair("scope", self.scope.trim());
            }
        }
        Ok(url.into())
    }
    pub fn request(
        &self,
        code: Option<Code>,
        refresh: Option<&str>,
    ) -> Result<Request, &'static str> {
        self.check()?;
        let mut form = Serializer::new(String::new());
        let mut headers = vec![header("Accept", "application/json".into())];
        if let Some(refresh) = refresh {
            if refresh.trim().is_empty() {
                return Err("This provider did not issue a refresh token.");
            }
            form.append_pair("grant_type", "refresh_token")
                .append_pair("refresh_token", refresh);
        } else if let Some(code) = code {
            form.append_pair("grant_type", "authorization_code")
                .append_pair("code", &code.value)
                .append_pair("redirect_uri", &code.redirect)
                .append_pair("code_verifier", &code.verifier);
        } else if self.grant == Grant::Client {
            form.append_pair("grant_type", "client_credentials");
            if !self.scope.trim().is_empty() {
                form.append_pair("scope", self.scope.trim());
            }
        } else {
            return Err("Authorize the client before exchanging a code.");
        }

        if self.secret.is_empty() || self.body_auth {
            form.append_pair("client_id", self.id.trim());
            if !self.secret.is_empty() {
                form.append_pair("client_secret", &self.secret);
            }
        } else {
            // RFC 6749 §2.3.1 applies form encoding before Basic authentication.
            let encode =
                |v: &str| url::form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>();
            let auth = STANDARD.encode(format!(
                "{}:{}",
                encode(self.id.trim()),
                encode(&self.secret)
            ));
            headers.push(header("Authorization", format!("Basic {auth}")));
        }
        Ok(Request {
            url: endpoint(&self.token)?.into(),
            method: "POST".into(),
            body_kind: Body::Form,
            body: form.finish(),
            headers,
            ..Default::default()
        })
    }
}

fn header(name: &str, value: String) -> Row {
    Row {
        key: name.to_owned(),
        value,
        enabled: true,
        ..Default::default()
    }
}

/// Do not surface arbitrary provider text, headers, URLs or token values in errors.
pub(super) fn parse(res: Result<transport::Response, String>) -> Result<Tokens, String> {
    let response =
        res.map_err(|_| "Token exchange failed. Check the endpoint, TLS and connection.")?;
    if !(200..300).contains(&response.status) {
        return Err(format!(
            "Token endpoint returned HTTP {}. Check client settings and grant.",
            response.status
        ));
    }
    let invalid = "Expected a JSON response containing a Bearer access token.";
    if response.binary || response.truncated || response.bytes > 1024 * 1024 {
        return Err(invalid.into());
    }
    let value: serde_json::Value = serde_json::from_str(&response.raw).map_err(|_| invalid)?;
    if let Some(kind) = value.get("token_type")
        && !kind
            .as_str()
            .is_some_and(|v| v.eq_ignore_ascii_case("bearer"))
    {
        return Err("Only Bearer access tokens are supported.".into());
    }
    let access = value["access_token"]
        .as_str()
        .filter(|v| !v.is_empty() && v.bytes().all(|c| c.is_ascii_graphic()))
        .ok_or(invalid)?
        .to_owned();
    let refresh = value["refresh_token"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let expires = value["expires_in"]
        .as_u64()
        .or_else(|| value["expires_in"].as_str()?.parse().ok());
    Ok(Tokens {
        access,
        refresh,
        expires,
        expires_at: expires.and_then(|ttl| super::refresh::now().checked_add(ttl)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_uses_s256_without_secrets_and_encodes_exchange() {
        let form = Form {
            id: "client id".into(),
            authorize: "https://login.example/oauth?audience=api".into(),
            token: "https://login.example/token".into(),
            secret: "private".into(),
            scope: "read write".into(),
            ..Default::default()
        };
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let uri = "http://127.0.0.1:4300/callback";
        let url = form.login(uri, "nonce", verifier).unwrap();
        assert!(url.contains("code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(!url.contains(verifier) && !url.contains("private"));
        let r = form
            .request(
                Some(Code {
                    value: "a+b&c".into(),
                    redirect: uri.into(),
                    verifier: verifier.into(),
                }),
                None,
            )
            .unwrap();
        assert!(
            r.body.contains("code=a%2Bb%26c")
                && r.body.contains(verifier)
                && !r.body.contains("private")
        );
        assert!(!r.options.cookies && !r.options.follow_redirects);
    }

    #[test]
    fn endpoint_policy_rejects_embedded_credentials_and_nonlocal_http() {
        for bad in [
            "http://example.test/token",
            "http://localhost.example",
            "https://user:secret@test",
            "file:///tmp/x",
            "https://ok/#private",
            "https://ok/?state=wrong",
        ] {
            assert!(endpoint(bad).is_err());
        }
        for good in [
            "https://issuer.example/t",
            "http://127.0.0.1:4000/t",
            "http://[::1]/token",
        ] {
            assert!(endpoint(good).is_ok());
        }
    }
}
