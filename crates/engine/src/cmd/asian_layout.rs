//! Home › Paragraph › Asian Layout: Two Lines in One, which sets the selected text as two half-size lines inside one
//! line, optionally between brackets (`w:eastAsianLayout w:combine`); and Combine Characters, which puts up to six
//! characters in one character's cell, in two lines (an `EQ \o\ad` field, see [`wordcraft_doc::eq::combine_instr`]).

use serde_json::{Value, json};
use wordcraft_doc::props::{CharProps, CombineBrackets, EastAsianLayout, FitText};

use super::format::apply;
use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};
use wordcraft_doc::para::OBJ;
use wordcraft_doc::{InlineObject, Pos};

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("format.twoLinesInOne", "Two Lines in One", "Home › Paragraph › Asian Layout", two_lines_in_one)
            .params(r#"{"value"?: bool (default true; false sets the text on one line again), "brackets"?: "none|round|square|angle|curly"} — without a selection: what the caret's text has, {"value": bool, "brackets": …}"#),
        CommandSpec::new("format.combineCharacters", "Combine Characters", "Home › Paragraph › Asian Layout", combine_characters)
            .params(r#"{"text"?: string (up to 6 characters; default the selection's), "size"?: pt (the combined characters' size; default half the text's), "remove"?: bool (combined characters at the selection back to plain text)} — without params and nothing selected: the combined characters at the caret, {"text", "size"} or null"#),
        CommandSpec::new("format.fitText", "Fit Text", "Home › Paragraph › Asian Layout", fit_text)
            .params(r#"{"width": pt (the selected text is spread out or squeezed to fill it, more than 0 and at most 1584), "remove"?: bool (the selection back to its own width)} — without params and nothing selected: the width the caret's text is fitted to, {"width"} or null"#),
    ]
}

/// Most characters Combine Characters puts in one cell.
pub const MAX_COMBINED: usize = 6;

/// The combined characters at or just before the caret, or selected: where the field is, its text and its size.
pub fn combined_at(s: &Session) -> Option<(Pos, String, f32)> {
    let (a, b) = s.sel.ordered();
    let para = s.doc.para_at(&a)?;
    let at = |off: usize| -> Option<(Pos, String, f32)> {
        let Some(InlineObject::Field { instr, .. }) = para.object_at(off) else { return None };
        let text = wordcraft_doc::eq::combined_text(instr)?;
        Some((Pos { off, ..a.clone() }, text, para.props_at(off + OBJ.len_utf8()).size.unwrap_or(5.0)))
    };
    if a.off != b.off {
        return (para.text.get(a.off..b.off) == Some(&OBJ.to_string())).then(|| at(a.off)).flatten();
    }
    let before = para.text.get(..a.off).and_then(|t| t.chars().next_back()).filter(|c| *c == OBJ).map(|c| a.off - c.len_utf8());
    before.and_then(at).or_else(|| at(a.off))
}

fn combine_characters(s: &mut Session, v: &Value) -> CmdResult {
    let current = combined_at(s);
    if p::bool(v, "remove") == Some(true) {
        let (at, text, _) = current.ok_or_else(|| CmdError::Failed("no combined characters at the selection".into()))?;
        let props = s.doc.para_at(&at).map(|p| p.props_at(at.off + OBJ.len_utf8()).clone()).unwrap_or_default();
        let mut props = props;
        props.size = props.size.map(|z| z * 2.0);
        s.sel = Selection { anchor: at.clone(), focus: Pos { off: at.off + OBJ.len_utf8(), ..at.clone() } };
        let from = super::delete_selection(s)?;
        let end = s.doc.insert_text(&from, &text, &props)?;
        s.sel = Selection { anchor: from, focus: end };
        return super::sel_result(s);
    }
    let given = p::str(v, "text").map(str::to_string);
    let size = p::f32(v, "size").filter(|z| z.is_finite());
    if given.is_none() && size.is_none() && s.sel.is_collapsed() {
        return Ok(current.map_or(Value::Null, |(_, text, size)| json!({"text": text, "size": size})));
    }
    // What to replace: the combined characters being changed, else the selection (else the caret).
    if let Some((at, _, _)) = &current {
        s.sel = Selection { anchor: at.clone(), focus: Pos { off: at.off + OBJ.len_utf8(), ..at.clone() } };
    }
    let (a, b) = s.sel.ordered();
    if a.story != b.story || a.path != b.path {
        return Err(CmdError::Failed("select characters within one paragraph".into()));
    }
    let para = s.doc.para_at(&a).ok_or_else(|| CmdError::Failed("no paragraph at the selection".into()))?;
    let selected = current.as_ref().map(|c| c.1.clone()).or_else(|| para.text.get(a.off..b.off).map(str::to_string)).unwrap_or_default();
    let text = given.unwrap_or(selected);
    if text.is_empty() || text.contains(OBJ) || text.chars().any(|c| c.is_control()) {
        return Err(CmdError::Failed("select up to six characters of text to combine".into()));
    }
    if text.chars().count() > MAX_COMBINED {
        return Err(CmdError::Params(format!("combine at most {MAX_COMBINED} characters")));
    }
    let mut props = para.props_at(a.off + text.chars().next().map_or(0, char::len_utf8).min(b.off - a.off)).clone();
    let full = current.as_ref().map(|c| c.2 * 2.0).or(props.size).unwrap_or(10.5);
    let small = size.unwrap_or(full / 2.0).clamp(1.0, 1584.0);
    props.size = Some(small);
    let obj = InlineObject::Field {
        instr: wordcraft_doc::eq::combine_instr(&text, small * 2.0),
        result: text,
        locked: false,
        dirty: false,
        code: false,
        form: String::new(),
    };
    let at = super::delete_selection(s)?;
    let end = s.doc.insert_object(&at, obj, &props)?;
    s.sel = Selection { anchor: at, focus: end };
    super::sel_result(s)
}

/// Whether the text at the selection's start is set two lines in one, and its brackets.
pub fn two_lines_at(s: &Session) -> (bool, CombineBrackets) {
    let (a, _) = s.sel.ordered();
    let layout = s.doc.para_at(&a).and_then(|p| p.props_of_char(a.off).east_asian_layout.clone());
    match layout.filter(|l| l.combine == Some(true)) {
        Some(l) => (true, l.combine_brackets.unwrap_or(CombineBrackets::None)),
        None => (false, CombineBrackets::None),
    }
}

fn two_lines_in_one(s: &mut Session, v: &Value) -> CmdResult {
    let brackets = match p::str(v, "brackets") {
        None => None,
        Some(b) => Some(CombineBrackets::from_ooxml(b).ok_or_else(|| CmdError::Params(format!("unknown brackets {b:?}")))?),
    };
    if s.sel.is_collapsed() {
        if v.get("value").is_none() && brackets.is_none() {
            let (on, b) = two_lines_at(s);
            return Ok(json!({"value": on, "brackets": b.ooxml()}));
        }
        return Err(CmdError::Disabled("select the text to set on two lines first".into()));
    }
    let on = p::bool(v, "value").unwrap_or(true);
    apply(s, &|c: &mut CharProps| {
        let mut l = c.east_asian_layout.clone().unwrap_or_default();
        if on {
            l.combine = Some(true);
            l.combine_brackets = Some(brackets.unwrap_or(CombineBrackets::None)).filter(|b| *b != CombineBrackets::None);
        } else {
            (l.combine, l.combine_brackets) = (None, None);
        }
        c.east_asian_layout = Some(l).filter(|l| *l != EastAsianLayout::default());
    })
}

/// The Fit Text of the text at the selection's start: the width it is fitted to.
pub fn fit_text_at(s: &Session) -> Option<FitText> {
    let (a, _) = s.sel.ordered();
    s.doc.para_at(&a).and_then(|p| p.props_of_char(a.off).fit_text)
}

/// An id no fitted text in the selection's story has, so that a new fitted region never joins one beside it.
fn new_fit_id(s: &Session) -> i32 {
    let story = s.sel.ordered().0.story;
    let most = s
        .doc
        .para_paths(story)
        .iter()
        .filter_map(|path| s.doc.para(story, path))
        .flat_map(|p| p.runs.iter().filter_map(|r| r.props.fit_text.and_then(|f| f.id)))
        .max()
        .unwrap_or(0);
    most.saturating_add(1)
}

fn fit_text(s: &mut Session, v: &Value) -> CmdResult {
    let remove = p::bool(v, "remove") == Some(true);
    let width = p::f32(v, "width");
    if s.sel.is_collapsed() {
        if !remove && width.is_none() {
            return Ok(fit_text_at(s).map_or(Value::Null, |f| json!({"width": f.width})));
        }
        return Err(CmdError::Disabled("select the text to fit first".into()));
    }
    let fit = if remove {
        None
    } else {
        let width = width.ok_or_else(|| CmdError::Params("`width` (points) is required".into()))?;
        let fit = FitText { width, id: Some(new_fit_id(s)) }.sanitized();
        if fit.is_none() || !width.is_finite() || width > FitText::MAX_WIDTH {
            return Err(CmdError::Params(format!("`width` must be more than 0 and at most {} pt", FitText::MAX_WIDTH)));
        }
        fit
    };
    apply(s, &|c: &mut CharProps| c.fit_text = fit)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two Lines in One marks only the selected text, reads back with its brackets, survives saving as .docx, and
    /// turned off leaves the text as it was.
    #[test]
    fn two_lines_in_one_marks_the_selection_and_comes_off_again() {
        let mut s = Session::new(wordcraft_doc::Document::from_text("before WXYZ after"));
        s.run("select.text", &json!({"text": "WXYZ"})).unwrap();
        s.run("format.twoLinesInOne", &json!({"brackets": "round"})).unwrap();
        assert_eq!(two_lines_at(&s), (true, CombineBrackets::Round));
        let p = |s: &Session, off| s.doc.para_at(&wordcraft_doc::Pos::body(0, off)).unwrap().props_of_char(off).east_asian_layout.clone();
        assert_eq!(p(&s, 0), None, "only the selection");
        let back = wordcraft_docx::read(&wordcraft_docx::write(&s.doc).unwrap()).unwrap();
        assert_eq!(
            back.para_at(&wordcraft_doc::Pos::body(0, 8)).unwrap().props_of_char(8).east_asian_layout.clone().and_then(|l| l.combine),
            Some(true)
        );
        s.run("format.twoLinesInOne", &json!({"value": false})).unwrap();
        assert_eq!(p(&s, 8), None);
        s.run("caret.docStart", &json!({})).unwrap();
        assert_eq!(s.run("format.twoLinesInOne", &json!({})).unwrap(), json!({"value": false, "brackets": "none"}));
        assert!(s.run("format.twoLinesInOne", &json!({"value": true})).is_err(), "nothing selected");
    }

    /// Fit Text marks only the selection with the width asked, gives each new region its own id so it never joins
    /// the one beside it, survives saving as .docx, refuses a width out of range, and Remove takes it off.
    #[test]
    fn fit_text_fits_the_selection_and_comes_off_again() {
        let mut s = Session::new(wordcraft_doc::Document::from_text("before WXYZ after"));
        let fit = |s: &Session, off| s.doc.para_at(&wordcraft_doc::Pos::body(0, off)).unwrap().props_of_char(off).fit_text;
        s.run("select.text", &json!({"text": "WX"})).unwrap();
        s.run("format.fitText", &json!({"width": 72})).unwrap();
        s.run("select.text", &json!({"text": "YZ"})).unwrap();
        s.run("format.fitText", &json!({"width": 72})).unwrap();
        let (first, second) = (fit(&s, 7).expect("WX is fitted"), fit(&s, 9).expect("YZ is fitted"));
        assert_eq!(fit(&s, 0), None, "only the selection");
        assert!(first.width > 0.0 && first.width == second.width);
        assert!(!first.joins(&second), "two fittings are two regions: {first:?} {second:?}");

        let back = wordcraft_docx::read(&wordcraft_docx::write(&s.doc).unwrap()).unwrap();
        assert_eq!(back.para_at(&wordcraft_doc::Pos::body(0, 7)).unwrap().props_of_char(7).fit_text, Some(first));

        assert!(s.run("format.fitText", &json!({"width": 0})).is_err());
        assert!(s.run("format.fitText", &json!({"width": 99999})).is_err());
        assert!(s.run("format.fitText", &json!({})).is_err(), "no width");
        s.run("format.fitText", &json!({"remove": true})).unwrap();
        assert_eq!(fit(&s, 9), None);
        s.run("select.text", &json!({"text": "WX"})).unwrap();
        s.run("caret.left", &json!({})).unwrap();
        s.run("caret.right", &json!({})).unwrap();
        assert_eq!(s.run("format.fitText", &json!({})).unwrap(), json!({"width": 72.0}));
    }

    /// Combine Characters puts the selection in one field that reads back its text at half the size, refuses more
    /// than six characters, and Remove gives the text back at its size.
    #[test]
    fn combine_characters_puts_the_selection_in_one_cell_and_remove_gives_it_back() {
        let mut s = Session::new(wordcraft_doc::Document::from_text("before ABCD after"));
        s.run("select.all", &json!({})).unwrap();
        s.run("format.size", &json!({"size": 12})).unwrap();
        s.run("select.text", &json!({"text": "ABCD"})).unwrap();
        s.run("format.combineCharacters", &json!({})).unwrap();
        assert!(!s.doc.body[0].as_para().unwrap().text.contains("ABCD"), "the text went into the field");
        s.run("caret.right", &json!({})).unwrap();
        assert_eq!(s.run("format.combineCharacters", &json!({})).unwrap(), json!({"text": "ABCD", "size": 6.0}));
        assert!(s.run("format.combineCharacters", &json!({"text": "ABCDEFG"})).is_err(), "seven is too many");
        s.run("format.combineCharacters", &json!({"remove": true})).unwrap();
        assert_eq!(combined_at(&s), None);
        let para = s.doc.body[0].as_para().unwrap();
        assert!(para.text.contains("ABCD"), "{:?}", para.text);
        assert_eq!(para.props_of_char(para.text.find("ABCD").unwrap()).size, Some(12.0));
    }
}
