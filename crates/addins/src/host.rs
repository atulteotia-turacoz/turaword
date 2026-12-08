//! The native add-in host over one add-ins folder.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::Value;
use wordcraft_engine::addins::{self, AddinHost, AddinInfo, StoreEntry};

use crate::http::Client;
use crate::manifest::{self, Manifest, Transport};
use crate::package::{self, MAX_DOWNLOAD};
use crate::transport::{self, Process};

/// The folder add-ins are installed in: `<settings>/add-ins`.
pub fn default_dir() -> Option<PathBuf> {
    wordcraft_control_key::settings_dir().map(|d| d.join("add-ins"))
}

/// Puts the native host over `dir` (or [`default_dir`]) in force for the whole process. Returns whether there is a
/// folder to use.
pub fn install(dir: Option<PathBuf>) -> bool {
    match dir.or_else(default_dir) {
        Some(dir) => {
            addins::set_host(Some(Arc::new(Host::new(dir))));
            true
        }
        None => false,
    }
}

/// Largest store index read, bytes.
const MAX_INDEX: usize = 4 << 20;
/// Most entries a store lists.
const MAX_ENTRIES: usize = 2000;

/// The add-ins in one folder, the programs among them that are running, and the HTTP client.
pub struct Host {
    dir: PathBuf,
    client: Client,
    /// One slot per program add-in, holding its process while it runs; a call holds the slot.
    running: Mutex<HashMap<String, Arc<Mutex<Option<Process>>>>>,
    /// The last download inspected, so installing it after the person said yes doesn't fetch it again.
    fetched: Mutex<Option<(String, Arc<Vec<u8>>)>>,
    staging: AtomicU64,
}

impl Host {
    /// A host over the add-ins folder `dir` (made when the first add-in is installed).
    pub fn new(dir: PathBuf) -> Host {
        Host { dir, client: Client::default(), running: Mutex::default(), fetched: Mutex::default(), staging: AtomicU64::new(0) }
    }

    fn manifests(&self) -> Vec<Manifest> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return Vec::new() };
        let mut out: Vec<Manifest> = entries
            .filter_map(Result::ok)
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .filter(|e| std::fs::symlink_metadata(e.path()).is_ok_and(|m| m.is_dir()))
            .filter_map(|e| match manifest::read(&e.path()) {
                Ok(m) if e.file_name().to_string_lossy() == m.info.id => Some(m),
                Ok(_) => None,
                Err(why) => {
                    log::warn!("add-in {}: {why}", e.path().display());
                    None
                }
            })
            .collect();
        out.sort_by(|a, b| a.info.name.to_lowercase().cmp(&b.info.name.to_lowercase()).then(a.info.id.cmp(&b.info.id)));
        out
    }

    fn manifest(&self, id: &str) -> Result<Manifest, String> {
        if !manifest::valid_id(id) {
            return Err(format!("no add-in `{id}` is installed"));
        }
        let folder = self.dir.join(id);
        manifest::read(&folder).ok().filter(|m| m.info.id == id).ok_or_else(|| format!("no add-in `{id}` is installed"))
    }

    fn slot(&self, id: &str) -> Arc<Mutex<Option<Process>>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner).entry(id.to_string()).or_default().clone()
    }

    /// Stops the add-in `id`'s program, if it runs.
    fn stop(&self, id: &str) {
        let slot = self.running.lock().unwrap_or_else(PoisonError::into_inner).remove(id);
        if let Some(slot) = slot {
            slot.lock().unwrap_or_else(PoisonError::into_inner).take();
        }
    }

    fn download(&self, url: &str) -> Result<Arc<Vec<u8>>, String> {
        if let Some((u, bytes)) = self.fetched.lock().unwrap_or_else(PoisonError::into_inner).as_ref()
            && u == url
        {
            return Ok(bytes.clone());
        }
        let bytes = Arc::new(self.client.get(url, MAX_DOWNLOAD)?);
        *self.fetched.lock().unwrap_or_else(PoisonError::into_inner) = Some((url.to_string(), bytes.clone()));
        Ok(bytes)
    }

    /// Unpacks `source` into a new staging folder inside the add-ins folder and checks it. The caller removes the
    /// folder or moves it into place.
    fn stage(&self, source: &str) -> Result<(PathBuf, Manifest), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("the add-ins folder can't be made: {e}"))?;
        let n = self.staging.fetch_add(1, Ordering::Relaxed);
        let staging = self.dir.join(format!(".staging-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        let unpacked = self.unpack(source, &staging).and_then(|()| package::check(&staging));
        match unpacked {
            Ok(m) => Ok((staging, m)),
            Err(e) => {
                let _ = std::fs::remove_dir_all(&staging);
                Err(e)
            }
        }
    }

    fn unpack(&self, source: &str, to: &Path) -> Result<(), String> {
        let lower = source.trim().to_ascii_lowercase();
        if lower.starts_with("https://") || lower.starts_with("http://") {
            let bytes = self.download(source.trim())?;
            return unpack_bytes(&bytes, to);
        }
        let path = Path::new(source);
        let meta = std::fs::metadata(path).map_err(|_| format!("there is no add-in at {source}"))?;
        if meta.is_dir() {
            return package::copy_folder(path, to);
        }
        if meta.len() > MAX_DOWNLOAD as u64 {
            return Err("the add-in's file is larger than 128 MB".into());
        }
        let bytes = std::fs::read(path).map_err(|e| format!("{source} can't be read: {e}"))?;
        if package::is_zip(&bytes) {
            return package::unzip(&bytes, to);
        }
        // A manifest: the add-in is the folder it is in.
        manifest::parse(&bytes)?;
        let folder = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        package::copy_folder(folder, to)?;
        if path.file_name().is_some_and(|n| n != manifest::FILE) {
            std::fs::write(to.join(manifest::FILE), &bytes).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

/// A download: a zip, or a lone manifest (an endpoint add-in, or a program already on the computer).
fn unpack_bytes(bytes: &[u8], to: &Path) -> Result<(), String> {
    if package::is_zip(bytes) {
        return package::unzip(bytes, to);
    }
    manifest::parse(bytes)?;
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    std::fs::write(to.join(manifest::FILE), bytes).map_err(|e| e.to_string())
}

impl AddinHost for Host {
    fn list(&self) -> Vec<AddinInfo> {
        self.manifests().into_iter().map(|m| m.info).collect()
    }

    fn call(&self, id: &str, method: &str, params: &Value) -> Result<Value, String> {
        let m = self.manifest(id)?;
        let folder = self.dir.join(id);
        match &m.transport {
            Transport::Endpoint(url) => transport::post(&self.client, url, method, params, m.timeout)?,
            Transport::Program { program, args } => {
                let slot = self.slot(id);
                let mut running = slot.lock().unwrap_or_else(PoisonError::into_inner);
                if running.is_none() {
                    let path = manifest::resolve_program(&folder, program)?;
                    *running = Some(Process::start(&path, args, &folder)?);
                }
                let Some(process) = running.as_mut() else { return Err("the add-in's program couldn't start".into()) };
                match process.call(method, params, m.timeout) {
                    Ok(answer) => answer,
                    Err(e) => {
                        // Stopped, silent or flooding: start it afresh next time.
                        running.take();
                        Err(e)
                    }
                }
            }
        }
    }

    fn inspect(&self, source: &str) -> Result<AddinInfo, String> {
        let (staging, m) = self.stage(source)?;
        let _ = std::fs::remove_dir_all(&staging);
        Ok(AddinInfo { folder: String::new(), ..m.info })
    }

    fn install(&self, source: &str) -> Result<AddinInfo, String> {
        let (staging, m) = self.stage(source)?;
        let id = m.info.id.clone();
        let dest = self.dir.join(&id);
        self.stop(&id);
        let old = self.dir.join(format!(".old-{id}-{}", self.staging.fetch_add(1, Ordering::Relaxed)));
        let had = dest.exists();
        if had && let Err(e) = std::fs::rename(&dest, &old) {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(format!("the installed {} can't be replaced: {e}", m.info.name));
        }
        if let Err(e) = std::fs::rename(&staging, &dest) {
            if had {
                let _ = std::fs::rename(&old, &dest);
            }
            let _ = std::fs::remove_dir_all(&staging);
            return Err(format!("the add-in can't be put in place: {e}"));
        }
        if had {
            let _ = std::fs::remove_dir_all(&old);
        }
        self.fetched.lock().unwrap_or_else(PoisonError::into_inner).take();
        Ok(AddinInfo { folder: dest.display().to_string(), ..m.info })
    }

    fn remove(&self, id: &str) -> Result<(), String> {
        self.manifest(id)?;
        self.stop(id);
        std::fs::remove_dir_all(self.dir.join(id)).map_err(|e| format!("the add-in can't be removed: {e}"))
    }

    fn store_index(&self, store: &str) -> Result<Vec<StoreEntry>, String> {
        let store = addins::store_url(store)?;
        if store.is_empty() {
            return Err("no add-in store is set".into());
        }
        let bytes = self.client.get(&format!("{store}/index.json"), MAX_INDEX)?;
        parse_index(&bytes)
    }

    fn fetch(&self, url: &str, max: usize) -> Result<Vec<u8>, String> {
        self.client.get(url, max)
    }

    fn folder(&self) -> Option<PathBuf> {
        Some(self.dir.clone())
    }
}

/// A store's `index.json`: a list of entries (or `{"addins": [...]}`). Entries without a valid id or a download are
/// left out.
pub fn parse_index(bytes: &[u8]) -> Result<Vec<StoreEntry>, String> {
    let v: Value = serde_json::from_slice(bytes).map_err(|_| "the store's index.json isn't JSON".to_string())?;
    let list = v.as_array().or_else(|| v.get("addins").and_then(Value::as_array)).ok_or("the store's index.json isn't a list of add-ins")?;
    let s = |e: &Value, k: &str, max: usize| -> String {
        e.get(k).and_then(Value::as_str).unwrap_or_default().chars().filter(|c| !c.is_control() || *c == '\n').take(max).collect()
    };
    Ok(list
        .iter()
        .take(MAX_ENTRIES)
        .map(|e| StoreEntry {
            id: s(e, "id", 64),
            name: s(e, "name", 100),
            publisher: s(e, "publisher", 100),
            description: s(e, "description", 2000),
            version: s(e, "version", 32),
            download: s(e, "download", 2048),
        })
        .filter(|e| manifest::valid_id(&e.id) && !e.download.trim().is_empty())
        .map(|e| if e.name.trim().is_empty() { StoreEntry { name: e.id.clone(), ..e } } else { e })
        .collect())
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    use serde_json::json;

    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wordcraft-addins-host-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// A store on this computer serving `files` by path, for as many requests as `n`.
    fn serve(files: Vec<(&'static str, Vec<u8>)>, n: usize) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(n) {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                reader.read_line(&mut first).unwrap();
                let mut len = 0usize;
                loop {
                    let mut h = String::new();
                    reader.read_line(&mut h).unwrap();
                    if h.trim().is_empty() {
                        break;
                    }
                    if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0; len];
                reader.read_exact(&mut body).unwrap();
                let path = first.split_whitespace().nth(1).unwrap_or("/").to_string();
                let reply = if first.starts_with("POST") {
                    let req: Value = serde_json::from_slice(&body).unwrap();
                    let text: String = req["params"]["text"].as_str().unwrap_or("").chars().rev().collect();
                    serde_json::to_vec(&json!({"id": req["id"], "result": {"text": text}})).unwrap()
                } else {
                    files.iter().find(|(p, _)| *p == path).map(|(_, b)| b.clone()).unwrap_or_default()
                };
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", reply.len());
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&reply);
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    /// The whole path through a store on the person's own server: its index lists an add-in, inspecting it says who
    /// made it, installing puts it in the folder, calling it reaches its endpoint, and removing takes it away.
    #[test]
    fn an_addin_installs_from_the_store_and_answers() {
        let base = serve(Vec::new(), 1);
        let manifest = format!(
            r#"{{"id": "example.reverse", "name": "Reverse", "publisher": "Example Co", "capabilities": ["translate"], "endpoint": "{base}/call"}}"#
        );
        let mut zip = craft_zip::Writer::new();
        zip.add("reverse/addin.json", manifest.as_bytes(), craft_zip::Compression::Deflated).unwrap();
        let index = br#"[{"id": "example.reverse", "name": "Reverse", "publisher": "Example Co", "version": "1.0", "download": "reverse.zip"}, {"id": "../bad", "download": "x"}]"#;
        let store = serve(vec![("/index.json", index.to_vec()), ("/reverse.zip", zip.finish().unwrap())], 2);

        let dir = scratch("store");
        let host = Host::new(dir.clone());
        let entries = host.store_index(&store).unwrap();
        assert_eq!(entries.len(), 1, "the entry with a bad id is left out");
        let url = addins::download_url(&store, &entries[0].download);
        let seen = host.inspect(&url).unwrap();
        assert_eq!(seen.publisher, "Example Co");
        assert!(host.list().is_empty(), "inspecting installs nothing");
        // The download is kept from the inspection: the store serves it only once.
        host.install(&url).unwrap();
        assert_eq!(host.list().iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["example.reverse"]);
        let answer = host.call("example.reverse", "translate", &json!({"text": "abc", "to": "fr"})).unwrap();
        assert_eq!(answer["text"], "cba");
        host.remove("example.reverse").unwrap();
        assert!(host.list().is_empty() && !dir.join("example.reverse").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A program add-in installed from a folder is started on the first call and kept for the next.
    #[cfg(unix)]
    #[test]
    fn a_program_addin_from_a_folder_answers_its_calls() {
        let src = scratch("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("addin.json"), br#"{"id": "echo", "name": "Echo", "capabilities": ["translate"], "run": {"program": "run.sh"}}"#)
            .unwrap();
        // Answers every request with a fixed translation, numbering its answers to show it stays running.
        std::fs::write(
            src.join("run.sh"),
            b"#!/bin/sh\nn=0\nwhile read line; do n=$((n+1)); echo \"{\\\"id\\\":$n,\\\"result\\\":{\\\"text\\\":\\\"call $n\\\"}}\"; done\n",
        )
        .unwrap();
        let dir = scratch("prog");
        let host = Host::new(dir.clone());
        host.install(src.to_str().unwrap()).unwrap();
        let a = host.call("echo", "translate", &json!({"text": "x"})).unwrap();
        let b = host.call("echo", "translate", &json!({"text": "y"})).unwrap();
        assert_ne!(a, b, "the second call reached the same running program");
        assert!(host.call("missing", "translate", &json!({})).is_err());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&src);
    }
}
