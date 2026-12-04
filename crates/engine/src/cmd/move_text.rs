//! Move Text (F2) and Copy Text (Shift+F2): the selection goes where the caret is put next, without the clipboard.
//! F2 remembers the selection and asks where to; the caret keys (or a click) pick the place and Enter moves or copies
//! the text there as one undo step; Escape, or any other edit, forgets it. `{"to": Pos}` does it at once.

use serde_json::{Value, json};
use wordcraft_doc::Pos;

use super::{parse_pos, sel_result};
use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("edit.moveText", "Move Text", "Editing", |s, v| start_or_move(s, v, false)).key(super::non_mac("F2")).params(PARAMS),
        CommandSpec::new("edit.copyText", "Copy Text", "Editing", |s, v| start_or_move(s, v, true)).key(super::non_mac("Shift+F2")).params(PARAMS),
    ]
}

const PARAMS: &str = r#"{"to"?: Pos (move or copy the selection there now), "cancel"?: bool (forget a pending move)} — without `to`: remember the selection, then Enter puts it where the caret is"#;

/// A pending F2 or Shift+F2: the text to move and whether it is a copy.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PendingMove {
    pub(crate) source: Selection,
    pub(crate) copy: bool,
}

fn start_or_move(s: &mut Session, v: &Value, copy: bool) -> CmdResult {
    if p::bool(v, "cancel") == Some(true) {
        cancel(s);
        return sel_result(s);
    }
    let (a, b) = s.sel.ordered();
    if a == b {
        return Err(CmdError::Params("select the text to move or copy first".into()));
    }
    if let Some(to) = v.get("to").and_then(parse_pos) {
        s.text_move = None;
        let to = s.doc.clamp(&to);
        return move_to(s, to, copy);
    }
    s.text_move = Some(PendingMove { source: Selection { anchor: a, focus: b.clone() }, copy });
    s.sel = Selection::caret(b);
    s.status = if copy {
        "Copy to where? Put the cursor there and press Enter; Esc cancels"
    } else {
        "Move to where? Put the cursor there and press Enter; Esc cancels"
    }
    .into();
    let mut r = sel_result(s)?;
    r["pending"] = json!(if copy { "copy" } else { "move" });
    Ok(r)
}

fn cancel(s: &mut Session) {
    if s.text_move.take().is_some() {
        s.status.clear();
    }
}

/// Called for every command while a move is pending (from the dispatcher): Enter does the move, the caret keys pick
/// the place, Escape and any other edit forget it. `Some` when the command was taken.
pub(crate) fn intercept(s: &mut Session, id: &str, mutates: bool) -> Option<CmdResult> {
    let pending = s.text_move.clone()?;
    match id {
        "text.newParagraph" => {
            cancel(s);
            let to = s.sel.focus.clone();
            s.sel = pending.source;
            Some(move_to(s, to, pending.copy))
        }
        "select.collapse" => {
            cancel(s);
            None
        }
        "edit.moveText" | "edit.copyText" => None,
        _ if id.starts_with("caret.") => None,
        _ => {
            if mutates {
                cancel(s);
            }
            None
        }
    }
}

/// Move (or copy) the selection to `to`, leaving the caret after the text at its new place.
fn move_to(s: &mut Session, to: Pos, copy: bool) -> CmdResult {
    let (a, b) = s.sel.ordered();
    if to.story == a.story && to > a && to < b {
        return Err(CmdError::Params("the text can't go inside itself".into()));
    }
    let n = a.path.0.len();
    if !copy && (a.story != b.story || a.path.0.len() != b.path.0.len() || a.path.0[..n.saturating_sub(1)] != b.path.0[..n.saturating_sub(1)]) {
        return Err(CmdError::Params("select text within one place (not across table cells) to move it".into()));
    }
    let frag = s.doc.copy_range(&a, &b);
    if copy {
        s.sel = Selection::caret(to);
        super::paste::insert(s, frag)?;
        return sel_result(s);
    }
    if to == a || to == b {
        s.sel = Selection::caret(b);
        return sel_result(s);
    }
    if to.story == a.story && to < a {
        // Before the text: take it out first, which leaves `to` where it is.
        s.sel = Selection { anchor: a, focus: b };
        super::delete_selection(s)?;
        s.sel = Selection::caret(to);
        super::paste::insert(s, frag)?;
        return sel_result(s);
    }
    // After it (or in another story): put it in first, which leaves the text where it is, then take the text out and
    // follow the caret back by what went.
    s.sel = Selection::caret(to);
    super::paste::insert(s, frag)?;
    let end = s.sel.focus.clone();
    s.sel = Selection { anchor: a.clone(), focus: b.clone() };
    super::delete_selection(s)?;
    let end = if s.doc.settings.track_changes { end } else { shifted(&end, &a, &b) };
    s.sel = Selection::caret(s.doc.clamp(&end));
    sel_result(s)
}

/// Where `p`, after `b`, is once the text `a`..`b` (two places in one container) is deleted: on `b`'s paragraph it
/// joins `a`'s; a later block of the same container moves up by the paragraphs that went; anything else stays.
fn shifted(p: &Pos, a: &Pos, b: &Pos) -> Pos {
    if p.story != a.story {
        return p.clone();
    }
    if p.path == b.path {
        return Pos { path: a.path.clone(), off: a.off + (p.off - b.off), ..p.clone() };
    }
    let n = b.path.0.len();
    let (Some(&ai), Some(&bi)) = (a.path.0.last(), b.path.0.last()) else { return p.clone() };
    if p.path.0.len() >= n && p.path.0[..n - 1] == b.path.0[..n - 1] && p.path.0[n - 1] > bi {
        let mut path = p.path.clone();
        path.0[n - 1] -= bi - ai;
        return Pos { path, ..p.clone() };
    }
    p.clone()
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wordcraft_doc::StoryRef;

    use crate::Session;

    fn session(text: &str) -> Session {
        Session::new(wordcraft_doc::Document::from_text(text))
    }

    fn body(s: &Session) -> String {
        s.doc.plain_text(StoryRef::Body)
    }

    /// F2 then the caret keys then Enter moves the text, later in the paragraph or earlier, and across paragraphs;
    /// one Undo puts it back.
    #[test]
    fn f2_moves_the_selection_to_where_enter_is_pressed() {
        let mut s = session("one two three\nfour five");
        s.run("select.text", &json!({"text": "two "})).unwrap();
        let r = s.run("edit.moveText", &json!({})).unwrap();
        assert_eq!(r["pending"], "move");
        assert!(s.text_move_pending());
        s.run("text.insert", &json!({"text": "X"})).unwrap();
        assert!(!s.text_move_pending(), "typing forgets the move");
        s.run("edit.undo", &json!({})).unwrap();
        let before = body(&s);
        s.run("select.text", &json!({"text": "two "})).unwrap();
        s.run("edit.moveText", &json!({})).unwrap();
        s.run("caret.docEnd", &json!({})).unwrap();
        s.run("text.newParagraph", &json!({})).unwrap();
        assert!(!s.text_move_pending());
        assert_eq!(body(&s), "one three\nfour fivetwo ", "moved to the end, across a paragraph, with no new paragraph");
        s.run("edit.undo", &json!({})).unwrap();
        assert_eq!(body(&s), before, "one undo step");

        s.run("select.text", &json!({"text": "five"})).unwrap();
        s.run("edit.moveText", &json!({})).unwrap();
        s.run("caret.docStart", &json!({})).unwrap();
        s.run("text.newParagraph", &json!({})).unwrap();
        assert_eq!(body(&s), "fiveone two three\nfour ");
    }

    /// Shift+F2 copies; Escape (`select.collapse`) forgets the pending move, so Enter is a new paragraph again; the text
    /// can't move inside itself.
    #[test]
    fn shift_f2_copies_and_escape_forgets() {
        let mut s = session("alpha beta");
        s.run("select.text", &json!({"text": "alpha"})).unwrap();
        s.run("edit.copyText", &json!({})).unwrap();
        s.run("caret.end", &json!({})).unwrap();
        s.run("text.newParagraph", &json!({})).unwrap();
        assert_eq!(body(&s), "alpha betaalpha");

        s.run("select.text", &json!({"text": "beta"})).unwrap();
        s.run("edit.moveText", &json!({})).unwrap();
        s.run("select.collapse", &json!({})).unwrap();
        assert!(!s.text_move_pending());
        s.run("text.newParagraph", &json!({})).unwrap();
        assert_eq!(s.doc.body.len(), 2, "Enter makes a paragraph again");

        let mut s = session("alpha beta gamma");
        s.run("select.text", &json!({"text": "alpha beta"})).unwrap();
        let inside = json!({"to": {"block": 0, "off": 3}});
        assert!(s.run("edit.moveText", &inside).is_err());
        assert_eq!(body(&s), "alpha beta gamma");
    }
}
