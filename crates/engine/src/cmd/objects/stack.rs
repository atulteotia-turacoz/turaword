//! The stacking order of floating objects (Layout › Arrange › Bring Forward / Send Backward and their menus): which
//! of two overlapping objects is drawn on top, kept in [`Float::z`] (`wp:anchor/@relativeHeight` in .docx). Objects
//! behind the text and those in front of it are two layers, each stacked on its own, as the layout draws them.

use serde_json::json;
use wordcraft_doc::para::{InlineObject, Wrap};
use wordcraft_doc::{Pos, StoryRef};

use super::select::{edit_float, has_placeable, selected};
use crate::{CmdError, CmdResult, Session};

/// A move in the stacking order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// One step up, past the next object above it on its page.
    Forward,
    /// One step down.
    Backward,
    /// To the top of its layer.
    Front,
    /// To the bottom of its layer.
    Back,
}

/// Whether an object is drawn behind the text (its layer).
fn behind(o: &InlineObject) -> bool {
    o.frame().is_some_and(|(_, _, f)| f.wrap == Wrap::BehindText)
}

fn floating(o: &InlineObject) -> bool {
    o.frame().is_some_and(|(_, _, f)| f.wrap != Wrap::Inline)
}

/// The floating objects of `story` in layer `under` (behind the text or not), lowest first: by their stacking order,
/// an object without one above those before it in reading order (the writer gives it the next order up on save), equal
/// orders in reading order. This is the order the layout draws them in.
pub(crate) fn stack(s: &Session, story: StoryRef, under: bool) -> Vec<(Pos, InlineObject)> {
    let mut list: Vec<(u32, usize, Pos, InlineObject)> = Vec::new();
    let mut top = 0u32;
    for path in s.doc.para_paths(story) {
        let Some(p) = s.doc.para(story, &path) else { continue };
        for (off, o) in p.objects_with_offsets() {
            if !o.is_drawing() || !floating(o) || behind(o) != under {
                continue;
            }
            let own = o.frame().map_or(0, |(_, _, f)| f.z);
            let z = if own > 0 {
                top = top.max(own);
                own
            } else {
                top
            };
            list.push((z, list.len(), Pos { story, path: path.clone(), off }, o.clone()));
        }
    }
    list.sort_by_key(|(z, i, ..)| (*z, *i));
    list.into_iter().map(|(_, _, pos, o)| (pos, o)).collect()
}

/// The Selection Pane's list: the body's objects as Word lists them, topmost first: those in front of the text from
/// the top of the stack down, those in line with the text in reading order, then those behind the text from the top
/// down.
pub(crate) fn pane_order(s: &Session) -> Vec<(Pos, InlineObject)> {
    let mut out: Vec<(Pos, InlineObject)> = stack(s, StoryRef::Body, false).into_iter().rev().collect();
    for path in s.doc.para_paths(StoryRef::Body) {
        let Some(p) = s.doc.para(StoryRef::Body, &path) else { continue };
        for (off, o) in p.objects_with_offsets() {
            if o.is_drawing() && !floating(o) {
                out.push((Pos { story: StoryRef::Body, path: path.clone(), off }, o.clone()));
            }
        }
    }
    out.extend(stack(s, StoryRef::Body, true).into_iter().rev());
    out
}

/// The pages each object of `story` is drawn on, by position: an object in a table cell (drawn inside the cell's clip)
/// or a text box counts too, and one in a header or footer is on every page that shows it.
fn pages_of(s: &mut Session, story: StoryRef) -> Vec<(Pos, usize)> {
    fn walk(items: &[wordcraft_layout::Placed], story: StoryRef, page: usize, out: &mut Vec<(Pos, usize)>) {
        for it in items {
            match it {
                wordcraft_layout::Placed::Object { story: st, path, off, .. } if *st == story => {
                    out.push((Pos { story, path: path.clone(), off: *off }, page));
                }
                wordcraft_layout::Placed::Clip { items, .. } => walk(items, story, page, out),
                _ => {}
            }
        }
    }
    let layout = s.layout();
    let mut out = Vec::new();
    for (i, pg) in layout.pages.iter().enumerate() {
        for list in [&pg.items, &pg.header, &pg.footer] {
            walk(list, story, i, &mut out);
        }
    }
    out
}

/// Whether the selected object can move in the stacking order.
pub(super) fn can_restack(s: &Session) -> Option<&'static str> {
    if let Some(why) = has_placeable(s) {
        return Some(why);
    }
    match selected(s) {
        Some((_, o)) if !floating(&o) => Some("an object in line with text has no place in the stacking order: wrap text around it first"),
        _ => None,
    }
}

/// Move the selected floating object in the stacking order of its layer, among the floating objects of its story (the
/// body with its tables, or one header, footer or text box): Forward and Backward step past the next object above or
/// below it on its page, Front and Back go to the top or bottom of the whole story's layer, as Word's Bring to Front
/// and Send to Back do, so the object stays there on whichever page its text moves to.
pub(super) fn restack(s: &mut Session, step: Step) -> CmdResult {
    if let Some(why) = can_restack(s) {
        return Err(CmdError::Disabled(why.into()));
    }
    let (pos, _) = selected(s).ok_or_else(|| CmdError::Disabled("select a picture or shape first".into()))?;
    restack_at(s, &pos, step)
}

/// Move the floating object at `pos` in the stacking order of its layer. When it moves, every object of the layer gets
/// its place as its order (1 at the bottom), so the order is kept, and saved, as shown.
fn restack_at(s: &mut Session, pos: &Pos, step: Step) -> CmdResult {
    let under = s.doc.para_at(pos).and_then(|p| p.object_at(pos.off)).is_some_and(behind);
    let mut list = stack(s, pos.story, under);
    let i = list.iter().position(|(p, _)| p == pos).ok_or_else(|| CmdError::Failed("the object is not in the stacking order".into()))?;
    // The objects sharing its page: the steps that count. Without a page (not laid out), all of them.
    let pages = if matches!(step, Step::Forward | Step::Backward) { pages_of(s, pos.story) } else { Vec::new() };
    let pages_of_pos = |p: &Pos| pages.iter().filter(|(q, _)| q == p).map(|(_, n)| *n).collect::<Vec<usize>>();
    let mine = pages_of_pos(pos);
    // Another object counts when it is drawn on one of the pages this one is on.
    let peer = |p: &Pos| mine.is_empty() || pages_of_pos(p).iter().any(|n| mine.contains(n));
    let to = match step {
        Step::Front => list.len().saturating_sub(1),
        Step::Back => 0,
        Step::Forward => (i + 1..list.len()).find(|&k| list.get(k).is_some_and(|(p, _)| peer(p))).unwrap_or(i),
        Step::Backward => (0..i).rev().find(|&k| list.get(k).is_some_and(|(p, _)| peer(p))).unwrap_or(i),
    };
    let moved = to != i;
    if moved {
        let item = list.remove(i);
        list.insert(to, item);
    }
    // Number the layer from the bottom, changing only the objects whose order changes. An object given a layer
    // without an order of its own gets one too, so it stays where it was put.
    if moved || list.get(to).is_some_and(|(_, o)| o.frame().is_some_and(|(_, _, f)| f.z == 0)) {
        for (k, (p, o)) in list.iter().enumerate() {
            let z = u32::try_from(k + 1).unwrap_or(u32::MAX);
            if o.frame().is_some_and(|(_, _, f)| f.z != z) {
                edit_float(s, p, |f| f.z = z)?;
            }
        }
    }
    Ok(json!({
        "moved": moved,
        "place": list.len() - to,
        "of": list.len(),
        "layer": if under { "behindText" } else { "inFrontOfText" },
    }))
}

/// Bring in Front of Text / Send Behind Text: put the selected object in that layer (an object in line with text
/// floats), on top of the layer's other objects, as Word does.
pub(super) fn to_layer(s: &mut Session, wrap: Wrap) -> CmdResult {
    if let Some(why) = has_placeable(s) {
        return Err(CmdError::Disabled(why.into()));
    }
    let (pos, o) = selected(s).ok_or_else(|| CmdError::Disabled("select a picture or shape first".into()))?;
    let was_inline = !floating(&o);
    edit_float(s, &pos, |f| {
        f.wrap = wrap;
        // Word's distance from text for a newly wrapped object: 0.125" at the sides.
        if was_inline && f.dist == 0.0 {
            f.dist = 9.0;
        }
    })?;
    restack_at(s, &pos, Step::Front)
}
