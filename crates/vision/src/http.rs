//! The app's only HTTP client (#1090): the one place a request leaves the program. The model downloads (`models.rs`) and the update check (the app's
//! `update_check.rs`) both go through it, so there is one TLS setup and one list of what is ever sent.
//!
//! ureq 3 does not take its TLS provider from the features built in: a default config says Rustls whatever was compiled, and with only `native-tls` built
//! the first https request PANICKED ("provider is Rustls but feature is not enabled"), so every model download failed within milliseconds (#760). The
//! provider this crate builds with (native-tls: Windows' own certificate store) is named.

use std::time::Duration;

use anyhow::{anyhow, Result};

/// The agent every request uses.
pub fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).build();
    ureq::Agent::new_with_config(ureq::config::Config::builder().tls_config(tls).build())
}

/// GET `url` with exactly `headers` (ureq adds none of its own that identify the program or machine beyond the ones named here: a `User-Agent` given
/// here replaces its default) and return the body as text, at most `max_bytes` of it, giving up after `timeout`. An error status is an `Err`.
pub fn get_text(url: &str, headers: &[(&str, &str)], max_bytes: u64, timeout: Duration) -> Result<String> {
    let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).build();
    let agent = ureq::Agent::new_with_config(ureq::config::Config::builder().tls_config(tls).timeout_global(Some(timeout)).build());
    let mut req = agent.get(url);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let mut resp = req.call().map_err(|e| anyhow!("{url}: {e}"))?;
    resp.body_mut().with_config().limit(max_bytes).read_to_string().map_err(|e| anyhow!("{url}: {e}"))
}
