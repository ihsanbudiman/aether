use crate::local;
use model::RequestOptions;
use reqwest::{Certificate, Client, Identity, Proxy, Url, redirect::Policy};

fn builder() -> reqwest::ClientBuilder {
    Client::builder()
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .no_proxy()
}

pub(super) fn base() -> Result<Client, String> {
    builder()
        .build()
        .map_err(|_| "Could not initialize the HTTP client and TLS trust store.".into())
}

/// Reuse the connection pool for ordinary sends. A proxy, custom trust roots
/// or client identity must never affect the pool for any other tab.
pub(super) fn configure(http: Client, options: &RequestOptions) -> Result<Client, String> {
    if options.follow_redirects && !(1..=20).contains(&options.max_redirects) {
        return Err("Choose a redirect limit between 1 and 20.".into());
    }
    let mut builder = match options.http_version.as_str() {
        "" | "Auto"
            if options.proxy.is_empty()
                && options.ca_path.is_empty()
                && options.identity_path.is_empty() =>
        {
            return Ok(http);
        }
        "" | "Auto" => builder(),
        "HTTP/1.1" => builder().http1_only(),
        "HTTP/2" => builder().http2_prior_knowledge(),
        _ => return Err("Choose Auto, HTTP/1.1 or HTTP/2.".into()),
    };
    if !options.proxy.is_empty() {
        let invalid =
            "Enter an HTTP or HTTPS proxy origin without credentials, path, query or fragment.";
        let proxy = Url::parse(options.proxy.trim()).map_err(|_| invalid)?;
        if !options.valid_proxy() {
            return Err(invalid.into());
        }
        if proxy.scheme() == "https" && !options.identity_path.is_empty() {
            // reqwest has one TLS identity for both a secure proxy and the destination.
            return Err("A client identity cannot be used with an HTTPS proxy.".into());
        }
        builder = builder.proxy(Proxy::all(proxy).map_err(|_| invalid)?);
    }
    if !options.ca_path.is_empty() {
        let ca = local::pem(&options.ca_path, "CA bundle")?;
        let invalid = "Select a valid PEM CA certificate or bundle.";
        let certs = Certificate::from_pem_bundle(&ca).map_err(|_| invalid)?;
        if certs.is_empty() {
            return Err(invalid.into());
        }
        for cert in certs {
            builder = builder.add_root_certificate(cert);
        }
    }
    if !options.identity_path.is_empty() {
        let pem = local::pem(&options.identity_path, "client identity")?;
        let identity = Identity::from_pem(&pem).map_err(
            |_| "Select a PEM containing both the client certificate and its private key.",
        )?;
        builder = builder.identity(identity);
    }
    builder.build().map_err(|_| {
        "Could not initialize the HTTP client. Check the proxy and TLS settings.".into()
    })
}
