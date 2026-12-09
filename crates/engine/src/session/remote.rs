//! Changes that come from co-authors (`crate::coauthor`): applied outside the undo history.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use wordcraft_doc::{Block, Blocks, Document, StoryRef};

use super::{Selection, Session};

/// Applies the change from `old` to `new` (both body blocks by id) to `body`, an undo step's copy
/// of the body, wherever that copy still holds the blocks the change is about.
fn patch(body: &mut Blocks, old: &[(String, Arc<Block>)], new: &[(String, Arc<Block>)]) {
    let new_at: HashMap<&str, &Arc<Block>> = new.iter().map(|(i, b)| (i.as_str(), b)).collect();
    let old_ids: HashSet<&str> = old.iter().map(|(i, _)| i.as_str()).collect();
    for (id, a) in old {
        match new_at.get(id.as_str()) {
            Some(b) if !Arc::ptr_eq(a, b) => {
                for slot in body.iter_mut().filter(|x| Arc::ptr_eq(x, a)) {
                    *slot = (*b).clone();
                }
            }
            Some(_) => {}
            None => body.retain(|x| !Arc::ptr_eq(x, a)),
        }
    }
    let old_at: HashMap<&str, &Arc<Block>> = old.iter().map(|(i, b)| (i.as_str(), b)).collect();
    for (k, (id, b)) in new.iter().enumerate() {
        if old_ids.contains(id.as_str()) {
            continue;
        }
        // After the nearest earlier block the undo step also has.
        let before = new
            .get(..k)
            .into_iter()
            .flatten()
            .rev()
            .find_map(|(i, _)| old_at.get(i.as_str()).and_then(|a| body.iter().position(|x| Arc::ptr_eq(x, a))));
        let at = match before {
            Some(i) => i + 1,
            None if k == 0 => 0,
            None => continue,
        };
        body.insert(at.min(body.len()), b.clone());
    }
}

impl Session {
    /// Puts `new` in place of the body, which holds `old` (both by block id): what co-authors
    /// changed. It is no undo step: the undo steps that still hold the changed blocks get the
    /// change too, so Undo takes back only this author's own edits. The caret stays in its block.
    pub(crate) fn set_remote_body(&mut self, old: &[(String, Arc<Block>)], new: &[(String, Arc<Block>)]) {
        let new_index: HashMap<&str, usize> = new.iter().enumerate().map(|(i, (id, _))| (id.as_str(), i)).collect();
        let place = |sel_block: usize| -> usize {
            // The block itself, or the nearest earlier one still there.
            old.get(..=sel_block.min(old.len().saturating_sub(1)))
                .into_iter()
                .flatten()
                .rev()
                .find_map(|(id, _)| new_index.get(id.as_str()).copied())
                .unwrap_or(0)
        };
        let mut sel = self.sel.clone();
        for at in [&mut sel.anchor, &mut sel.focus] {
            if at.story == StoryRef::Body
                && let Some(first) = at.path.0.first_mut()
            {
                let was = *first as usize;
                let now = place(was);
                let moved_away = old.get(was).is_none_or(|(id, _)| !new_index.contains_key(id.as_str()));
                *first = u32::try_from(now).unwrap_or(0);
                if moved_away {
                    at.path.0.truncate(1);
                    at.off = 0;
                }
            }
        }
        self.doc.body = new.iter().map(|(_, b)| b.clone()).collect();
        for step in self.history.iter_mut().chain(self.redo.iter_mut()) {
            patch(&mut Arc::make_mut(step).doc.body, old, new);
        }
        self.sel = sel;
        self.column = None;
        self.widened = None;
        self.also_selected.clear();
        self.member = None;
        self.doc.ensure_nonempty();
        self.clamp_selection();
        self.ime_body_epoch = self.ime_body_epoch.wrapping_add(1);
        self.pending_ime_application_change = true;
        self.typing_open = false;
        self.touch();
    }

    /// Replaces the document with a co-authored room's copy: a new history, the caret at the start.
    pub(crate) fn replace_for_coauthor(&mut self, doc: Document) {
        self.doc = doc;
        self.doc.ensure_nonempty();
        self.history.clear();
        self.redo.clear();
        self.typing_open = false;
        self.sel = Selection::default();
        self.column = None;
        self.widened = None;
        self.also_selected.clear();
        self.member = None;
        self.math = None;
        self.clamp_selection();
        self.ime_body_epoch = self.ime_body_epoch.wrapping_add(1);
        self.pending_ime_application_change = true;
        self.touch();
    }
}
