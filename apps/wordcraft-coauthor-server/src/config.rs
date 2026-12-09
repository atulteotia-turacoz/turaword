//! Configuration: a TOML file, command-line flags over it, and who may connect.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

/// Who may connect.
#[derive(Clone)]
pub enum Auth {
    /// Anyone who knows the secret; the name others see is the one the client gives.
    Secret(String),
    /// A token per person, from a file of `token name…` lines; the name is the file's.
    Tokens(Vec<(String, String)>),
}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Auth::Secret(_) => write!(f, "Auth::Secret(…)"),
            Auth::Tokens(t) => write!(f, "Auth::Tokens({} tokens)", t.len()),
        }
    }
}

/// Compares without stopping at the first difference, so timing tells nothing about the secret.
fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

impl Auth {
    /// The user id and the name for a token, or `None` when it isn't valid.
    pub fn check(&self, token: &str, asked_name: &str) -> Option<(String, String)> {
        match self {
            Auth::Secret(s) => same(s, token).then(|| (format!("name:{}", asked_name.to_lowercase()), asked_name.to_string())),
            Auth::Tokens(list) => {
                let mut found = None;
                for (t, name) in list {
                    if same(t, token) {
                        found = Some((format!("token:{name}"), name.clone()));
                    }
                }
                found
            }
        }
    }

    /// Reads a token file: one `token name` per line (the name may have spaces); `#` starts a comment.
    pub fn read_tokens(text: &str) -> Result<Auth, String> {
        let mut list = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (token, name) = line.split_once(char::is_whitespace).ok_or_else(|| format!("line {}: a token, a space and a name", n + 1))?;
            if token.len() < 16 {
                return Err(format!("line {}: a token is at least 16 characters", n + 1));
            }
            list.push((token.to_string(), name.trim().to_string()));
        }
        if list.is_empty() {
            return Err("the token file lists no tokens".into());
        }
        Ok(Auth::Tokens(list))
    }
}

/// The server's settings.
#[derive(Clone, Debug)]
pub struct Config {
    pub listen: String,
    /// Where rooms are saved; `None` keeps them in memory only.
    pub data_dir: Option<PathBuf>,
    pub auth: Auth,
    pub lock_lease_secs: u64,
    pub snapshot_every: usize,
    pub max_message_bytes: usize,
    pub max_locks_per_user: usize,
}

impl Config {
    /// In memory, on a free local port, with this secret (tests).
    pub fn local(secret: &str) -> Config {
        Config {
            listen: "127.0.0.1:0".into(),
            data_dir: None,
            auth: Auth::Secret(secret.into()),
            lock_lease_secs: 120,
            snapshot_every: 200,
            max_message_bytes: wordcraft_coauthor::protocol::MAX_MESSAGE,
            max_locks_per_user: 50,
        }
    }

    pub fn lease(&self) -> Duration {
        Duration::from_secs(self.lock_lease_secs.max(1))
    }
}

/// The TOML file.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    listen: Option<String>,
    data_dir: Option<PathBuf>,
    secret_file: Option<PathBuf>,
    tokens_file: Option<PathBuf>,
    lock_lease_secs: Option<u64>,
    snapshot_every: Option<usize>,
    max_message_bytes: Option<usize>,
    max_locks_per_user: Option<usize>,
}

pub const USAGE: &str = "\
wordcraft-coauthor-server: WordCraft's reference co-authoring server (plain ws://; put TLS in front of it)

  --config FILE          a TOML file with the settings below (flags win over it)
  --listen ADDR          where to listen (default 127.0.0.1:8787)
  --data-dir DIR         where rooms are saved (a folder per document); without it, memory only
  --secret-file FILE     a file holding the shared secret (or set WORDCRAFT_COAUTHOR_SECRET)
  --tokens-file FILE     a file of `token name` lines, one person each
  --lock-lease-secs N    how long a Block Authors lock lasts without a heartbeat (default 120)
  --snapshot-every N     operations between snapshots (default 200)
  --help";

fn read_file(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Reads the command line (and the file it names) and the environment.
pub fn from_args(args: &[String], env_secret: Option<String>) -> Result<Config, String> {
    let mut flags: Vec<(String, String)> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--help" || a == "-h" {
            return Err(USAGE.into());
        }
        let Some(name) = a.strip_prefix("--") else { return Err(format!("unexpected {a}\n\n{USAGE}")) };
        let value = it.next().ok_or_else(|| format!("--{name} needs a value"))?;
        flags.push((name.to_string(), value.clone()));
    }
    let flag = |n: &str| flags.iter().rev().find(|(k, _)| k == n).map(|(_, v)| v.clone());
    let known = ["config", "listen", "data-dir", "secret-file", "tokens-file", "lock-lease-secs", "snapshot-every"];
    if let Some((k, _)) = flags.iter().find(|(k, _)| !known.contains(&k.as_str())) {
        return Err(format!("unknown flag --{k}\n\n{USAGE}"));
    }
    let file: File = match flag("config") {
        Some(p) => toml::from_str(&read_file(Path::new(&p))?).map_err(|e| format!("{p}: {e}"))?,
        None => File::default(),
    };
    let num = |n: &str, v: Option<u64>| -> Result<Option<u64>, String> {
        match flag(n) {
            Some(s) => s.parse().map(Some).map_err(|_| format!("--{n}: a number")),
            None => Ok(v),
        }
    };
    let secret_file = flag("secret-file").map(PathBuf::from).or(file.secret_file);
    let tokens_file = flag("tokens-file").map(PathBuf::from).or(file.tokens_file);
    let auth = match (tokens_file, secret_file, env_secret.filter(|s| !s.is_empty())) {
        (Some(t), _, _) => Auth::read_tokens(&read_file(&t)?)?,
        (None, Some(s), _) => Auth::Secret(read_file(&s)?.trim().to_string()),
        (None, None, Some(s)) => Auth::Secret(s),
        (None, None, None) => return Err("give --tokens-file, --secret-file or WORDCRAFT_COAUTHOR_SECRET: the server never runs open".into()),
    };
    if let Auth::Secret(s) = &auth
        && s.len() < 16
    {
        return Err("the shared secret is at least 16 characters".into());
    }
    Ok(Config {
        listen: flag("listen").or(file.listen).unwrap_or_else(|| "127.0.0.1:8787".into()),
        data_dir: flag("data-dir").map(PathBuf::from).or(file.data_dir),
        auth,
        lock_lease_secs: num("lock-lease-secs", file.lock_lease_secs)?.unwrap_or(120).max(5),
        snapshot_every: num("snapshot-every", file.snapshot_every.map(|n| n as u64))?.map_or(200, |n| n as usize).max(1),
        max_message_bytes: file.max_message_bytes.unwrap_or(wordcraft_coauthor::protocol::MAX_MESSAGE),
        max_locks_per_user: file.max_locks_per_user.unwrap_or(50),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_file_names_each_person_and_wrong_tokens_get_nothing() {
        let auth = Auth::read_tokens("# team\n0123456789abcdef Ada Lovelace\nfedcba9876543210 Grace\n").unwrap();
        assert_eq!(auth.check("0123456789abcdef", "Mallory").map(|(_, n)| n).as_deref(), Some("Ada Lovelace"));
        assert_eq!(auth.check("0123456789abcdeX", "Ada"), None);
        assert!(Auth::read_tokens("short Ada\n").is_err());
    }

    #[test]
    fn the_server_refuses_to_run_without_a_secret_or_tokens() {
        assert!(from_args(&[], None).is_err());
        let c = from_args(&["--lock-lease-secs".into(), "30".into()], Some("a-long-enough-secret".into())).unwrap();
        assert_eq!(c.lock_lease_secs, 30);
        assert!(from_args(&[], Some("short".into())).is_err());
    }
}
