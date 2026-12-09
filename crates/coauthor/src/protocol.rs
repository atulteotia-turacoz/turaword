//! The co-authoring wire protocol: JSON text messages over WebSocket, one object per message,
//! told apart by `type`. `docs/coauthoring-server.md` §4 describes it. Shared by the client and
//! the reference server.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The protocol version a client and the server speak.
pub const VERSION: u32 = 1;
/// The longest message either end accepts, bytes (a snapshot of a large document).
pub const MAX_MESSAGE: usize = 32 << 20;
/// Most operations in one `op` message.
pub const MAX_OPS: usize = 10_000;
/// The longest id (block, client, lock), bytes.
pub const MAX_ID: usize = 64;

/// One paragraph-level operation: the same as the engine's `ParaOp`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ParaOp {
    Insert {
        id: String,
        #[serde(default)]
        after: Option<String>,
        block: Value,
    },
    Delete {
        id: String,
    },
    Replace {
        id: String,
        block: Value,
    },
}

impl ParaOp {
    pub fn id(&self) -> &str {
        match self {
            ParaOp::Insert { id, .. } | ParaOp::Delete { id } | ParaOp::Replace { id, .. } => id,
        }
    }
}

/// A block id, a client id or a lock id: 1–64 of `A–Z a–z 0–9 . - _ :`.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':'))
}

/// A block with its id.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Para {
    pub id: String,
    pub block: Value,
}

/// The first client's document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Seed {
    /// The document without its body, as WordCraft's native JSON.
    pub doc: Value,
    pub paras: Vec<Para>,
}

/// Client → server.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ClientMsg {
    #[serde(rename_all = "camelCase")]
    Join {
        doc: String,
        token: String,
        #[serde(default)]
        name: String,
        client: String,
        #[serde(default)]
        have_rev: Option<u64>,
        #[serde(default)]
        seed: Option<Seed>,
        #[serde(default)]
        version: Option<u32>,
    },
    Op {
        seq: u64,
        base: u64,
        ops: Vec<ParaOp>,
    },
    Lock {
        seq: u64,
        first: String,
        last: String,
    },
    Unlock {
        seq: u64,
        lock: String,
    },
    UnlockAll {
        seq: u64,
    },
    Presence {
        #[serde(default)]
        para: Option<String>,
    },
    Heartbeat,
}

/// An operation in the server's order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LoggedOp {
    pub rev: u64,
    /// The author's user id.
    pub author: String,
    pub name: String,
    pub client: String,
    pub seq: u64,
    pub ops: Vec<ParaOp>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockMsg {
    pub lock: String,
    pub holder: String,
    pub name: String,
    pub paras: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonMsg {
    pub conn: String,
    pub user: String,
    pub name: String,
    #[serde(default)]
    pub para: Option<String>,
}

/// Server → client.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ServerMsg {
    #[serde(rename_all = "camelCase")]
    Snapshot {
        rev: u64,
        #[serde(default)]
        doc: Option<Value>,
        /// `None`: the client's copy at `haveRev` is current, only `ops` follow.
        #[serde(default)]
        paras: Option<Vec<Para>>,
        ops: Vec<LoggedOp>,
        locks: Vec<LockMsg>,
        people: Vec<PersonMsg>,
        you: PersonMsg,
        seeded: bool,
        lease_secs: u64,
    },
    Op(LoggedOp),
    Ack {
        seq: u64,
        rev: u64,
        ops: Vec<ParaOp>,
        #[serde(default)]
        dropped: Vec<String>,
        #[serde(default)]
        overwrote: Vec<String>,
    },
    Refused {
        seq: u64,
        code: String,
        #[serde(default)]
        name: Option<String>,
        message: String,
    },
    Lock(LockMsg),
    Unlock {
        lock: String,
        reason: String,
    },
    LockDenied {
        seq: u64,
        reason: String,
        #[serde(default)]
        name: Option<String>,
    },
    People {
        people: Vec<PersonMsg>,
    },
    Overwritten {
        by: String,
        para: String,
    },
    Error {
        code: String,
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn messages_read_from_the_documented_json() {
        let m: ClientMsg = serde_json::from_value(json!({"type": "op", "seq": 3, "base": 10, "ops": [
            {"kind": "replace", "id": "a.1", "block": {"kind": "para", "text": "x", "runs": []}},
            {"kind": "insert", "id": "a.2", "after": "a.1", "block": {}},
            {"kind": "delete", "id": "b.9"}]}))
        .unwrap();
        let ClientMsg::Op { ops, .. } = m else { panic!() };
        assert_eq!(ops.iter().map(ParaOp::id).collect::<Vec<_>>(), ["a.1", "a.2", "b.9"]);
        let j: ClientMsg = serde_json::from_value(json!({"type": "join", "doc": "d", "token": "t", "client": "c", "haveRev": 4})).unwrap();
        assert!(matches!(j, ClientMsg::Join { have_rev: Some(4), .. }));
        let u: ClientMsg = serde_json::from_value(json!({"type": "unlockAll", "seq": 1})).unwrap();
        assert_eq!(u, ClientMsg::UnlockAll { seq: 1 });
    }

    #[test]
    fn ids_with_path_or_control_characters_are_refused() {
        assert!(valid_id("k3f9.12"));
        for bad in ["", "../x", "a/b", "a b", "x\n", &"a".repeat(65)] {
            assert!(!valid_id(bad), "{bad:?}");
        }
    }
}
