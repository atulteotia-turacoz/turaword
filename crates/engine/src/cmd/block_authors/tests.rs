use serde_json::json;
use wordcraft_doc::{Path, Pos, StoryRef};

use crate::{CmdError, Selection, Session};

fn at(para: usize, off: usize) -> Pos {
    Pos { story: StoryRef::Body, path: Path::top(para), off }
}

/// Three paragraphs, the second blocked by Ada, now opened by Grace.
fn blocked_by_ada() -> Session {
    let mut s = Session::new(wordcraft_doc::Document::new());
    s.run("document.setText", &json!({"text": "Intro paragraph.\nAda's section.\nClosing words."})).unwrap();
    s.author = "Ada".into();
    s.sel = Selection::caret(at(1, 3));
    let r = s.run("review.blockAuthors", &json!({})).unwrap();
    assert_eq!(r["blocked"], json!(true));
    s.author = "Grace".into();
    s
}

fn text(s: &Session) -> String {
    s.doc.plain_text(StoryRef::Body)
}

/// Another author's edit inside the block is refused, saying whose block it is, and changes
/// nothing; outside the block the edit goes in.
#[test]
fn other_authors_cannot_edit_a_blocked_paragraph() {
    let mut s = blocked_by_ada();
    let before = s.doc.clone();
    s.sel = Selection::caret(at(1, 6));
    let err = s.run("text.insert", &json!({"text": "Grace was here "})).unwrap_err();
    let CmdError::Disabled(msg) = &err else { panic!("refused, not {err:?}") };
    assert!(msg.contains("Ada"), "names the author: {msg}");
    assert_eq!(s.doc, before, "the refused edit left nothing behind");
    // A deletion running into the block is refused too.
    s.sel = Selection { anchor: at(0, 2), focus: at(1, 5) };
    assert!(s.run("edit.delete", &json!({})).is_err());
    assert_eq!(s.doc, before);
    // Outside it, Grace edits as usual.
    s.sel = Selection::caret(at(2, 0));
    s.run("text.insert", &json!({"text": "Finally, "})).unwrap();
    assert!(text(&s).contains("Finally, Closing"), "{}", text(&s));
    // Grace can't take Ada's block, nor block over it.
    s.sel = Selection::caret(at(1, 2));
    assert!(s.run("review.blockAuthors", &json!({"value": false})).is_err());
}

/// The author holding a block edits inside it; Block Authors again unblocks it, and Unblock All
/// removes everyone's blocks.
#[test]
fn the_holder_edits_and_unblocks() {
    let mut s = blocked_by_ada();
    s.author = "Ada".into();
    s.sel = Selection::caret(at(1, 6));
    s.run("text.insert", &json!({"text": "own "})).unwrap();
    assert!(text(&s).contains("own"), "{}", text(&s));
    let blocks = super::blocks(&s);
    assert_eq!(blocks.len(), 1);
    assert!(blocks[0].mine && blocks[0].author == "Ada");
    let r = s.run("review.blockAuthors", &json!({})).unwrap();
    assert_eq!(r["blocked"], json!(false), "toggled off");
    assert!(super::blocks(&s).is_empty());

    let mut s = blocked_by_ada();
    s.sel = Selection::caret(at(2, 1));
    s.run("review.blockAuthors", &json!({"value": true})).unwrap();
    assert_eq!(super::blocks(&s).len(), 2, "Ada's and Grace's");
    let r = s.run("review.unblockAll", &json!({})).unwrap();
    assert_eq!(r["removed"], json!(2));
    assert!(super::blocks(&s).is_empty());
    s.sel = Selection::caret(at(1, 0));
    s.run("text.insert", &json!({"text": "Free "})).unwrap();
    assert!(s.run("review.unblockAll", &json!({})).is_err(), "nothing left to unblock");
}

/// A block is a `w:permStart w:ed` range in the saved file: it comes back with its author and
/// still holds.
#[test]
fn a_block_survives_docx_and_still_holds() {
    let s = blocked_by_ada();
    let bytes = wordcraft_docx::write(&s.doc).unwrap();
    let mut back = Session::new(wordcraft_docx::read(&bytes).unwrap());
    back.author = "Grace".into();
    let blocks = super::blocks(&back);
    assert_eq!(blocks.iter().map(|b| (b.author.as_str(), b.mine)).collect::<Vec<_>>(), [("Ada", false)]);
    back.sel = Selection::caret(at(1, 4));
    assert!(back.run("text.insert", &json!({"text": "x"})).is_err(), "still blocked after the round trip");
}

/// While Restrict Editing is enforced the ranges are its exceptions: Block Authors waits for
/// Stop Protection.
#[test]
fn protection_comes_first() {
    let mut s = blocked_by_ada();
    s.run("review.restrict", &json!({"mode": "readOnly"})).unwrap();
    assert!(super::blocks(&s).is_empty(), "exceptions now, not blocks");
    assert!(s.run("review.blockAuthors", &json!({})).is_err());
    assert!(s.run("review.unblockAll", &json!({})).is_err());
}
