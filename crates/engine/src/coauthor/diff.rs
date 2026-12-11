//! Body blocks by id: the local edit as operations ([`diff`]), and operations applied to a list
//! of blocks ([`apply`]) with the same rules the server uses, so a client that replays its own
//! unacknowledged operations on the server's state gets what the server will get.

use std::sync::Arc;

use wordcraft_doc::Block;

/// A [`super::ParaOp`] with its block already read.
#[derive(Clone, Debug)]
pub(crate) enum Local {
    Insert { id: String, after: Option<String>, block: Arc<Block> },
    Delete { id: String },
    Replace { id: String, block: Arc<Block> },
}

impl Local {
    pub(crate) fn id(&self) -> &str {
        match self {
            Local::Insert { id, .. } | Local::Delete { id } | Local::Replace { id, .. } => id,
        }
    }
}

/// Body blocks with their ids.
pub(crate) type Listed = Vec<(String, Arc<Block>)>;

fn same(a: &Arc<Block>, b: &Arc<Block>) -> bool {
    Arc::ptr_eq(a, b) || **a == **b
}

/// The operations that turn `old` (with `old_ids`) into `new`, and `new`'s ids. Blocks kept at
/// both ends keep their ids; in the changed middle, blocks pair up in order as replacements and
/// the rest are inserted (new ids from `mint`) or deleted. A paragraph split by Enter keeps its id
/// on the first half; a merge keeps the first paragraph's id.
pub(crate) fn diff(old: &[Arc<Block>], old_ids: &[String], new: &[Arc<Block>], mut mint: impl FnMut() -> String) -> (Vec<Local>, Vec<String>) {
    let shortest = old.len().min(new.len()).min(old_ids.len());
    let mut p = 0;
    while p < shortest && old.get(p).zip(new.get(p)).is_some_and(|(a, b)| same(a, b)) {
        p += 1;
    }
    let mut q = 0;
    while q < shortest - p && old.get(old.len() - 1 - q).zip(new.get(new.len() - 1 - q)).is_some_and(|(a, b)| same(a, b)) {
        q += 1;
    }
    let (m, n) = (old.len().min(old_ids.len()) - p - q, new.len() - p - q);
    let mut ops = Vec::new();
    let mut ids: Vec<String> = old_ids.get(..p).map(<[String]>::to_vec).unwrap_or_default();
    for k in 0..m.min(n) {
        let (Some(id), Some(a), Some(b)) = (old_ids.get(p + k), old.get(p + k), new.get(p + k)) else { continue };
        if !same(a, b) {
            ops.push(Local::Replace { id: id.clone(), block: b.clone() });
        }
        ids.push(id.clone());
    }
    for k in m.min(n)..n {
        let Some(b) = new.get(p + k) else { continue };
        let id = mint();
        ops.push(Local::Insert { id: id.clone(), after: ids.last().cloned(), block: b.clone() });
        ids.push(id);
    }
    for k in n..m {
        if let Some(id) = old_ids.get(p + k) {
            ops.push(Local::Delete { id: id.clone() });
        }
    }
    ids.extend(old_ids.get(old_ids.len().min(old.len()) - q..old_ids.len().min(old.len())).into_iter().flatten().cloned());
    (ops, ids)
}

/// Applies `op` to `list`; `hint` is an earlier order of ids, used to place an insert whose
/// `after` is gone (after the nearest block before it that is still there). Returns whether it
/// changed anything: an insert of an id already there, or a delete or replace of an id that is
/// gone, does nothing.
pub(crate) fn apply(list: &mut Listed, op: &Local, hint: &[String]) -> bool {
    let at = |list: &Listed, id: &str| list.iter().position(|(i, _)| i == id);
    match op {
        Local::Insert { id, after, block } => {
            if at(list, id).is_some() {
                return false;
            }
            let index = match after {
                None => 0,
                Some(a) => match at(list, a) {
                    Some(i) => i + 1,
                    None => {
                        // The nearest block before `after` in the hint that is still here.
                        let from = hint.iter().position(|h| h == a).unwrap_or(0);
                        hint.get(..from).into_iter().flatten().rev().find_map(|h| at(list, h)).map_or(0, |i| i + 1)
                    }
                },
            };
            list.insert(index.min(list.len()), (id.clone(), block.clone()));
            true
        }
        Local::Delete { id } => match at(list, id) {
            Some(i) => {
                list.remove(i);
                true
            }
            None => false,
        },
        Local::Replace { id, block } => match at(list, id) {
            Some(i) => {
                if let Some(slot) = list.get_mut(i) {
                    slot.1 = block.clone();
                }
                true
            }
            None => false,
        },
    }
}
