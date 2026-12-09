//! Add-ins: tools other people make that WordCraft hands work to (translation, a grammar
//! checker, a picture library, handwriting recognition, speech recognition, extra commands). See `docs/addins.md`.
//!
//! The engine only knows the [`AddinHost`] trait. The desktop app and `wordcraft-cli` install the
//! native host from the `wordcraft-addins` crate, which reads the add-ins folder and talks to each
//! add-in over JSON lines (a local program) or HTTPS (an endpoint). Without a host (the web
//! build, tests that don't set one) every add-in command says add-ins aren't available.
//!
//! The host is process-wide ([`set_host`]); [`with_host`] puts another in force on one thread
//! only, for tests.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::{Arc, PoisonError, RwLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Translates text: `translate {text, to, from?}` → `{text, from?}`.
pub const TRANSLATE: &str = "translate";
/// Checks writing: `check {paragraphs: [text], language?}` → `{issues: [{paragraph, start, end, message, suggestions?, kind?}]}`.
pub const PROOFING: &str = "proofing";
/// Searches a picture library: `search {query, max?}` → `{results: [{title, thumbnail?|thumbnailData?, url?|data?}]}`.
pub const PICTURES: &str = "pictures";
/// Reads handwriting: `recognize {strokes: [[[x, y], …], …], width?, height?}` → `{text, alternatives?}`; the text is
/// linear-format math for Ink Equation.
pub const HANDWRITING: &str = "handwriting";
/// Offers commands of its own: `command {command, text}` → `{text?, message?}`.
pub const COMMANDS: &str = "commands";
/// Turns speech into text for Dictate: `transcribe {audio: base64 WAV (16-bit PCM, mono), sampleRate, language}` →
/// `{text}`.
pub const SPEECH: &str = "speech";
/// Every capability an add-in may declare.
pub const CAPABILITIES: [&str; 6] = [TRANSLATE, PROOFING, PICTURES, HANDWRITING, COMMANDS, SPEECH];

/// What an installed add-in (or one about to be installed) says about itself, from its `addin.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AddinInfo {
    /// Its id: lower-case letters, digits, `.`, `-` and `_`.
    pub id: String,
    pub name: String,
    pub version: String,
    pub publisher: String,
    pub description: String,
    /// The capabilities it declares that WordCraft knows ([`CAPABILITIES`]).
    pub capabilities: Vec<String>,
    /// `program` (a program on this computer) or `endpoint` (an HTTPS address).
    pub transport: String,
    /// The commands a `commands` add-in offers.
    pub commands: Vec<AddinCommand>,
    /// Where it is installed; empty for one not installed yet.
    pub folder: String,
}

impl AddinInfo {
    /// Whether it declares `capability`.
    pub fn has(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|c| c == capability)
    }
}

/// A command a `commands` add-in offers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AddinCommand {
    pub id: String,
    pub label: String,
}

/// One add-in a store lists in its `index.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StoreEntry {
    pub id: String,
    pub name: String,
    pub publisher: String,
    pub description: String,
    pub version: String,
    /// The zip or `addin.json` to install, absolute or relative to the store's address.
    pub download: String,
}

/// Finds, installs and calls add-ins. The native one is `wordcraft_addins::Host`.
pub trait AddinHost: Send + Sync {
    /// The add-ins installed now.
    fn list(&self) -> Vec<AddinInfo>;
    /// Sends `method` with `params` to the add-in `id` and returns its `result`, or its `error` (or why it couldn't be
    /// reached) as the error.
    fn call(&self, id: &str, method: &str, params: &Value) -> Result<Value, String>;
    /// Reads and checks the add-in at `source` (a folder, an `addin.json`, a zip, or an `https://` address of either)
    /// without installing it, so the person can be asked first.
    fn inspect(&self, source: &str) -> Result<AddinInfo, String>;
    /// Installs the add-in at `source`, replacing an installed one with the same id.
    fn install(&self, source: &str) -> Result<AddinInfo, String>;
    /// Removes the installed add-in `id`.
    fn remove(&self, id: &str) -> Result<(), String>;
    /// The store's listing: `GET <store>/index.json`.
    fn store_index(&self, store: &str) -> Result<Vec<StoreEntry>, String>;
    /// The bytes at `url` (a picture an add-in pointed at), at most `max`.
    fn fetch(&self, url: &str, max: usize) -> Result<Vec<u8>, String>;
    /// The folder add-ins are installed in.
    fn folder(&self) -> Option<PathBuf> {
        None
    }
}

static HOST: RwLock<Option<Arc<dyn AddinHost>>> = RwLock::new(None);

thread_local! {
    static SCOPED: RefCell<Option<Arc<dyn AddinHost>>> = const { RefCell::new(None) };
}

/// Use `host` for add-ins in the whole process from now on (`None`: no add-ins).
pub fn set_host(host: Option<Arc<dyn AddinHost>>) {
    *HOST.write().unwrap_or_else(PoisonError::into_inner) = host;
}

/// The host in force on this thread: the one [`with_host`] put there, else the process's.
pub fn host() -> Option<Arc<dyn AddinHost>> {
    SCOPED.with(|s| s.borrow().clone()).or_else(|| HOST.read().unwrap_or_else(PoisonError::into_inner).clone())
}

/// Runs `f` with `host` in force on this thread only (tests, a fake host).
pub fn with_host<T>(host: Arc<dyn AddinHost>, f: impl FnOnce() -> T) -> T {
    let before = SCOPED.with(|s| s.replace(Some(host)));
    let out = f();
    SCOPED.with(|s| *s.borrow_mut() = before);
    out
}

/// Why add-ins can't be used here at all.
pub fn unavailable() -> String {
    if cfg!(target_arch = "wasm32") {
        "add-ins aren't available in the browser: use the desktop app".into()
    } else {
        "add-ins aren't set up in this program".into()
    }
}

/// What a capability is called in messages.
fn what(capability: &str) -> &str {
    match capability {
        TRANSLATE => "translation",
        PROOFING => "proofing",
        PICTURES => "online pictures",
        HANDWRITING => "handwriting",
        SPEECH => "speech recognition",
        _ => "command",
    }
}

/// The message when no installed add-in has `capability`.
pub fn none_installed(capability: &str) -> String {
    format!("no {} add-in is installed: get one from Insert › Get Add-ins", what(capability))
}

/// The installed add-ins that declare `capability`, in the host's order.
pub fn with_capability(host: &dyn AddinHost, capability: &str) -> Vec<AddinInfo> {
    host.list().into_iter().filter(|a| a.has(capability)).collect()
}

/// The add-in that does `capability`: `id` when given (it must declare it), else the first installed one that does.
pub fn pick(host: &dyn AddinHost, capability: &str, id: Option<&str>) -> Result<AddinInfo, String> {
    let all = with_capability(host, capability);
    match id {
        Some(id) => all.into_iter().find(|a| a.id == id).ok_or_else(|| format!("no installed add-in `{id}` does {}", what(capability))),
        None => all.into_iter().next().ok_or_else(|| none_installed(capability)),
    }
}

/// Calls `method` on the first add-in (or `id`) with `capability`, through the host in force: what an Ink Equation
/// recogniser or any other feature uses. Gives the add-in that answered and its result.
pub fn call_capability(capability: &str, id: Option<&str>, method: &str, params: &Value) -> Result<(AddinInfo, Value), String> {
    let host = host().ok_or_else(unavailable)?;
    let addin = pick(host.as_ref(), capability, id)?;
    let result = host.call(&addin.id, method, params).map_err(|e| format!("{}: {e}", addin.name))?;
    Ok((addin, result))
}

/// `url` as a store address: `https://…`, or `http://` to this computer (a store being tested), without a trailing
/// slash; empty clears it.
pub fn store_url(url: &str) -> Result<String, String> {
    let url = url.trim().trim_end_matches('/');
    if url.is_empty() {
        return Ok(String::new());
    }
    if url.len() > 2048 || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("a store address is one web address without spaces".into());
    }
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("https://") && lower.len() > "https://".len() {
        return Ok(url.to_string());
    }
    if let Some(rest) = lower.strip_prefix("http://") {
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let name = host.rsplit_once(':').map_or(host, |(h, port)| if port.chars().all(|c| c.is_ascii_digit()) { h } else { host });
        if matches!(name, "localhost" | "127.0.0.1" | "[::1]") {
            return Ok(url.to_string());
        }
    }
    Err("the store's address must start with https:// (plain http:// only to this computer)".into())
}

/// The address of a store entry's download: absolute as given, or relative to the store.
pub fn download_url(store: &str, download: &str) -> String {
    let d = download.trim();
    if d.contains("://") {
        return d.to_string();
    }
    format!("{}/{}", store.trim_end_matches('/'), d.trim_start_matches('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_store_must_be_https_except_on_this_computer() {
        assert!(store_url("https://addins.example.org/store/").is_ok_and(|u| !u.ends_with('/')));
        assert!(store_url("http://127.0.0.1:8080").is_ok());
        assert!(store_url("http://localhost/store").is_ok());
        for bad in ["http://addins.example.org", "ftp://x", "https://", "https://a b", "file:///etc"] {
            assert!(store_url(bad).is_err(), "{bad}");
        }
        assert_eq!(store_url("  ").as_deref(), Ok(""), "empty clears it");
    }

    #[test]
    fn a_relative_download_is_under_the_store() {
        let store = "https://addins.example.org/store";
        assert!(download_url(store, "reverse.zip").starts_with(store));
        assert_eq!(download_url(store, "https://cdn.example.org/a.zip"), "https://cdn.example.org/a.zip");
    }
}
