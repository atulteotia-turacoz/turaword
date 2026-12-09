//! `addin.json`: what an add-in is and how to reach it, read and checked before anything runs.

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use wordcraft_engine::addins::{AddinCommand, AddinInfo, CAPABILITIES, COMMANDS};

/// The manifest's file name.
pub const FILE: &str = "addin.json";
/// Largest manifest read, bytes.
pub const MAX_MANIFEST: usize = 64 << 10;
/// How long a call waits for its answer when the manifest doesn't say.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// The longest wait a manifest may ask for.
pub const MAX_TIMEOUT: Duration = Duration::from_secs(120);

/// How the add-in is reached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Transport {
    /// A program, started in the add-in's folder, speaking JSON lines on stdin and stdout.
    Program { program: String, args: Vec<String> },
    /// An HTTPS address taking each request as a JSON POST.
    Endpoint(String),
}

/// A checked manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub info: AddinInfo,
    pub transport: Transport,
    pub timeout: Duration,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Raw {
    id: String,
    name: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    publisher: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    capabilities: Vec<Value>,
    run: Option<RawRun>,
    endpoint: Option<String>,
    #[serde(default)]
    commands: Vec<RawCommand>,
    timeout: Option<f64>,
}

#[derive(Deserialize)]
struct RawRun {
    program: String,
    #[serde(default)]
    args: Vec<String>,
}

#[derive(Deserialize)]
struct RawCommand {
    id: String,
    label: String,
}

/// Whether `id` is an add-in or command id: 1–64 of `a-z 0-9 . - _`, not starting with `.`.
pub fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && !id.starts_with('.')
        && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-' | '_'))
}

/// A field that people read: trimmed, at most `max` characters, no control characters except in a description.
fn text(field: &str, value: &str, max: usize, required: bool) -> Result<String, String> {
    let v = value.trim();
    if required && v.is_empty() {
        return Err(format!("the add-in's `{field}` is empty"));
    }
    if v.chars().count() > max {
        return Err(format!("the add-in's `{field}` is longer than {max} characters"));
    }
    if v.chars().any(|c| c.is_control() && !(field == "description" && matches!(c, '\n' | '\t'))) {
        return Err(format!("the add-in's `{field}` has control characters"));
    }
    Ok(v.to_string())
}

/// Whether `url` may be an endpoint: `https://`, or `http://` to this computer.
pub fn endpoint_ok(url: &str) -> bool {
    wordcraft_engine::addins::store_url(url).is_ok_and(|u| !u.is_empty())
}

/// A program path relative to the add-in's folder that stays inside it.
fn relative_inside(p: &str) -> bool {
    let path = Path::new(p);
    !p.is_empty() && path.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

/// Reads and checks a manifest's bytes. Unknown capabilities are left out; an add-in must declare at least one known.
pub fn parse(bytes: &[u8]) -> Result<Manifest, String> {
    if bytes.len() > MAX_MANIFEST {
        return Err("the add-in's addin.json is larger than 64 KB".into());
    }
    let raw: Raw = serde_json::from_slice(bytes).map_err(|e| format!("the add-in's addin.json can't be read: {e}"))?;
    if !valid_id(&raw.id) {
        return Err("the add-in's `id` must be 1–64 lower-case letters, digits, dots, dashes or underscores".into());
    }
    let capabilities: Vec<String> =
        CAPABILITIES.iter().filter(|known| raw.capabilities.iter().any(|c| c.as_str() == Some(**known))).map(|c| c.to_string()).collect();
    if capabilities.is_empty() {
        return Err(format!("the add-in declares none of the capabilities WordCraft knows ({})", CAPABILITIES.join(", ")));
    }
    let transport = match (raw.run, raw.endpoint) {
        (Some(run), None) => {
            let program = run.program.trim().to_string();
            if program.len() > 260 || !relative_inside(&program) {
                return Err("the add-in's `run.program` must be a program name or a path inside its folder".into());
            }
            if run.args.len() > 32 || run.args.iter().any(|a| a.len() > 1000 || a.contains('\0')) {
                return Err("the add-in's `run.args` are too many or too long".into());
            }
            Transport::Program { program, args: run.args }
        }
        (None, Some(url)) if endpoint_ok(&url) => Transport::Endpoint(url.trim().to_string()),
        (None, Some(_)) => return Err("the add-in's `endpoint` must start with https://".into()),
        _ => return Err("the add-in needs either `run` (a program) or `endpoint` (an https:// address), not both".into()),
    };
    let commands = if capabilities.iter().any(|c| c == COMMANDS) {
        if raw.commands.len() > 50 {
            return Err("the add-in offers more than 50 commands".into());
        }
        raw.commands
            .iter()
            .map(|c| {
                if !valid_id(&c.id) {
                    return Err(format!("the add-in's command id `{}` isn't valid", c.id.chars().take(64).collect::<String>()));
                }
                Ok(AddinCommand { id: c.id.clone(), label: text("commands.label", &c.label, 100, true)? })
            })
            .collect::<Result<Vec<_>, String>>()?
    } else {
        Vec::new()
    };
    let timeout = match raw.timeout {
        Some(t) if t.is_finite() && t > 0.0 => Duration::from_secs_f64(t.min(MAX_TIMEOUT.as_secs_f64())),
        _ => DEFAULT_TIMEOUT,
    };
    let info = AddinInfo {
        id: raw.id,
        name: text("name", &raw.name, 100, true)?,
        version: text("version", &raw.version, 32, false)?,
        publisher: text("publisher", &raw.publisher, 100, false)?,
        description: text("description", &raw.description, 2000, false)?,
        capabilities,
        transport: match transport {
            Transport::Program { .. } => "program".into(),
            Transport::Endpoint(_) => "endpoint".into(),
        },
        commands,
        folder: String::new(),
    };
    Ok(Manifest { info, transport, timeout })
}

/// Reads `<folder>/addin.json`.
pub fn read(folder: &Path) -> Result<Manifest, String> {
    let path = folder.join(FILE);
    let meta = std::fs::symlink_metadata(&path).map_err(|_| "the folder has no addin.json".to_string())?;
    if !meta.is_file() || meta.len() > MAX_MANIFEST as u64 {
        return Err("the add-in's addin.json is not a file of at most 64 KB".into());
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("addin.json can't be read: {e}"))?;
    let mut m = parse(&bytes)?;
    m.info.folder = folder.display().to_string();
    Ok(m)
}

/// The program a `run` manifest starts: a path inside `folder` when the name has a separator or names a file there,
/// else a program found on the system's `PATH`. Refused when it is neither, or when a path leaves the folder.
pub fn resolve_program(folder: &Path, program: &str) -> Result<PathBuf, String> {
    let missing = || format!("the add-in's program `{program}` isn't in its folder or on this computer");
    let inside = folder.join(program);
    let has_separator = program.contains('/') || program.contains('\\');
    if has_separator || inside.is_file() {
        let root = folder.canonicalize().map_err(|e| format!("the add-in's folder can't be read: {e}"))?;
        let real = inside.canonicalize().map_err(|_| missing())?;
        if !real.starts_with(&root) {
            return Err(format!("the add-in's program `{program}` is outside its folder"));
        }
        if !real.is_file() {
            return Err(missing());
        }
        return Ok(real);
    }
    on_path(program).ok_or_else(missing)
}

/// `name` on the `PATH`, with the executable extensions on Windows.
fn on_path(name: &str) -> Option<PathBuf> {
    let dirs = std::env::var_os("PATH")?;
    let exts: Vec<String> = if cfg!(windows) { vec![String::new(), ".exe".into(), ".cmd".into(), ".bat".into()] } else { vec![String::new()] };
    std::env::split_paths(&dirs).filter(|d| d.is_absolute()).find_map(|d| exts.iter().map(|e| d.join(format!("{name}{e}"))).find(|p| p.is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(extra: &str) -> String {
        format!(r#"{{"id": "example.reverse", "name": "Reverse", "publisher": "Example", "capabilities": ["translate", "teleport"], {extra}}}"#)
    }

    #[test]
    fn a_good_manifest_reads_and_unknown_capabilities_are_left_out() {
        let m = parse(manifest(r#""run": {"program": "python3", "args": ["reverse.py"]}"#).as_bytes()).unwrap();
        assert_eq!(m.info.capabilities, vec!["translate"]);
        assert!(matches!(m.transport, Transport::Program { .. }));
        let m = parse(manifest(r#""endpoint": "https://addins.example.org/reverse", "timeout": 9999"#).as_bytes()).unwrap();
        assert!(m.timeout <= MAX_TIMEOUT, "a long timeout is capped");
        let speech = br#"{"id": "example.ears", "name": "Ears", "capabilities": ["speech"], "endpoint": "https://addins.example.org/ears"}"#;
        assert_eq!(parse(speech).unwrap().info.capabilities, vec!["speech"], "a speech add-in is taken for Dictate");
    }

    /// Hostile or broken manifests are refused with a reason, never a crash.
    #[test]
    fn hostile_manifests_are_refused() {
        let cases = [
            manifest(r#""run": {"program": "../../bin/sh"}"#),
            manifest(r#""run": {"program": "/bin/sh"}"#),
            manifest(r#""endpoint": "http://addins.example.org""#),
            manifest(r#""endpoint": "https://a.example.org", "run": {"program": "x"}"#),
            manifest(r#""version": "1""#),
            r#"{"id": "../evil", "name": "x", "capabilities": ["translate"], "endpoint": "https://a.example.org"}"#.to_string(),
            r#"{"id": "ok", "name": "", "capabilities": ["translate"], "endpoint": "https://a.example.org"}"#.to_string(),
            r#"{"id": "ok", "name": "x", "capabilities": ["teleport"], "endpoint": "https://a.example.org"}"#.to_string(),
            r#"{"id": "ok", "name": "x\u001b[2J", "capabilities": ["translate"], "endpoint": "https://a.example.org"}"#.to_string(),
            "not json".to_string(),
            format!(r#"{{"id": "ok", "name": "{}", "capabilities": ["translate"], "endpoint": "https://a.example.org"}}"#, "n".repeat(MAX_MANIFEST)),
        ];
        for case in cases {
            assert!(parse(case.as_bytes()).is_err(), "refused: {}", case.chars().take(120).collect::<String>());
        }
    }

    #[test]
    fn a_program_path_must_stay_in_its_folder_and_exist() {
        let dir = std::env::temp_dir().join(format!("wordcraft-addins-prog-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin/run"), b"#!/bin/sh\n").unwrap();
        assert!(resolve_program(&dir, "bin/run").is_ok_and(|p| p.ends_with("bin/run")));
        assert!(resolve_program(&dir, "bin/missing").is_err(), "a missing program");
        assert!(resolve_program(&dir, "no-such-program-anywhere-1234").is_err(), "not on PATH either");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/bin/sh", dir.join("bin/escape")).unwrap();
            assert!(resolve_program(&dir, "bin/escape").is_err(), "a link out of the folder");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
