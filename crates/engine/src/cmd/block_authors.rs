//! Review › Protect › Block Authors: paragraphs one author has locked so other authors can't edit
//! them, as co-authors do while working on a part of a shared document.
//!
//! A block is a permission range naming one editor (`w:permStart w:ed="…"` … `w:permEnd`,
//! ECMA-376 §17.13.7) in a document whose editing isn't restricted; it covers whole paragraphs.
//! Only the author it names may change those paragraphs: [`Session::run`](crate::Session::run)
//! compares them before and after every other author's edit ([`guards`], [`changed_block`]) and
//! refuses the edit when they changed. The same ranges are Restrict Editing's per-editor
//! exceptions; while the document is protected they keep that meaning and Restrict Editing
//! enforces them.
//!
//! Without a co-authoring connection, blocks are kept in the document and saved with it, so they
//! hold for whoever opens the file under another user name. While co-authoring on a server
//! (`crate::coauthor`), Block Authors asks the server instead: the server grants the lock, tells
//! every author, refuses other authors' edits inside it and releases it when its lease runs out.
//! `docs/coauthoring-server.md` describes the server.

use serde_json::{Value, json};
use wordcraft_doc::para::{InlineObject, OBJ};
use wordcraft_doc::{Document, Paragraph, Path, PermRange, Pos, StoryRef};

use super::protect::enforced;
use crate::{CmdError, CmdResult, CommandSpec, Session, p};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("review.blockAuthors", "Block Authors", "Review › Protect", block)
            .params(r#"{"value"?: bool (true: block the selected paragraphs for the current author; false: unblock them; absent: toggle)} → {"blocked": bool, "blocks": [{"author", "mine", "start", "end"}]}"#),
        CommandSpec::new("review.unblockAll", "Unblock All", "Review › Protect › Block Authors", unblock_all)
            .params(r#"{}  (removes every author's blocks) → {"removed": n, "blocks": []}"#),
        CommandSpec::new("review.blocks", "Blocked Areas", "Review › Protect › Block Authors", |s, _| Ok(json!({"blocks": blocks_json(s)}))).pure(),
    ]
}

/// One block: who holds it and the paragraphs it covers.
#[derive(Clone, Debug, PartialEq)]
pub struct AuthorBlock {
    pub id: u32,
    pub author: String,
    /// The current author's own block.
    pub mine: bool,
    pub story: StoryRef,
    /// The first and last paragraph it covers.
    pub first: Path,
    pub last: Path,
}

/// Is the range a block (one named editor, not a group)?
fn is_block(r: &PermRange) -> bool {
    r.group.is_empty() && !r.editor.trim().is_empty()
}

fn same_author(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// The document's blocks, in document order, then the blocks co-authors hold on the server
/// (`crate::coauthor`). The document's own are empty while editing is restricted: the ranges are
/// Restrict Editing's exceptions then.
pub fn blocks(s: &Session) -> Vec<AuthorBlock> {
    let mut v = blocks_of(&s.doc, &s.author);
    v.extend(crate::coauthor::sync::net_blocks(s));
    v
}

fn blocks_of(doc: &Document, author: &str) -> Vec<AuthorBlock> {
    if super::protect::editing_restricted(doc) {
        return Vec::new();
    }
    ranges_of(doc, author)
}

/// The block ranges whatever the protection: a command that turns protection on changes what
/// they mean, not what they hold.
fn ranges_of(doc: &Document, author: &str) -> Vec<AuthorBlock> {
    doc.perm_ranges()
        .into_iter()
        .filter(is_block)
        .map(|r| AuthorBlock {
            id: r.id,
            mine: same_author(&r.editor, author),
            author: r.editor,
            story: r.start.story,
            first: r.start.path,
            last: r.end.path,
        })
        .collect()
}

fn blocks_json(s: &Session) -> Vec<Value> {
    blocks(s)
        .iter()
        .map(|b| json!({"author": b.author, "mine": b.mine, "start": super::pos_json(&Pos { story: b.story, path: b.first.clone(), off: 0 }), "end": super::pos_json(&Pos { story: b.story, path: b.last.clone(), off: 0 })}))
        .collect()
}

/// The paragraph paths of `story` from `first` to `last`, in order (empty when either is missing).
fn span(doc: &Document, story: StoryRef, first: &Path, last: &Path) -> Vec<Path> {
    let paths = doc.para_paths(story);
    let (Some(a), Some(b)) = (paths.iter().position(|p| p == first), paths.iter().position(|p| p == last)) else { return Vec::new() };
    paths.get(a.min(b)..=a.max(b)).map(<[Path]>::to_vec).unwrap_or_default()
}

/// Does the document hold a block by someone other than `author`? Only reads the paragraphs'
/// objects, so it is cheap enough to ask before every edit.
fn has_foreign_block(doc: &Document, author: &str) -> bool {
    let stories = std::iter::once(StoryRef::Body).chain(doc.parts.keys().map(|k| StoryRef::Part(*k)));
    stories.into_iter().any(|story| {
        doc.para_paths(story).iter().filter_map(|path| doc.para(story, path)).any(|p| {
            p.objects.iter().any(|o| matches!(o, InlineObject::PermStart { group, editor, .. } if group.is_empty() && !editor.trim().is_empty() && !same_author(editor, author)))
        })
    })
}

/// Should the edit `id` by `s.author` be checked against other authors' blocks?
pub(crate) fn guards(s: &Session, id: &str) -> bool {
    !matches!(id, "review.blockAuthors" | "review.unblockAll" | "edit.undo" | "edit.undoTo" | "edit.redo")
        && !super::protect::editing_restricted(&s.doc)
        && has_foreign_block(&s.doc, &s.author)
}

/// Other authors' blocks and the paragraphs they cover, in order.
fn foreign_content(doc: &Document, author: &str) -> Vec<(u32, String, Vec<Paragraph>)> {
    ranges_of(doc, author)
        .into_iter()
        .filter(|b| !b.mine)
        .map(|b| {
            let paras = span(doc, b.story, &b.first, &b.last).iter().filter_map(|p| doc.para(b.story, p).cloned()).collect();
            (b.id, b.author, paras)
        })
        .collect()
}

/// The author whose block an edit from `before` to `after` changed, if any.
pub(crate) fn changed_block(before: &Document, after: &Document, author: &str) -> Option<String> {
    let now = foreign_content(after, author);
    foreign_content(before, author).into_iter().find(|b| !now.contains(b)).map(|(_, who, _)| who)
}

/// The refusal for an edit inside `who`'s block.
pub(crate) fn refusal(id: &str, who: &str) -> CmdError {
    CmdError::Disabled(format!("{id}: {who} has blocked this part of the document; only {who} can change it until they unblock it"))
}

/// The selection's paragraphs: its story and the first and last paragraph.
fn selected(s: &Session) -> Result<(StoryRef, Path, Path), CmdError> {
    let (a, b) = s.sel.ordered();
    let paths = super::selected_paths(s);
    match (paths.first(), paths.last()) {
        (Some(f), Some(l)) => Ok((a.story, f.clone(), l.clone())),
        _ if a.story == b.story => Ok((a.story, a.path.clone(), b.path.clone())),
        _ => Err(CmdError::Params("select the paragraphs to block".into())),
    }
}

/// Removes the permission-range markers with these ids, everywhere.
fn remove_ids(s: &mut Session, ids: &[u32]) -> Result<(), CmdError> {
    if ids.is_empty() {
        return Ok(());
    }
    let stories: Vec<StoryRef> = std::iter::once(StoryRef::Body).chain(s.doc.parts.keys().map(|k| StoryRef::Part(*k))).collect();
    for story in stories {
        for path in s.doc.para_paths(story) {
            let Some(p) = s.doc.para(story, &path) else { continue };
            let marks: Vec<usize> = p
                .object_offsets()
                .into_iter()
                .filter(
                    |off| matches!(p.object_at(*off), Some(InlineObject::PermStart { id, .. } | InlineObject::PermEnd { id }) if ids.contains(id)),
                )
                .collect();
            if marks.is_empty() {
                continue;
            }
            let para = s.doc.para_mut(story, &path)?;
            for off in marks.iter().rev() {
                para.delete(*off, off + OBJ.len_utf8())?;
            }
            for at in [&mut s.sel.anchor, &mut s.sel.focus] {
                if at.story == story && at.path == path {
                    at.off = at.off.saturating_sub(OBJ.len_utf8() * marks.iter().filter(|m| **m < at.off).count());
                }
            }
        }
    }
    s.clamp_selection();
    Ok(())
}

fn block(s: &mut Session, v: &Value) -> CmdResult {
    if enforced(&s.doc) {
        return Err(CmdError::Disabled("the document is protected: stop protection before blocking authors".into()));
    }
    // Co-authoring: the server grants and releases the blocks.
    if let Some(r) = crate::coauthor::sync::block_request(s, p::bool(v, "value")) {
        return r;
    }
    let me = s.author.trim().to_string();
    if me.is_empty() {
        return Err(CmdError::Failed("set your user name first (File › Options › General): a block is held in your name".into()));
    }
    let (story, first, last) = selected(s)?;
    let chosen = span(&s.doc, story, &first, &last);
    let touching: Vec<AuthorBlock> =
        blocks(s).into_iter().filter(|b| b.story == story && span(&s.doc, story, &b.first, &b.last).iter().any(|p| chosen.contains(p))).collect();
    if let Some(theirs) = touching.iter().find(|b| !b.mine) {
        return Err(CmdError::Disabled(format!("{} has blocked part of the selection", theirs.author)));
    }
    let covered = |p: &Path| touching.iter().any(|b| span(&s.doc, story, &b.first, &b.last).contains(p));
    let all_mine = !chosen.is_empty() && chosen.iter().all(covered);
    let on = p::bool(v, "value").unwrap_or(!all_mine);
    // My blocks over the selection go; blocking again makes one block over the selection and them.
    let (mut lo, mut hi) = (first.clone(), last.clone());
    if on {
        let order = s.doc.para_paths(story);
        let at = |p: &Path| order.iter().position(|x| x == p).unwrap_or(0);
        for b in &touching {
            if at(&b.first) < at(&lo) {
                lo = b.first.clone();
            }
            if at(&b.last) > at(&hi) {
                hi = b.last.clone();
            }
        }
    }
    let ids: Vec<u32> = touching.iter().map(|b| b.id).collect();
    remove_ids(s, &ids)?;
    if on {
        let id = s.doc.perm_ranges().iter().map(|r| r.id).max().map_or(0, |m| m.saturating_add(1));
        let end_off = s.doc.para(story, &hi).map_or(0, |p| p.text.len());
        let props = wordcraft_doc::CharProps::default();
        // The end first: inserting it can't move the start.
        s.doc.insert_object(&Pos { story, path: hi.clone(), off: end_off }, InlineObject::PermEnd { id }, &props)?;
        s.doc.insert_object(&Pos { story, path: lo.clone(), off: 0 }, InlineObject::PermStart { id, group: String::new(), editor: me }, &props)?;
        // The markers took room in the paragraphs the selection's ends are in.
        let len = OBJ.len_utf8();
        for at in [&mut s.sel.anchor, &mut s.sel.focus] {
            if at.story == story && at.path == lo {
                at.off += len;
            }
        }
        s.clamp_selection();
    }
    Ok(json!({"blocked": on, "blocks": blocks_json(s)}))
}

fn unblock_all(s: &mut Session, _: &Value) -> CmdResult {
    if enforced(&s.doc) {
        return Err(CmdError::Disabled("the document is protected: stop protection before unblocking".into()));
    }
    if let Some(r) = crate::coauthor::sync::unblock_all_request(s) {
        return r;
    }
    let ids: Vec<u32> = blocks(s).iter().map(|b| b.id).collect();
    if ids.is_empty() {
        return Err(CmdError::Failed("nothing in this document is blocked".into()));
    }
    remove_ids(s, &ids)?;
    Ok(json!({"removed": ids.len(), "blocks": []}))
}

#[cfg(test)]
mod tests;
