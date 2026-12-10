//! Where the models live and how they get there: `<settings>/speech/<model>/`, downloaded on request through the
//! suite's HTTP client (HTTPS only), each file checked against the size and SHA-256 pinned in [`crate::models`]
//! before it is kept. A `manifest.json` written after the download records each file's SHA-256; loading checks the
//! files against it again, so a file changed or cut short on disk is refused rather than run.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub use craft_font_store::Cancel;
use craft_font_store::{Client, FetchError, Timeouts, sha256_hex};
use serde_json::{Value, json};

use crate::models::{MODELS, ModelInfo};

/// `WORDCRAFT_SPEECH_DIR` points TuraWord at another folder of models (tests, a shared install).
pub const DIR_ENV: &str = "WORDCRAFT_SPEECH_DIR";

const MANIFEST: &str = "manifest.json";

/// Whether a model is there to use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// Not downloaded.
    Missing,
    /// Downloaded and complete.
    Ready,
    /// Some of it is there, but it is incomplete or doesn't match what was downloaded.
    Damaged(String),
}

impl State {
    /// Its name in command results: `missing`, `ready`, `damaged`.
    pub fn code(&self) -> &'static str {
        match self {
            State::Missing => "missing",
            State::Ready => "ready",
            State::Damaged(_) => "damaged",
        }
    }
}

/// The folder all models are kept in.
pub fn speech_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(DIR_ENV).filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    wordcraft_control_key::settings_dir().map(|d| d.join("speech"))
}

/// The folder of model `m`.
pub fn model_dir(m: &ModelInfo) -> Option<PathBuf> {
    speech_dir().map(|d| d.join(m.id))
}

fn read_manifest(dir: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(dir.join(MANIFEST)).ok()?).ok()
}

/// Whether model `m` is there, from the files' sizes and the manifest (quick: nothing is hashed).
pub fn state(m: &ModelInfo) -> State {
    let Some(dir) = model_dir(m) else { return State::Missing };
    state_in(&dir, m)
}

fn state_in(dir: &Path, m: &ModelInfo) -> State {
    if !dir.exists() {
        return State::Missing;
    }
    let manifest = read_manifest(dir);
    let mut present = 0;
    for f in m.files {
        match std::fs::metadata(dir.join(f.name)) {
            Ok(meta) if meta.len() == f.size => present += 1,
            Ok(_) => return State::Damaged(format!("{} has the wrong size", f.name)),
            Err(_) => {}
        }
    }
    if present == 0 {
        return State::Missing;
    }
    if present < m.files.len() {
        return State::Damaged("some of its files are missing".into());
    }
    let Some(manifest) = manifest else { return State::Damaged("its download wasn't finished".into()) };
    let recorded = |name: &str| manifest.pointer(&format!("/files/{name}")).and_then(Value::as_str).map(str::to_string);
    if m.files.iter().any(|f| recorded(f.name).as_deref() != Some(f.sha256)) {
        return State::Damaged("its record doesn't match this version of TuraWord".into());
    }
    State::Ready
}

/// The model dictation uses: the largest (most accurate) one that is ready.
pub fn installed() -> Option<&'static ModelInfo> {
    MODELS.iter().filter(|m| state(m) == State::Ready).max_by_key(|m| m.download_size())
}

/// Checks every file of model `m` against the SHA-256 recorded when it was downloaded (and pinned in this build);
/// gives its folder. Reads every byte, so it takes a moment for a large model.
pub fn verify(m: &ModelInfo) -> Result<PathBuf, String> {
    let dir = model_dir(m).ok_or("there is no settings folder to keep speech models in")?;
    match state_in(&dir, m) {
        State::Ready => {}
        State::Missing => return Err(format!("the speech model {} isn't downloaded", m.name)),
        State::Damaged(why) => return Err(format!("the speech model {} is damaged ({why}): remove it and download it again", m.name)),
    }
    for f in m.files {
        let bytes = std::fs::read(dir.join(f.name)).map_err(|e| format!("{}: {e}", f.name))?;
        if sha256_hex(&bytes) != f.sha256 {
            return Err(format!("the speech model {} is damaged ({} has changed): remove it and download it again", m.name, f.name));
        }
    }
    Ok(dir)
}

static DOWNLOADING: AtomicBool = AtomicBool::new(false);

/// Clears [`DOWNLOADING`] however the download ends.
struct Downloading;

impl Drop for Downloading {
    fn drop(&mut self) {
        DOWNLOADING.store(false, Ordering::SeqCst);
    }
}

/// Whether a model is being downloaded in this process.
pub fn downloading() -> bool {
    DOWNLOADING.load(Ordering::SeqCst)
}

/// Downloads model `m` into its folder: `progress(done, total)` in bytes as it comes, `cancel` to stop. Each file is
/// checked against its pinned size and SHA-256 before it is written; a file that doesn't match fails the download
/// and nothing of it is kept.
pub fn download(m: &ModelInfo, cancel: &Cancel, progress: &mut dyn FnMut(u64, u64)) -> Result<PathBuf, String> {
    let dir = model_dir(m).ok_or("there is no settings folder to keep speech models in")?;
    download_into(&dir, m, cancel, progress, &|url, max, cancel, on_bytes| {
        // Large files over slow lines: an hour for the whole of one file.
        let client =
            Client::new(Timeouts { connect: Duration::from_secs(20), response: Duration::from_secs(60), overall: Duration::from_secs(3600) });
        client.get(url, max, cancel, on_bytes)
    })
}

/// A GET: url, size cap, cancel flag, bytes so far.
type Fetch<'a> = dyn Fn(&str, u64, &Cancel, &mut dyn FnMut(u64)) -> Result<Vec<u8>, FetchError> + 'a;

fn download_into(dir: &Path, m: &ModelInfo, cancel: &Cancel, progress: &mut dyn FnMut(u64, u64), fetch: &Fetch<'_>) -> Result<PathBuf, String> {
    if DOWNLOADING.swap(true, Ordering::SeqCst) {
        return Err("a speech model is already being downloaded".into());
    }
    let _guard = Downloading;
    std::fs::create_dir_all(dir).map_err(|e| format!("the speech model's folder couldn't be made: {e}"))?;
    let _ = std::fs::remove_file(dir.join(MANIFEST));
    let total = m.download_size();
    let mut before = 0u64;
    for f in m.files {
        let path = dir.join(f.name);
        let have = std::fs::read(&path).ok().filter(|b| b.len() as u64 == f.size && sha256_hex(b) == f.sha256).is_some();
        if !have {
            let bytes = fetch(&m.url(f.name), f.size, cancel, &mut |n| progress(before + n, total)).map_err(|e| match e {
                FetchError::Cancelled => "the download was cancelled".to_string(),
                FetchError::TooLarge { .. } => format!("{} is larger than expected", f.name),
                FetchError::Failed(why) => format!("{} couldn't be downloaded: {why}", f.name),
            })?;
            if bytes.len() as u64 != f.size || sha256_hex(&bytes) != f.sha256 {
                return Err(format!("{} didn't match the expected file (its SHA-256 differs): nothing was kept", f.name));
            }
            let part = dir.join(format!("{}.part", f.name));
            let written = std::fs::write(&part, &bytes).and_then(|()| std::fs::rename(&part, &path));
            if let Err(e) = written {
                let _ = std::fs::remove_file(&part);
                return Err(format!("{} couldn't be saved: {e}", f.name));
            }
        }
        before += f.size;
        progress(before, total);
    }
    let files: serde_json::Map<String, Value> = m.files.iter().map(|f| (f.name.to_string(), Value::from(f.sha256))).collect();
    let manifest = json!({"model": m.id, "repo": m.repo, "revision": m.revision, "licence": m.licence, "files": files});
    std::fs::write(dir.join(MANIFEST), manifest.to_string()).map_err(|e| format!("the speech model's record couldn't be saved: {e}"))?;
    Ok(dir.to_path_buf())
}

/// Removes model `m`'s folder. Nothing to remove isn't an error.
pub fn remove(m: &ModelInfo) -> Result<(), String> {
    let dir = model_dir(m).ok_or("there is no settings folder to keep speech models in")?;
    if downloading() {
        return Err("a speech model is being downloaded: cancel it first".into());
    }
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("the speech model couldn't be removed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ModelFile;

    const FILES: &[ModelFile] = &[
        // sha256("one") and sha256("two")
        ModelFile { name: "a.json", size: 3, sha256: "7692c3ad3540bb803c020b3aee66cd8887123234ea0c6e7143c0add73ff431ed" },
        ModelFile { name: "b.bin", size: 3, sha256: "3fc4ccfe745870e2c0d99f71f30ff0656c8dedd41cc1d7d3d376b0dbe685e2f3" },
    ];
    const FAKE: ModelInfo = ModelInfo { id: "fake", name: "Fake", repo: "x/fake", revision: "r", licence: "MIT", files: FILES, memory: 0 };

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wordcraft-speech-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// A download writes the files and the record, and the model reads as ready; a file changed on disk then makes
    /// it damaged; a server that sends the wrong bytes leaves nothing behind.
    #[test]
    fn downloads_are_checked_before_they_are_kept() {
        let dir = scratch("ok");
        let good = |url: &str, _: u64, _: &Cancel, on: &mut dyn FnMut(u64)| -> Result<Vec<u8>, FetchError> {
            on(3);
            Ok(if url.ends_with("a.json") { b"one".to_vec() } else { b"two".to_vec() })
        };
        let mut seen = Vec::new();
        download_into(&dir, &FAKE, &Cancel::new(), &mut |d, t| seen.push((d, t)), &good).unwrap();
        assert_eq!(state_in(&dir, &FAKE), State::Ready);
        assert!(seen.windows(2).all(|w| w[0].0 <= w[1].0), "progress only goes forward");
        assert_eq!(seen.last(), Some(&(6, 6)));
        std::fs::write(dir.join("b.bin"), b"twoo").unwrap();
        assert!(matches!(state_in(&dir, &FAKE), State::Damaged(_)));

        let bad_dir = scratch("bad");
        let bad = |_: &str, _: u64, _: &Cancel, _: &mut dyn FnMut(u64)| -> Result<Vec<u8>, FetchError> { Ok(b"bad".to_vec()) };
        let err = download_into(&bad_dir, &FAKE, &Cancel::new(), &mut |_, _| {}, &bad).unwrap_err();
        assert!(err.contains("SHA-256"), "{err}");
        assert_eq!(state_in(&bad_dir, &FAKE), State::Missing, "nothing was kept");

        let cancelled = |_: &str, _: u64, _: &Cancel, _: &mut dyn FnMut(u64)| -> Result<Vec<u8>, FetchError> { Err(FetchError::Cancelled) };
        let err = download_into(&scratch("cancel"), &FAKE, &Cancel::new(), &mut |_, _| {}, &cancelled).unwrap_err();
        assert!(err.contains("cancelled"), "{err}");
        assert!(!downloading(), "a failed download doesn't block the next");
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(bad_dir);
    }
}
