//! The session's side of co-authoring: the stable block ids, the server's state as last
//! confirmed, the local operations it hasn't confirmed yet, the room's locks and people.
//!
//! The local body is always the confirmed state with the unconfirmed operations replayed on it
//! ([`rebuild`]), by the same rules the server applies them with, so once every operation is
//! confirmed each client holds what the server holds. Remote changes come in outside the undo
//! history: they are applied to the document and to the undo steps that still hold the blocks they
//! change, so the local user's Undo takes back only the local user's edits.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};
use wordcraft_doc::{Block, Document, Path, StoryRef};

use super::diff::{Listed, Local, apply, diff};
use super::{Incoming, JoinRequest, Link, LockInfo, Logged, Outgoing, ParaOp, Person, Seed, Snapshot};
use crate::cmd::block_authors::AuthorBlock;
use crate::{CmdError, CmdResult, Session};

/// Most notices kept for the status.
const MAX_NOTICES: usize = 20;
/// Most unconfirmed operation batches kept while offline; more are folded into one.
const MAX_PENDING: usize = 10_000;

/// Where the connection is.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Phase {
    Connecting,
    Joining,
    Live,
    /// Lost; the link is trying again.
    Retrying(String),
    /// Ended by the server or the network for good.
    Failed(String),
}

/// Local operations the server hasn't confirmed.
struct Pending {
    seq: u64,
    ops: Vec<Local>,
}

/// One co-authoring session.
pub struct Live {
    link: Mutex<Box<dyn Link>>,
    client: String,
    url: String,
    document: String,
    token: zeroize::Zeroizing<String>,
    name: String,
    /// The session document this is about ([`Session::document_id`]).
    doc_id: u64,
    phase: Phase,
    joined_once: bool,
    rev: u64,
    confirmed: Listed,
    pending: Vec<Pending>,
    ids: Vec<String>,
    shadow: Vec<Arc<Block>>,
    next_id: u64,
    next_seq: u64,
    locks: Vec<LockInfo>,
    people: Vec<Person>,
    you: Option<Person>,
    notices: Vec<(u64, String)>,
    serial: u64,
    presence_sent: Option<Option<String>>,
    /// Changes when the locks or the people change (front ends key caches on it).
    stamp: u64,
    /// A command is running: nested commands neither pump nor send.
    pub(crate) busy: bool,
    /// The front end pumps once a frame, so commands don't.
    front_end: bool,
}

impl Live {
    fn link(&self) -> std::sync::MutexGuard<'_, Box<dyn Link>> {
        self.link.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn send(&self, msg: Outgoing) {
        self.link().send(msg);
    }

    fn note(&mut self, text: impl Into<String>) {
        self.serial += 1;
        self.notices.push((self.serial, text.into()));
        if self.notices.len() > MAX_NOTICES {
            self.notices.remove(0);
        }
    }

    fn me(&self) -> &str {
        self.you.as_ref().map_or("", |y| y.user.as_str())
    }

    fn send_pending(&self) {
        for p in &self.pending {
            self.send(Outgoing::Ops { seq: p.seq, base: self.rev, ops: p.ops.iter().filter_map(to_wire).collect() });
        }
    }

    /// Ids this client makes: its id, then a counter.
    fn minter(&self) -> (String, u64) {
        (self.client.clone(), self.next_id)
    }
}

fn to_wire(op: &Local) -> Option<ParaOp> {
    Some(match op {
        Local::Insert { id, after, block } => ParaOp::Insert { id: id.clone(), after: after.clone(), block: serde_json::to_value(&**block).ok()? },
        Local::Delete { id } => ParaOp::Delete { id: id.clone() },
        Local::Replace { id, block } => ParaOp::Replace { id: id.clone(), block: serde_json::to_value(&**block).ok()? },
    })
}

/// Reads a block, reusing `reuse` when it holds the same content (so unchanged blocks stay the
/// same allocation as the page's and the undo steps').
fn read_block(v: &Value, reuse: Option<&Arc<Block>>) -> Option<Arc<Block>> {
    let b: Block = serde_json::from_value(v.clone()).ok()?;
    match reuse {
        Some(r) if **r == b => Some(r.clone()),
        _ => Some(Arc::new(b)),
    }
}

/// The server's form of operations, with blocks read (or taken from `ours` when the server
/// applied the same block this client sent).
fn from_wire(ops: &[ParaOp], ours: &[Local], live: &Listed) -> Vec<Local> {
    let find = |id: &str| ours.iter().find(|o| o.id() == id);
    let current = |id: &str| live.iter().find(|(i, _)| i == id).map(|(_, b)| b);
    ops.iter()
        .filter_map(|op| match op {
            ParaOp::Insert { id, after, block } => {
                let mine = match find(id) {
                    Some(Local::Insert { block: b, .. }) => Some(b),
                    _ => None,
                };
                Some(Local::Insert { id: id.clone(), after: after.clone(), block: read_block(block, mine)? })
            }
            ParaOp::Delete { id } => Some(Local::Delete { id: id.clone() }),
            ParaOp::Replace { id, block } => {
                let mine = match find(id) {
                    Some(Local::Replace { block: b, .. }) => Some(b),
                    _ => current(id),
                };
                Some(Local::Replace { id: id.clone(), block: read_block(block, mine)? })
            }
        })
        .collect()
}

/// Whether a command on this session should sync (the co-authored document is the active one).
fn bound(s: &Session) -> bool {
    s.coauthor.as_ref().is_some_and(|l| l.doc_id == s.document_id())
}

/// Takes the live session out to work on it beside the session, and puts it back.
fn with_live<T>(s: &mut Session, f: impl FnOnce(&mut Session, &mut Live) -> T) -> Option<T> {
    let mut live = s.coauthor.take()?;
    let out = f(s, &mut live);
    s.coauthor = Some(live);
    Some(out)
}

/// Captures local changes since the last capture as operations, and sends them when connected.
fn capture(s: &Session, live: &mut Live) {
    let body = &s.doc.body;
    if body.len() == live.shadow.len() && body.iter().zip(&live.shadow).all(|(a, b)| Arc::ptr_eq(a, b)) {
        return;
    }
    let (prefix, mut n) = live.minter();
    let (ops, ids) = diff(&live.shadow, &live.ids, body, || {
        n += 1;
        format!("{prefix}.{n}")
    });
    live.next_id = n;
    live.ids = ids;
    live.shadow = body.clone();
    if ops.is_empty() {
        return;
    }
    live.next_seq += 1;
    let seq = live.next_seq;
    if live.phase == Phase::Live {
        live.send(Outgoing::Ops { seq, base: live.rev, ops: ops.iter().filter_map(to_wire).collect() });
    }
    live.pending.push(Pending { seq, ops });
    if live.pending.len() > MAX_PENDING {
        // Offline for a long time: fold the oldest two (both unsent) into one.
        let second = live.pending.remove(1);
        if let Some(first) = live.pending.first_mut() {
            first.ops.extend(second.ops);
        }
    }
}

/// Makes the local body the confirmed state with the unconfirmed operations on it.
fn rebuild(s: &mut Session, live: &mut Live) {
    let mut list = live.confirmed.clone();
    for p in &live.pending {
        for op in &p.ops {
            apply(&mut list, op, &live.ids);
        }
    }
    let same = list.len() == live.ids.len() && list.iter().zip(live.ids.iter().zip(&live.shadow)).all(|((i, b), (j, c))| i == j && Arc::ptr_eq(b, c));
    if same {
        return;
    }
    let old: Listed = live.ids.iter().cloned().zip(live.shadow.iter().cloned()).collect();
    s.set_remote_body(&old, &list);
    live.ids = list.iter().map(|(i, _)| i.clone()).collect();
    live.shadow = s.doc.body.clone();
    // A body every block of which went gets an empty paragraph, which is then an edit of its own.
    if live.shadow.len() != live.ids.len() {
        capture(s, live);
    }
}

/// The operation of someone else, or this client's own one seen again after a reconnect.
fn take_logged(live: &mut Live, l: &Logged) {
    let ours = if l.client == live.client { live.pending.iter().position(|p| p.seq == l.seq).map(|i| live.pending.remove(i)) } else { None };
    let mine = ours.as_ref().map(|p| p.ops.as_slice()).unwrap_or_default();
    let ops = from_wire(&l.ops, mine, &live.confirmed);
    let hint: Vec<String> = live.confirmed.iter().map(|(i, _)| i.clone()).collect();
    for op in &ops {
        apply(&mut live.confirmed, op, &hint);
    }
    live.rev = live.rev.max(l.rev);
}

fn seed(s: &Session, live: &Live) -> Option<Seed> {
    let mut doc = serde_json::to_value(&s.doc).ok()?;
    if let Some(m) = doc.as_object_mut() {
        m.insert("body".into(), json!([]));
    }
    let paras = live.ids.iter().zip(&live.shadow).filter_map(|(i, b)| Some((i.clone(), serde_json::to_value(&**b).ok()?))).collect();
    Some(Seed { doc, paras })
}

fn on_snapshot(s: &mut Session, live: &mut Live, sn: Snapshot, rebuild_needed: &mut bool) {
    let replace = !live.joined_once && !sn.seeded && sn.paras.is_some();
    if let Some(paras) = &sn.paras {
        let local: HashMap<&str, &Arc<Block>> = live.ids.iter().map(String::as_str).zip(&live.shadow).collect();
        let mut bad = 0;
        live.confirmed = paras
            .iter()
            .filter_map(|(id, v)| {
                let b = read_block(v, local.get(id.as_str()).copied());
                bad += usize::from(b.is_none());
                Some((id.clone(), b?))
            })
            .collect();
        if bad > 0 {
            live.note(format!("{bad} paragraphs from the server couldn't be read and are left out"));
        }
        live.rev = sn.rev;
    }
    for l in &sn.ops {
        take_logged(live, l);
    }
    live.locks = sn.locks;
    live.people = sn.people;
    live.you = Some(sn.you);
    live.stamp += 1;
    live.phase = Phase::Live;
    if replace {
        // Joining a room that already has the document: the server's copy replaces this one.
        live.pending.clear();
        let mut doc: Document = sn.doc.and_then(|d| serde_json::from_value(d).ok()).unwrap_or_else(|| s.doc.clone());
        doc.body = live.confirmed.iter().map(|(_, b)| b.clone()).collect();
        s.replace_for_coauthor(doc);
        live.ids = live.confirmed.iter().map(|(i, _)| i.clone()).collect();
        live.shadow = s.doc.body.clone();
        if live.shadow.len() != live.ids.len() {
            capture(s, live);
        }
        live.note("Joined the shared document: you now see the server's copy");
    } else {
        *rebuild_needed = true;
        if !live.joined_once {
            live.note(if sn.seeded { "Connected: this document is now shared on the server" } else { "Connected to the shared document" });
        } else {
            live.note("Connected again: changes made meanwhile are merged");
        }
    }
    live.joined_once = true;
    live.send_pending();
}

fn handle(s: &mut Session, live: &mut Live, ev: Incoming, rebuild_needed: &mut bool) {
    match ev {
        Incoming::Connected => {
            live.phase = Phase::Joining;
            let req = JoinRequest {
                document: live.document.clone(),
                token: live.token.to_string(),
                name: live.name.clone(),
                client: live.client.clone(),
                have_rev: live.joined_once.then_some(live.rev),
                seed: if live.joined_once { None } else { seed(s, live) },
            };
            live.send(Outgoing::Join(req));
        }
        Incoming::Snapshot(sn) => on_snapshot(s, live, sn, rebuild_needed),
        Incoming::Op(l) => {
            take_logged(live, &l);
            *rebuild_needed = true;
        }
        Incoming::Ack { seq, rev, ops, dropped, overwrote } => {
            let ours = live.pending.iter().position(|p| p.seq == seq).map(|i| live.pending.remove(i));
            let mine = ours.as_ref().map(|p| p.ops.as_slice()).unwrap_or_default();
            let read = from_wire(&ops, mine, &live.confirmed);
            let hint: Vec<String> = live.confirmed.iter().map(|(i, _)| i.clone()).collect();
            for op in &read {
                apply(&mut live.confirmed, op, &hint);
            }
            live.rev = live.rev.max(rev);
            *rebuild_needed = true;
            if !dropped.is_empty() {
                live.note("Another author deleted a paragraph you changed: your change to it was dropped");
            }
            if !overwrote.is_empty() {
                live.note(format!("Your edit replaced a simultaneous edit by {} in the same paragraph", overwrote.join(", ")));
            }
        }
        Incoming::Refused { seq, code, name, message } => {
            if let Some(i) = live.pending.iter().position(|p| p.seq == seq) {
                live.pending.remove(i);
            }
            *rebuild_needed = true;
            match (code.as_str(), name) {
                ("blocked", Some(who)) => live.note(format!("{who} has blocked this part of the document: your change there was undone")),
                _ => live.note(format!("The server refused a change, which was undone: {message}")),
            }
        }
        Incoming::Lock(info) => {
            match live.locks.iter_mut().find(|l| l.lock == info.lock) {
                Some(l) => *l = info,
                None => live.locks.push(info),
            }
            live.stamp += 1;
        }
        Incoming::Unlock { lock, .. } => {
            live.locks.retain(|l| l.lock != lock);
            live.stamp += 1;
        }
        Incoming::LockDenied { name, reason, .. } => match name {
            Some(who) => live.note(format!("{who} has blocked part of the selection")),
            None => live.note(format!("The server didn't block the selection: {reason}")),
        },
        Incoming::People(people) => {
            live.people = people;
            live.stamp += 1;
        }
        Incoming::Overwritten { by, .. } => {
            live.note(format!("{by} changed a paragraph you were editing at the same time: their later edit replaced yours"));
        }
        Incoming::Fatal { code: _, message } => {
            live.note(format!("The co-authoring server ended the session: {message}"));
            live.phase = Phase::Failed(message);
            live.link().close();
            live.people.clear();
            live.stamp += 1;
        }
        Incoming::Disconnected { reason, retrying } => {
            if matches!(live.phase, Phase::Live | Phase::Joining) {
                live.note(if retrying {
                    format!("Lost the connection to the co-authoring server ({reason}): trying again")
                } else {
                    format!("Disconnected: {reason}")
                });
            }
            if !matches!(live.phase, Phase::Failed(_)) {
                live.phase = if retrying { Phase::Retrying(reason) } else { Phase::Failed(reason) };
            }
            live.people.clear();
            live.presence_sent = None;
            live.stamp += 1;
        }
    }
}

/// The block the caret is in, for presence.
fn caret_block(s: &Session, live: &Live) -> Option<String> {
    let f = &s.sel.focus;
    if f.story != StoryRef::Body {
        return None;
    }
    f.path.0.first().and_then(|i| live.ids.get(*i as usize)).cloned()
}

fn pump_live(s: &mut Session, live: &mut Live) -> bool {
    capture(s, live);
    let events = live.link().poll();
    let rev = s.rev();
    let mut rebuild_needed = false;
    for ev in events {
        handle(s, live, ev, &mut rebuild_needed);
    }
    if rebuild_needed {
        rebuild(s, live);
    }
    if live.phase == Phase::Live {
        let at = caret_block(s, live);
        if live.presence_sent.as_ref() != Some(&at) {
            live.send(Outgoing::Presence { para: at.clone() });
            live.presence_sent = Some(at);
        }
    }
    s.rev() != rev
}

/// Before a top-level command: what arrived. After it: what it changed.
pub(crate) fn before_command(s: &mut Session) -> bool {
    let top = s.coauthor.as_ref().is_some_and(|l| !l.busy);
    if !top {
        return false;
    }
    if bound(s) && s.coauthor.as_ref().is_some_and(|l| !l.front_end) {
        with_live(s, pump_live);
    }
    if let Some(l) = s.coauthor.as_mut() {
        l.busy = true;
    }
    true
}

pub(crate) fn after_command(s: &mut Session, top: bool, ok: bool) {
    if !top {
        return;
    }
    let is_bound = bound(s);
    with_live(s, |s, live| {
        live.busy = false;
        if ok && is_bound {
            capture(s, live);
        }
    });
}

/// The refusal for a command that changed blocks another author locked on the server.
pub(crate) fn refused(s: &Session, id: &str) -> Option<CmdError> {
    let live = s.coauthor.as_ref().filter(|_| bound(s))?;
    if live.locks.is_empty() {
        return None;
    }
    let me = live.me().to_string();
    let (ops, _) = diff(&live.shadow, &live.ids, &s.doc.body, String::new);
    let foreign = live.locks.iter().filter(|l| l.holder != me);
    for lock in foreign {
        let inside = |p: &str| lock.paras.iter().any(|x| x == p);
        let hit = ops.iter().any(|op| match op {
            Local::Replace { id, .. } | Local::Delete { id } => inside(id),
            Local::Insert { after: Some(a), .. } => inside(a) && lock.paras.last().map(String::as_str) != Some(a.as_str()),
            Local::Insert { after: None, .. } => false,
        });
        if hit {
            return Some(crate::cmd::block_authors::refusal(id, &lock.name));
        }
    }
    None
}

/// The server's locks as Block Authors blocks, for the margin and `review.blocks`.
pub fn net_blocks(s: &Session) -> Vec<AuthorBlock> {
    let Some(live) = s.coauthor.as_ref().filter(|_| bound(s)) else { return Vec::new() };
    let at: HashMap<&str, usize> = live.ids.iter().enumerate().map(|(i, id)| (id.as_str(), i)).collect();
    let me = live.me();
    live.locks
        .iter()
        .enumerate()
        .filter_map(|(n, l)| {
            let idx: Vec<usize> = l.paras.iter().filter_map(|p| at.get(p.as_str()).copied()).collect();
            let (first, last) = (idx.iter().min()?, idx.iter().max()?);
            Some(AuthorBlock {
                id: 0x8000_0000u32.saturating_add(u32::try_from(n).unwrap_or(0)),
                author: l.name.clone(),
                mine: l.holder == me,
                story: StoryRef::Body,
                first: Path::top(*first),
                last: Path::top(*last),
            })
        })
        .collect()
}

/// Block Authors while co-authoring: the server grants the lock. `None` when not co-authoring.
pub(crate) fn block_request(s: &mut Session, on: Option<bool>) -> Option<CmdResult> {
    if !bound(s) {
        return None;
    }
    let live = s.coauthor.as_ref()?;
    if live.phase != Phase::Live {
        return Some(Err(CmdError::Disabled("not connected to the co-authoring server: blocks go through the server while you co-author".into())));
    }
    let (a, b) = s.sel.ordered();
    if a.story != StoryRef::Body || b.story != StoryRef::Body {
        return Some(Err(CmdError::Disabled("while co-authoring, Block Authors blocks paragraphs of the body only".into())));
    }
    let (i, j) = (a.path.0.first().copied().unwrap_or(0) as usize, b.path.0.first().copied().unwrap_or(0) as usize);
    let (Some(first), Some(last)) = (live.ids.get(i.min(j)).cloned(), live.ids.get(i.max(j)).cloned()) else {
        return Some(Err(CmdError::Params("select the paragraphs to block".into())));
    };
    let range: Vec<&String> = live.ids.get(i.min(j)..=i.max(j)).into_iter().flatten().collect();
    let me = live.me().to_string();
    let touching: Vec<&LockInfo> = live.locks.iter().filter(|l| l.paras.iter().any(|p| range.contains(&p))).collect();
    let covered = range.iter().all(|p| touching.iter().any(|l| l.holder == me && l.paras.contains(p)));
    let on = on.unwrap_or(!covered);
    if on && let Some(theirs) = touching.iter().find(|l| l.holder != me) {
        return Some(Err(CmdError::Disabled(format!("{} has blocked part of the selection", theirs.name))));
    }
    let mine: Vec<String> = touching.iter().filter(|l| l.holder == me).map(|l| l.lock.clone()).collect();
    let live = s.coauthor.as_mut()?;
    if on {
        live.next_seq += 1;
        live.send(Outgoing::Lock { seq: live.next_seq, first, last });
    } else {
        for lock in mine {
            live.next_seq += 1;
            live.send(Outgoing::Unlock { seq: live.next_seq, lock });
        }
    }
    Some(Ok(json!({"blocked": on, "pending": true, "message": "asked the server", "blocks": blocks_json(s)})))
}

/// Unblock All while co-authoring: releases this author's locks on the server.
pub(crate) fn unblock_all_request(s: &mut Session) -> Option<CmdResult> {
    if !bound(s) {
        return None;
    }
    let live = s.coauthor.as_mut()?;
    if live.phase != Phase::Live {
        return Some(Err(CmdError::Disabled("not connected to the co-authoring server".into())));
    }
    let me = live.me().to_string();
    let n = live.locks.iter().filter(|l| l.holder == me).count();
    if n == 0 {
        return Some(Err(CmdError::Failed(
            "you have blocked nothing in this document (only the holder can unblock a block while co-authoring)".into(),
        )));
    }
    live.next_seq += 1;
    live.send(Outgoing::UnlockAll { seq: live.next_seq });
    Some(Ok(json!({"removed": n, "pending": true, "blocks": []})))
}

fn blocks_json(s: &Session) -> Vec<Value> {
    net_blocks(s).iter().map(|b| json!({"author": b.author, "mine": b.mine, "first": b.first.0, "last": b.last.0})).collect()
}

/// `share.coauthorConnect`.
pub(crate) fn connect(s: &mut Session, url: &str, token: &str, document: &str) -> CmdResult {
    let Some(connector) = super::connector() else { return Err(CmdError::Disabled(super::unavailable())) };
    super::check_url(url).map_err(CmdError::Params)?;
    super::check_document(document).map_err(CmdError::Params)?;
    if token.is_empty() || token.len() > 4096 {
        return Err(CmdError::Params("`token` is required: the server's shared secret or your token".into()));
    }
    disconnect(s);
    let link = connector.connect(url.trim()).map_err(CmdError::Failed)?;
    let client = link.client();
    let ids: Vec<String> = (1..=s.doc.body.len()).map(|n| format!("{client}.{n}")).collect();
    let name = if s.author.trim().is_empty() { "Anonymous".to_string() } else { s.author.trim().to_string() };
    s.coauthor = Some(Box::new(Live {
        link: Mutex::new(link),
        client,
        url: url.trim().to_string(),
        document: document.to_string(),
        token: zeroize::Zeroizing::new(token.to_string()),
        name,
        doc_id: s.document_id(),
        phase: Phase::Connecting,
        joined_once: false,
        rev: 0,
        confirmed: Vec::new(),
        pending: Vec::new(),
        next_id: ids.len() as u64,
        ids,
        shadow: s.doc.body.clone(),
        next_seq: 0,
        locks: Vec::new(),
        people: Vec::new(),
        you: None,
        notices: Vec::new(),
        serial: 0,
        presence_sent: None,
        stamp: 1,
        busy: false,
        front_end: false,
    }));
    Ok(status(s))
}

/// `share.coauthorDisconnect`. The server keeps this author's blocks until their lease ends.
pub(crate) fn disconnect(s: &mut Session) -> bool {
    match s.coauthor.take() {
        Some(live) => {
            live.link().close();
            true
        }
        None => false,
    }
}

/// `share.coauthorStatus`.
pub(crate) fn status(s: &Session) -> Value {
    let available = super::connector().is_some();
    let Some(live) = s.coauthor.as_ref() else {
        let mut v = json!({"available": available, "state": "off"});
        if !available {
            v["why"] = json!(super::unavailable());
        }
        return v;
    };
    let (state, error) = match &live.phase {
        Phase::Connecting => ("connecting", None),
        Phase::Joining => ("joining", None),
        Phase::Live => ("connected", None),
        Phase::Retrying(e) => ("retrying", Some(e.clone())),
        Phase::Failed(e) => ("failed", Some(e.clone())),
    };
    let me = live.you.as_ref().map(|y| y.conn.clone()).unwrap_or_default();
    let me_user = live.me();
    json!({
        "available": available,
        "state": state,
        "error": error,
        "url": live.url,
        "document": live.document,
        "active": bound(s),
        "rev": live.rev,
        "unconfirmed": live.pending.len(),
        "people": live.people.iter().map(|p| json!({"name": p.name, "you": p.conn == me})).collect::<Vec<_>>(),
        "locks": live.locks.iter().map(|l| json!({"name": l.name, "mine": l.holder == me_user, "paragraphs": l.paras.len()})).collect::<Vec<_>>(),
        "notices": live.notices.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>(),
    })
}

impl Session {
    /// Applies what the co-authoring server sent. A front end calls it once a frame (commands then
    /// stop pumping themselves, so a remote change never lands between a frame's hit test and the
    /// command it runs); headless hosts leave it to the commands. Returns whether the document
    /// changed.
    pub fn coauthor_pump(&mut self) -> bool {
        if !bound(self) {
            return false;
        }
        with_live(self, |s, live| {
            live.front_end = true;
            pump_live(s, live)
        })
        .unwrap_or(false)
    }

    /// Whether a co-authoring session exists (connected or not).
    pub fn coauthor_on(&self) -> bool {
        self.coauthor.is_some()
    }

    /// The co-authoring state, as `share.coauthorStatus` returns it.
    pub fn coauthor_status(&self) -> Value {
        status(self)
    }

    /// Changes whenever the server's locks or the people in the room change.
    pub fn coauthor_stamp(&self) -> u64 {
        self.coauthor.as_ref().map_or(0, |l| l.stamp)
    }

    /// Notices newer than `serial`, with their serials.
    pub fn coauthor_notices_since(&self, serial: u64) -> Vec<(u64, String)> {
        self.coauthor.as_ref().map(|l| l.notices.iter().filter(|(n, _)| *n > serial).cloned().collect()).unwrap_or_default()
    }

    /// The stable ids of the body's blocks while co-authoring (tests, diagnostics).
    pub fn coauthor_block_ids(&self) -> Vec<String> {
        self.coauthor.as_ref().map(|l| l.ids.clone()).unwrap_or_default()
    }
}
