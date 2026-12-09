//! File › Share › Co-author on a server…: connect this document to a co-authoring server, leave
//! it, and see who else is in it. The work is `crate::coauthor`'s.

use serde_json::{Value, json};

use crate::coauthor::sync;
use crate::{CmdError, CmdResult, CommandSpec, Session, p};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("share.coauthorConnect", "Co-author on a Server", "File › Share", connect)
            .params(
                r#"{"url": "wss://host[:port]/path" (ws:// only to this computer), "token": shared secret or personal token, "document": id (1–128 of A–Z a–z 0–9 . - _)}  (without `url` the dialog opens) → the status, as share.coauthorStatus. Connecting goes on in the background: the first to open a room shares this document; joining a room that has one replaces this document with the room's."#,
            )
            .pure(),
        CommandSpec::new("share.coauthorDisconnect", "Stop Co-authoring", "File › Share", disconnect)
            .params(r#"{} → {"disconnected": bool}  (the server keeps your blocks until their lease ends)"#)
            .pure(),
        CommandSpec::new("share.coauthorStatus", "Co-authoring Status", "File › Share", |s, _| Ok(sync::status(s)))
            .params(r#"{} → {"available", "state": "off"|"connecting"|"joining"|"connected"|"retrying"|"failed", "error"?, "url", "document", "active", "rev", "unconfirmed", "people": [{"name", "you"}], "locks": [{"name", "mine", "paragraphs"}], "notices": [text]}"#)
            .pure(),
    ]
}

fn connect(s: &mut Session, v: &Value) -> CmdResult {
    let Some(url) = p::str(v, "url") else {
        s.push_ui_request(json!({"open": "coauthor"}));
        return Ok(sync::status(s));
    };
    let token = p::req_str(v, "token")?;
    let document = p::req_str(v, "document")?;
    sync::connect(s, url, token, document)
}

fn disconnect(s: &mut Session, _: &Value) -> CmdResult {
    if !sync::disconnect(s) {
        return Err(CmdError::Failed("this document isn't co-authored on a server".into()));
    }
    s.status = "Stopped co-authoring".into();
    Ok(json!({"disconnected": true}))
}
