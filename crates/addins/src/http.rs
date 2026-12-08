//! The add-ins' one HTTP client: blocking GET and JSON POST over HTTPS with rustls, timeouts and a size cap. Plain
//! `http://` only to this computer (a store or an endpoint being tested), and then without redirects or a proxy.

use std::time::Duration;

/// The User-Agent every request sends: the program and its version, nothing about the person.
pub const USER_AGENT: &str = concat!("WordCraft-addins/", env!("CARGO_PKG_VERSION"));

/// The HTTP client. Clones share nothing that matters (agents are cheap to clone).
#[derive(Clone)]
pub struct Client {
    https: ureq::Agent,
    loopback: ureq::Agent,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Client")
    }
}

impl Default for Client {
    fn default() -> Self {
        Self::new(Duration::from_secs(60))
    }
}

/// Whether `url` is `http://` to this computer.
pub fn is_loopback_http(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://") && wordcraft_engine::addins::store_url(url).is_ok()
}

fn agent(overall: Duration, https_only: bool) -> ureq::Agent {
    let builder = ureq::Agent::config_builder();
    let builder = if https_only { builder } else { builder.proxy(None) };
    let config = builder
        .https_only(https_only)
        .user_agent(USER_AGENT)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(overall))
        .max_redirects(if https_only { 5 } else { 0 })
        .http_status_as_error(true)
        .build();
    ureq::Agent::new_with_config(config)
}

fn describe(e: &ureq::Error) -> String {
    match e {
        ureq::Error::StatusCode(code) => format!("the server answered HTTP {code}"),
        ureq::Error::Timeout(_) => "the server didn't answer in time".into(),
        ureq::Error::BodyExceedsLimit(_) => "the server's answer is too large".into(),
        other => format!("the server couldn't be reached: {other}"),
    }
}

impl Client {
    /// A client whose requests take at most `overall` each.
    pub fn new(overall: Duration) -> Self {
        Client { https: agent(overall, true), loopback: agent(overall, false) }
    }

    fn pick(&self, url: &str) -> Result<&ureq::Agent, String> {
        let lower = url.trim().to_ascii_lowercase();
        if lower.starts_with("https://") {
            Ok(&self.https)
        } else if is_loopback_http(url) {
            Ok(&self.loopback)
        } else {
            Err(format!("`{}` isn't an https:// address", url.chars().take(200).collect::<String>()))
        }
    }

    /// The body at `url`, at most `max` bytes.
    pub fn get(&self, url: &str, max: usize) -> Result<Vec<u8>, String> {
        let mut response = self.pick(url)?.get(url.trim()).call().map_err(|e| describe(&e))?;
        response.body_mut().with_config().limit(max as u64).read_to_vec().map_err(|e| describe(&e))
    }

    /// POSTs `body` as JSON to `url` and returns the answer's body, at most `max` bytes.
    pub fn post_json(&self, url: &str, body: &[u8], max: usize, timeout: Duration) -> Result<Vec<u8>, String> {
        let request = self.pick(url)?.post(url.trim()).header("Content-Type", "application/json").header("Accept", "application/json");
        let request = request.config().timeout_global(Some(timeout)).build();
        let mut response = request.send(body).map_err(|e| describe(&e))?;
        response.body_mut().with_config().limit(max as u64).read_to_vec().map_err(|e| describe(&e))
    }
}
