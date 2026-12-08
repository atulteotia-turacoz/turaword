//! Talking to an add-in: one JSON request, one JSON answer.
//!
//! A program add-in is started once, in its folder, and kept running: each request is a line
//! `{"id": n, "method": "...", "params": {...}}` on its stdin, and its answer the line on its stdout with the same id,
//! `{"id": n, "result": ...}` or `{"id": n, "error": "..."}`. Lines that aren't answers to the request (log output,
//! an old answer) are skipped. A program that doesn't answer in time, answers too much or stops is stopped, and the
//! next request starts it again. An endpoint add-in gets the same request as an HTTPS POST and answers in the body.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::http::Client;

/// Longest answer line or body read, bytes.
pub const MAX_ANSWER: usize = 64 << 20;
/// Most lines skipped while waiting for one answer.
const MAX_SKIPPED: usize = 10_000;

/// A program add-in that is running.
pub struct Process {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<Result<String, String>>,
    next: u64,
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Process {
    /// Starts `program` with `args` in `folder`, its stderr discarded.
    pub fn start(program: &Path, args: &[String], folder: &Path) -> Result<Process, String> {
        let mut cmd = Command::new(program);
        cmd.args(args).current_dir(folder).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW: a console program doesn't flash a window.
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd.spawn().map_err(|e| format!("the add-in's program couldn't start: {e}"))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            return Err("the add-in's program has no input or output".into());
        };
        let (tx, lines) = channel();
        let spawned = std::thread::Builder::new().name("wordcraft-addin".into()).spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut buf = Vec::new();
                match (&mut reader).take(MAX_ANSWER as u64 + 1).read_until(b'\n', &mut buf) {
                    Ok(0) => {
                        let _ = tx.send(Err("the add-in's program stopped".into()));
                        return;
                    }
                    Ok(_) if buf.len() > MAX_ANSWER => {
                        let _ = tx.send(Err("the add-in's answer is longer than 64 MB".into()));
                        return;
                    }
                    Ok(_) => {
                        if tx.send(Ok(String::from_utf8_lossy(&buf).into_owned())).is_err() {
                            return;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(format!("the add-in's output can't be read: {e}")));
                        return;
                    }
                }
            }
        });
        if let Err(e) = spawned {
            let _ = child.kill();
            return Err(format!("the add-in's reader couldn't start: {e}"));
        }
        Ok(Process { child, stdin, lines, next: 1 })
    }

    /// Sends one request and waits up to `timeout` for its answer. An `Err` means the process should be dropped.
    pub fn call(&mut self, method: &str, params: &Value, timeout: Duration) -> Result<Answer, String> {
        let id = self.next;
        self.next += 1;
        let mut line = serde_json::to_vec(&json!({"id": id, "method": method, "params": params})).map_err(|e| e.to_string())?;
        line.push(b'\n');
        self.stdin.write_all(&line).and_then(|()| self.stdin.flush()).map_err(|_| "the add-in's program stopped".to_string())?;
        let deadline = Instant::now() + timeout;
        for _ in 0..MAX_SKIPPED {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = match self.lines.recv_timeout(left) {
                Ok(line) => line?,
                Err(RecvTimeoutError::Timeout) => return Err(format!("the add-in didn't answer within {} seconds", timeout.as_secs())),
                Err(RecvTimeoutError::Disconnected) => return Err("the add-in's program stopped".into()),
            };
            if let Some(answer) = answer_for(line.trim(), id) {
                return Ok(answer);
            }
        }
        Err("the add-in wrote too much without answering".into())
    }
}

/// What an add-in answered: its result, or the error it reported (which doesn't mean it broke).
pub type Answer = Result<Value, String>;

/// The answer in `line` when it is the one for request `id`.
fn answer_for(line: &str, id: u64) -> Option<Answer> {
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("id").and_then(Value::as_u64) != Some(id) {
        return None;
    }
    Some(parse_answer(&v))
}

fn parse_answer(v: &Value) -> Answer {
    if let Some(e) = v.get("error").filter(|e| !e.is_null()) {
        let msg =
            e.as_str().map(str::to_string).or_else(|| e.get("message").and_then(Value::as_str).map(str::to_string)).unwrap_or_else(|| e.to_string());
        return Err(msg.chars().take(500).collect());
    }
    Ok(v.get("result").cloned().unwrap_or(Value::Null))
}

/// Sends one request to an endpoint add-in. The outer `Err` is a failure to reach it.
pub fn post(client: &Client, url: &str, method: &str, params: &Value, timeout: Duration) -> Result<Answer, String> {
    let body = serde_json::to_vec(&json!({"id": 1, "method": method, "params": params})).map_err(|e| e.to_string())?;
    let bytes = client.post_json(url, &body, MAX_ANSWER, timeout)?;
    let v: Value = serde_json::from_slice(&bytes).map_err(|_| "the add-in's answer isn't JSON".to_string())?;
    Ok(parse_answer(&v))
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;

    fn sh(script: &str) -> Process {
        Process::start(Path::new("/bin/sh"), &["-c".to_string(), script.to_string()], &std::env::temp_dir()).unwrap()
    }

    /// The answer with the request's id is taken; log lines and other ids before it are skipped.
    #[test]
    fn a_program_answers_over_json_lines() {
        let mut p = sh(
            r#"read line; echo "starting up"; echo '{"id":99,"result":"old"}'; echo '{"id":1,"result":{"text":"olleh"}}'; read line; echo '{"id":2,"error":"no such method"}'; sleep 5"#,
        );
        let first = p.call("translate", &json!({"text": "hello"}), Duration::from_secs(5)).unwrap();
        assert_eq!(first.unwrap()["text"], "olleh");
        let second = p.call("nope", &json!({}), Duration::from_secs(5)).unwrap();
        assert!(second.is_err_and(|e| e.contains("no such method")), "the add-in's own error is passed on");
    }

    /// A program that says nothing times out, and one that stops is reported, without hanging or crashing.
    #[test]
    fn a_silent_or_stopped_program_is_an_error() {
        let mut silent = sh("sleep 10");
        let started = Instant::now();
        assert!(silent.call("translate", &json!({}), Duration::from_millis(300)).is_err());
        assert!(started.elapsed() < Duration::from_secs(5), "the wait ended at the timeout");
        let mut gone = sh("exit 0");
        assert!(gone.call("translate", &json!({}), Duration::from_secs(5)).is_err());
    }
}
