//! One document room: the only place its operations are put in order and its locks decided.
//! The room is behind a mutex; every message from a member is handled whole under it, and what it
//! sends out is queued to the members' writers in the same order.

use std::collections::HashMap;
use std::sync::mpsc::SyncSender;
use std::time::{Duration, Instant};

use serde_json::Value;
use wordcraft_coauthor::protocol::{LockMsg, LoggedOp, MAX_OPS, Para, ParaOp, PersonMsg, Seed, ServerMsg, valid_id};

use crate::store::{Saved, Store};

/// What a connection's writer sends.
#[derive(Debug)]
pub enum Out {
    Text(String),
    /// The answer to a heartbeat.
    Pong,
    Close(u16, String),
}

/// How far a chain of deleted blocks is followed to place an insert.
const MAX_GONE_STEPS: usize = 10_000;
/// Most deleted blocks remembered for placing inserts.
const MAX_GONE: usize = 200_000;

pub struct Member {
    pub conn: String,
    pub user: String,
    pub name: String,
    pub client: String,
    pub para: Option<String>,
    pub tx: SyncSender<Out>,
    /// The socket, to cut a connection whose queue is full (a client too slow to keep up would
    /// otherwise silently miss operations).
    pub sock: Option<std::net::TcpStream>,
}

impl Member {
    fn push(&self, out: Out) {
        if let Err(std::sync::mpsc::TrySendError::Full(_)) = self.tx.try_send(out)
            && let Some(s) = &self.sock
        {
            log::warn!("{}: too far behind, disconnected", self.conn);
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }
}

#[derive(Clone, Debug)]
pub struct Lock {
    pub lock: String,
    pub holder: String,
    pub name: String,
    pub paras: Vec<String>,
    pub lease_until: Instant,
}

impl Lock {
    fn msg(&self) -> LockMsg {
        LockMsg { lock: self.lock.clone(), holder: self.holder.clone(), name: self.name.clone(), paras: self.paras.clone() }
    }
}

/// Room settings.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub lease: Duration,
    pub snapshot_every: usize,
    pub max_locks: usize,
}

pub struct Room {
    pub id: String,
    pub rev: u64,
    doc: Option<Value>,
    paras: Vec<(String, Value)>,
    /// Deleted block → the block before it when it went, to place inserts after it.
    gone: HashMap<String, Option<String>>,
    /// The last revision that changed each block, and who made it.
    touched: HashMap<String, (u64, String, String)>,
    /// The operations since the last snapshot was saved, which reconnecting clients are sent.
    log: Vec<LoggedOp>,
    log_start: u64,
    /// Each client's last operation: its seq and the revision it got.
    seen: HashMap<String, (u64, u64)>,
    pub members: Vec<Member>,
    pub locks: Vec<Lock>,
    next_lock: u64,
    store: Option<Store>,
    limits: Limits,
}

fn json(msg: &ServerMsg) -> String {
    serde_json::to_string(msg).unwrap_or_default()
}

fn valid_block(v: &Value) -> bool {
    serde_json::from_value::<wordcraft_doc::Block>(v.clone()).is_ok()
}

impl Room {
    /// The room `id`, from its saved snapshot and log when there are any.
    pub fn open(id: &str, store: Option<Store>, limits: Limits) -> Room {
        let mut room = Room {
            id: id.to_string(),
            rev: 0,
            doc: None,
            paras: Vec::new(),
            gone: HashMap::new(),
            touched: HashMap::new(),
            log: Vec::new(),
            log_start: 0,
            seen: HashMap::new(),
            members: Vec::new(),
            locks: Vec::new(),
            next_lock: 0,
            store,
            limits,
        };
        if let Some((saved, ops)) = room.store.as_ref().and_then(|s| s.load().ok()) {
            room.rev = saved.rev;
            room.log_start = saved.rev;
            room.doc = saved.doc;
            room.paras = saved.paras.into_iter().map(|p| (p.id, p.block)).collect();
            room.gone = saved.gone;
            room.seen = saved.seen;
            for l in ops {
                if l.rev <= room.rev {
                    continue;
                }
                for op in &l.ops {
                    room.apply(op);
                }
                room.rev = l.rev;
                room.seen.insert(l.client.clone(), (l.seq, l.rev));
                room.log.push(l);
            }
        }
        room
    }

    fn is_empty(&self) -> bool {
        self.rev == 0 && self.paras.is_empty() && self.doc.is_none()
    }

    fn at(&self, id: &str) -> Option<usize> {
        self.paras.iter().position(|(i, _)| i == id)
    }

    fn send_to(&self, conn: &str, msg: &ServerMsg) {
        if let Some(m) = self.members.iter().find(|m| m.conn == conn) {
            m.push(Out::Text(json(msg)));
        }
    }

    fn broadcast(&self, msg: &ServerMsg, except: Option<&str>) {
        let text = json(msg);
        for m in self.members.iter().filter(|m| Some(m.conn.as_str()) != except) {
            m.push(Out::Text(text.clone()));
        }
    }

    fn people(&self) -> Vec<PersonMsg> {
        self.members.iter().map(|m| PersonMsg { conn: m.conn.clone(), user: m.user.clone(), name: m.name.clone(), para: m.para.clone() }).collect()
    }

    fn broadcast_people(&self) {
        self.broadcast(&ServerMsg::People { people: self.people() }, None);
    }

    fn member(&self, conn: &str) -> Option<&Member> {
        self.members.iter().find(|m| m.conn == conn)
    }

    fn save_snapshot(&mut self) {
        let Some(store) = &self.store else { return };
        let saved = Saved {
            rev: self.rev,
            doc: self.doc.clone(),
            paras: self.paras.iter().map(|(id, block)| Para { id: id.clone(), block: block.clone() }).collect(),
            gone: self.gone.clone(),
            seen: self.seen.clone(),
        };
        match store.save_snapshot(&saved) {
            Ok(()) => {
                self.log.clear();
                self.log_start = self.rev;
            }
            Err(e) => log::error!("room {}: snapshot not saved: {e}", self.id),
        }
    }

    /// A new member. Returns the snapshot it is sent, which goes out before anything else.
    pub fn join(&mut self, member: Member, have_rev: Option<u64>, seed: Option<Seed>) -> Result<(), (String, String)> {
        let mut seeded = false;
        if self.is_empty()
            && let Some(seed) = seed
        {
            if seed.paras.len() > MAX_OPS * 100 || !seed.paras.iter().all(|p| valid_id(&p.id) && valid_block(&p.block)) {
                return Err(("invalid".into(), "the document offered isn't one WordCraft can read".into()));
            }
            self.doc = Some(seed.doc);
            self.paras = seed.paras.into_iter().map(|p| (p.id, p.block)).collect();
            seeded = true;
            self.save_snapshot();
        }
        let you = PersonMsg { conn: member.conn.clone(), user: member.user.clone(), name: member.name.clone(), para: None };
        // A client the room knows coming back from a revision it still has the log from gets what it missed.
        let resume = have_rev.filter(|h| !seeded && *h >= self.log_start && *h <= self.rev && self.seen.contains_key(&member.client));
        let (paras, doc, ops, rev) = match resume {
            Some(h) => (None, None, self.log.iter().filter(|l| l.rev > h).cloned().collect(), h),
            None => (
                Some(self.paras.iter().map(|(id, block)| Para { id: id.clone(), block: block.clone() }).collect()),
                self.doc.clone(),
                Vec::new(),
                self.rev,
            ),
        };
        self.members.retain(|m| m.conn != member.conn);
        self.members.push(member);
        let msg = ServerMsg::Snapshot {
            rev,
            doc,
            paras,
            ops,
            locks: self.locks.iter().map(Lock::msg).collect(),
            people: self.people(),
            you: you.clone(),
            seeded,
            lease_secs: self.limits.lease.as_secs().max(1),
        };
        self.send_to(&you.conn, &msg);
        self.broadcast_people();
        Ok(())
    }

    /// The member left. Its locks stay until their lease runs out, so a quick reconnect keeps them.
    pub fn leave(&mut self, conn: &str) {
        self.members.retain(|m| m.conn != conn);
        self.broadcast_people();
    }

    /// Where an insert after `after` goes: after `after`, or after the block before it when it went.
    fn resolve(&self, after: &Option<String>) -> Option<String> {
        let mut at = after.clone();
        for _ in 0..MAX_GONE_STEPS {
            match &at {
                None => return None,
                Some(a) if self.at(a).is_some() => return at,
                Some(a) => at = self.gone.get(a).cloned().flatten(),
            }
        }
        None
    }

    /// Applies one operation; returns the form applied (an insert's place resolved), or `None`
    /// when it does nothing (an insert of an id already here, a change to a block that is gone).
    fn apply(&mut self, op: &ParaOp) -> Option<ParaOp> {
        match op {
            ParaOp::Insert { id, after, block } => {
                if self.at(id).is_some() {
                    return None;
                }
                let after = self.resolve(after);
                let index = after.as_deref().and_then(|a| self.at(a)).map_or(0, |i| i + 1);
                self.paras.insert(index, (id.clone(), block.clone()));
                self.gone.remove(id);
                Some(ParaOp::Insert { id: id.clone(), after, block: block.clone() })
            }
            ParaOp::Delete { id } => {
                let i = self.at(id)?;
                self.paras.remove(i);
                let before = i.checked_sub(1).and_then(|b| self.paras.get(b)).map(|(p, _)| p.clone());
                if self.gone.len() < MAX_GONE {
                    self.gone.insert(id.clone(), before);
                }
                Some(op.clone())
            }
            ParaOp::Replace { id, block } => {
                let i = self.at(id)?;
                if let Some(slot) = self.paras.get_mut(i) {
                    slot.1 = block.clone();
                }
                Some(op.clone())
            }
        }
    }

    /// Another user's lock that `op` would change, if any.
    fn blocked_by(&self, user: &str, op: &ParaOp) -> Option<&Lock> {
        self.locks.iter().filter(|l| l.holder != user).find(|l| {
            let inside = |p: &str| l.paras.iter().any(|x| x == p);
            match op {
                ParaOp::Replace { id, .. } | ParaOp::Delete { id } => inside(id),
                ParaOp::Insert { after: Some(a), .. } => {
                    let a = self.resolve(&Some(a.clone())).unwrap_or_default();
                    inside(&a) && l.paras.last() != Some(&a)
                }
                ParaOp::Insert { after: None, .. } => false,
            }
        })
    }

    fn refuse(&self, conn: &str, seq: u64, code: &str, name: Option<String>, message: &str) {
        self.send_to(conn, &ServerMsg::Refused { seq, code: code.into(), name, message: message.into() });
    }

    /// A member's operations.
    pub fn op(&mut self, conn: &str, seq: u64, base: u64, ops: Vec<ParaOp>) {
        let Some(m) = self.member(conn) else { return };
        let (user, name, client) = (m.user.clone(), m.name.clone(), m.client.clone());
        if let Some((last, rev)) = self.seen.get(&client).copied()
            && seq <= last
        {
            // Sent again after a reconnect: already applied.
            self.send_to(conn, &ServerMsg::Ack { seq, rev, ops: Vec::new(), dropped: Vec::new(), overwrote: Vec::new() });
            return;
        }
        if ops.len() > MAX_OPS {
            return self.refuse(conn, seq, "tooLarge", None, "too many operations in one message");
        }
        let well_formed = ops.iter().all(|op| {
            valid_id(op.id())
                && match op {
                    ParaOp::Insert { after, block, .. } => after.as_deref().is_none_or(valid_id) && valid_block(block),
                    ParaOp::Replace { block, .. } => valid_block(block),
                    ParaOp::Delete { .. } => true,
                }
        });
        if !well_formed {
            return self.refuse(conn, seq, "invalid", None, "an operation isn't one WordCraft can read");
        }
        if let Some(lock) = ops.iter().find_map(|op| self.blocked_by(&user, op)) {
            let who = lock.name.clone();
            return self.refuse(conn, seq, "blocked", Some(who.clone()), &format!("{who} has blocked this part of the document"));
        }
        let rev = self.rev + 1;
        let (mut applied, mut dropped, mut overwrote) = (Vec::new(), Vec::new(), Vec::new());
        let mut losers: Vec<(String, String)> = Vec::new();
        let mut lock_changes = Vec::new();
        for op in &ops {
            // A later edit of a block someone else changed after this client last heard wins; the other is told.
            if let Some((r, other, other_name)) = self.touched.get(op.id())
                && *r > base
                && *other != user
                && matches!(op, ParaOp::Replace { .. } | ParaOp::Delete { .. })
            {
                losers.push((other.clone(), op.id().to_string()));
                if !overwrote.contains(other_name) {
                    overwrote.push(other_name.clone());
                }
            }
            match self.apply(op) {
                Some(done) => {
                    if let ParaOp::Insert { id, after: Some(a), .. } = &done {
                        // The holder's new paragraph inside its own block joins the block.
                        for l in self.locks.iter_mut().filter(|l| l.holder == user) {
                            if let Some(i) = l.paras.iter().position(|p| p == a)
                                && i + 1 < l.paras.len()
                            {
                                l.paras.insert(i + 1, id.clone());
                                lock_changes.push(l.lock.clone());
                            }
                        }
                    }
                    if let ParaOp::Delete { id } = &done {
                        for l in self.locks.iter_mut().filter(|l| l.paras.contains(id)) {
                            l.paras.retain(|p| p != id);
                            lock_changes.push(l.lock.clone());
                        }
                    }
                    self.touched.insert(op.id().to_string(), (rev, user.clone(), name.clone()));
                    applied.push(done);
                }
                None if !matches!(op, ParaOp::Insert { .. }) => dropped.push(op.id().to_string()),
                None => {}
            }
        }
        let rev = if applied.is_empty() { self.rev } else { rev };
        self.seen.insert(client.clone(), (seq, rev));
        if !applied.is_empty() {
            self.rev = rev;
            let logged = LoggedOp { rev, author: user.clone(), name: name.clone(), client, seq, ops: applied.clone() };
            if let Some(store) = &self.store
                && let Err(e) = store.append(&logged)
            {
                log::error!("room {}: operation {rev} not saved: {e}", self.id);
            }
            self.log.push(logged.clone());
            self.broadcast(&ServerMsg::Op(logged), Some(conn));
        }
        self.send_to(conn, &ServerMsg::Ack { seq, rev, ops: applied, dropped, overwrote });
        for (loser, para) in losers {
            for m in self.members.iter().filter(|m| m.user == loser) {
                m.push(Out::Text(json(&ServerMsg::Overwritten { by: name.clone(), para: para.clone() })));
            }
        }
        lock_changes.dedup();
        for id in lock_changes {
            self.lock_changed(&id);
        }
        if self.log.len() >= self.limits.snapshot_every.max(1) {
            self.save_snapshot();
        }
    }

    fn lock_changed(&mut self, id: &str) {
        let Some(i) = self.locks.iter().position(|l| l.lock == id) else { return };
        if self.locks.get(i).is_some_and(|l| l.paras.is_empty()) {
            self.locks.remove(i);
            self.broadcast(&ServerMsg::Unlock { lock: id.into(), reason: "empty".into() }, None);
        } else if let Some(l) = self.locks.get(i) {
            self.broadcast(&ServerMsg::Lock(l.msg()), None);
        }
    }

    /// Block Authors: a lock over the blocks from `first` to `last`.
    pub fn lock(&mut self, conn: &str, seq: u64, first: &str, last: &str, now: Instant) {
        let Some(m) = self.member(conn) else { return };
        let (user, name) = (m.user.clone(), m.name.clone());
        let deny = |room: &Room, reason: &str, name: Option<String>| room.send_to(conn, &ServerMsg::LockDenied { seq, reason: reason.into(), name });
        let (Some(a), Some(b)) = (self.at(first), self.at(last)) else { return deny(self, "invalid", None) };
        let range: Vec<String> = self.paras.get(a.min(b)..=a.max(b)).into_iter().flatten().map(|(i, _)| i.clone()).collect();
        let touching = |l: &Lock| l.paras.iter().any(|p| range.contains(p));
        if let Some(theirs) = self.locks.iter().find(|l| l.holder != user && touching(l)) {
            return deny(self, "overlaps", Some(theirs.name.clone()));
        }
        let merged: Vec<Lock> = self.locks.iter().filter(|l| l.holder == user && touching(l)).cloned().collect();
        if self.locks.iter().filter(|l| l.holder == user).count() - merged.len() >= self.limits.max_locks {
            return deny(self, "tooMany", None);
        }
        // The blocks of the new lock and of this user's locks it touches, in document order.
        let mut paras: Vec<String> = range.clone();
        for l in &merged {
            paras.extend(l.paras.iter().cloned());
        }
        let order: HashMap<&str, usize> = self.paras.iter().enumerate().map(|(i, (id, _))| (id.as_str(), i)).collect();
        paras.sort_by_key(|p| order.get(p.as_str()).copied().unwrap_or(usize::MAX));
        paras.dedup();
        for l in &merged {
            self.locks.retain(|x| x.lock != l.lock);
            self.broadcast(&ServerMsg::Unlock { lock: l.lock.clone(), reason: "merged".into() }, None);
        }
        self.next_lock += 1;
        let lock = Lock { lock: format!("l{}", self.next_lock), holder: user, name, paras, lease_until: now + self.limits.lease };
        self.broadcast(&ServerMsg::Lock(lock.msg()), None);
        self.locks.push(lock);
    }

    /// Releases one of the member's own locks.
    pub fn unlock(&mut self, conn: &str, lock: &str) {
        let Some(user) = self.member(conn).map(|m| m.user.clone()) else { return };
        let before = self.locks.len();
        self.locks.retain(|l| !(l.lock == lock && l.holder == user));
        if self.locks.len() != before {
            self.broadcast(&ServerMsg::Unlock { lock: lock.into(), reason: "released".into() }, None);
        }
    }

    pub fn unlock_all(&mut self, conn: &str) {
        let Some(user) = self.member(conn).map(|m| m.user.clone()) else { return };
        let (mine, rest): (Vec<Lock>, Vec<Lock>) = std::mem::take(&mut self.locks).into_iter().partition(|l| l.holder == user);
        self.locks = rest;
        for l in mine {
            self.broadcast(&ServerMsg::Unlock { lock: l.lock, reason: "released".into() }, None);
        }
    }

    pub fn presence(&mut self, conn: &str, para: Option<String>) {
        let para = para.filter(|p| valid_id(p));
        if let Some(m) = self.members.iter_mut().find(|m| m.conn == conn)
            && m.para != para
        {
            m.para = para;
            self.broadcast_people();
        }
    }

    /// The member is alive: its user's locks' leases move on.
    pub fn heartbeat(&mut self, conn: &str, now: Instant) {
        let Some(m) = self.member(conn) else { return };
        let user = m.user.clone();
        m.push(Out::Pong);
        let until = now + self.limits.lease;
        for l in self.locks.iter_mut().filter(|l| l.holder == user) {
            l.lease_until = l.lease_until.max(until);
        }
    }

    /// Releases the locks whose lease ran out.
    pub fn sweep(&mut self, now: Instant) {
        let (expired, kept): (Vec<Lock>, Vec<Lock>) = std::mem::take(&mut self.locks).into_iter().partition(|l| l.lease_until <= now);
        self.locks = kept;
        for l in expired {
            let reason = if self.members.iter().any(|m| m.user == l.holder) { "expired" } else { "holderLeft" };
            log::info!("room {}: lock {} released ({reason})", self.id, l.lock);
            self.broadcast(&ServerMsg::Unlock { lock: l.lock, reason: reason.into() }, None);
        }
    }

    /// The blocks' ids in order (tests).
    pub fn para_ids(&self) -> Vec<String> {
        self.paras.iter().map(|(i, _)| i.clone()).collect()
    }

    /// The blocks in order (tests).
    pub fn blocks(&self) -> Vec<Value> {
        self.paras.iter().map(|(_, b)| b.clone()).collect()
    }
}
