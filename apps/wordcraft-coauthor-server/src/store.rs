//! Storage: a folder per document under the data folder, holding `snapshot.json` (the document
//! at one revision) and `ops.jsonl` (each operation after it, one JSON object a line). A snapshot
//! is written to a temporary file and renamed over the old one, then the log is emptied.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use wordcraft_coauthor::protocol::{LoggedOp, Para};

/// The saved state of a room.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub rev: u64,
    pub doc: Option<Value>,
    pub paras: Vec<Para>,
    pub gone: HashMap<String, Option<String>>,
    pub seen: HashMap<String, (u64, u64)>,
}

/// One document's folder.
#[derive(Clone, Debug)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    /// The folder for document `id` (checked by the caller: letters, digits, `.`, `-`, `_`).
    pub fn new(root: &Path, id: &str) -> Store {
        Store { dir: root.join(id) }
    }

    fn snapshot(&self) -> PathBuf {
        self.dir.join("snapshot.json")
    }

    fn ops(&self) -> PathBuf {
        self.dir.join("ops.jsonl")
    }

    /// The snapshot and the operations after it. A log line cut short by a crash ends the log.
    pub fn load(&self) -> std::io::Result<(Saved, Vec<LoggedOp>)> {
        let saved = match fs::read(self.snapshot()) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(std::io::Error::other)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Saved::default(),
            Err(e) => return Err(e),
        };
        let mut ops = Vec::new();
        if let Ok(f) = File::open(self.ops()) {
            for line in BufReader::new(f).lines() {
                let Ok(line) = line else { break };
                match serde_json::from_str::<LoggedOp>(&line) {
                    Ok(op) => ops.push(op),
                    Err(_) => break,
                }
            }
        }
        Ok((saved, ops))
    }

    pub fn save_snapshot(&self, saved: &Saved) -> std::io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let tmp = self.dir.join("snapshot.json.tmp");
        {
            let mut f = File::create(&tmp)?;
            f.write_all(&serde_json::to_vec(saved).map_err(std::io::Error::other)?)?;
            f.sync_all()?;
        }
        fs::rename(&tmp, self.snapshot())?;
        File::create(self.ops())?.sync_all()
    }

    pub fn append(&self, op: &LoggedOp) -> std::io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let mut f = OpenOptions::new().create(true).append(true).open(self.ops())?;
        let mut line = serde_json::to_vec(op).map_err(std::io::Error::other)?;
        line.push(b'\n');
        f.write_all(&line)?;
        f.sync_data()
    }
}
