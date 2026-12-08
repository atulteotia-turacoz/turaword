//! Ink Equation (Insert › Symbols, Equation › Tools) and Draw › Ink to Math: an equation written by
//! hand, turned into a real equation through `insert.equation`.
//!
//! WordCraft has no handwriting recogniser of its own. Recognition comes from a handwriting add-in,
//! reached through [`recognize`]; until one is installed that hook answers `None`, and the person
//! types (or corrects) the equation in linear format in the Math Input box instead. A command given
//! the linear text inserts it whether or not a recogniser exists, so scripts never depend on one.

use serde_json::{Value, json};

use super::draw::{delete_object, ink_on, lasso_selection};
use crate::{CmdError, CmdResult, CommandSpec, Session};

/// The refusal when strokes need reading and no add-in reads them.
pub const NO_RECOGNIZER: &str = "Handwriting recognition needs a handwriting add-in (Insert › Get Add-ins); type the equation in the box instead";

/// Most strokes one equation takes.
pub const MAX_STROKES: usize = 1_000;
/// Most points one stroke takes.
pub const MAX_STROKE_POINTS: usize = 5_000;
/// Longest linear-format text taken, bytes.
const MAX_TEXT: usize = 64 << 10;

/// Handwritten strokes: each a polyline of `[x, y]` points, in the order they were written. The
/// coordinates are in whatever space they were drawn in (dialog points, page points); only their
/// shape matters to a recogniser.
pub type Strokes = Vec<Vec<[f32; 2]>>;

/// The handwriting-recognition hook: the linear-format math (UnicodeMath) the strokes spell.
///
/// `None` means no recogniser is available (no handwriting add-in is installed or running); the
/// callers then refuse with [`NO_RECOGNIZER`] or ask for the text. `Some(Err(why))` is a recogniser
/// that failed or read nothing; `Some(Ok(linear))` is what it read. The add-in host is wired in
/// here: the first installed `handwriting` add-in reads the strokes (`recognize`, docs/addins.md).
pub fn recognize(s: &Session, strokes: &[Vec<[f32; 2]>]) -> Option<Result<String, String>> {
    let _ = s;
    let host = crate::addins::host()?;
    if crate::addins::with_capability(host.as_ref(), crate::addins::HANDWRITING).is_empty() {
        return None;
    }
    let params = serde_json::json!({"strokes": strokes});
    Some(crate::addins::call_capability(crate::addins::HANDWRITING, None, "recognize", &params).and_then(|(addin, v)| {
        v.get("text")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(|t| t.chars().take(4096).collect())
            .ok_or_else(|| format!("{} read no equation in the handwriting", addin.name))
    }))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("insert.inkEquation", "Ink Equation", "Insert › Symbols", ink_equation).params(
            r#"{"strokes"?: [[[x, y], …], …] (handwriting; read by a handwriting add-in), "text"?: string (the equation in linear format; inserted as given, whatever the strokes say)}  (neither: the window opens the Math Input box) → {"linear", "recognized": bool}"#,
        ),
        CommandSpec::new("draw.inkToMath", "Ink to Math", "Draw › Convert", ink_to_math).params(
            r#"{"text"?: string (the equation in linear format)}  (turns the lasso-selected ink strokes into an equation at the caret: read by a handwriting add-in, or given as `text`; without either the window opens the Math Input box with the strokes) → {"linear", "recognized": bool, "removed": n}"#,
        ),
    ]
}

/// The strokes in `v["strokes"]`: a list of point lists, each point two finite numbers.
pub fn strokes_param(v: &Value) -> Result<Option<Strokes>, CmdError> {
    let Some(list) = v.get("strokes").filter(|x| !x.is_null()) else { return Ok(None) };
    let bad = || CmdError::Params("`strokes` is a list of strokes, each a list of [x, y] points".into());
    let list = list.as_array().ok_or_else(bad)?;
    if list.len() > MAX_STROKES {
        return Err(CmdError::Params(format!("`strokes`: at most {MAX_STROKES} strokes")));
    }
    let mut out = Vec::with_capacity(list.len());
    for stroke in list {
        let pts = stroke.as_array().ok_or_else(bad)?;
        if pts.len() > MAX_STROKE_POINTS {
            return Err(CmdError::Params(format!("`strokes`: at most {MAX_STROKE_POINTS} points a stroke")));
        }
        let mut line = Vec::with_capacity(pts.len());
        for pt in pts {
            let xy = pt.as_array().filter(|a| a.len() == 2).ok_or_else(bad)?;
            let n = |i: usize| xy.get(i).and_then(Value::as_f64).filter(|f| f.is_finite()).map(|f| f as f32).ok_or_else(bad);
            line.push([n(0)?, n(1)?]);
        }
        if !line.is_empty() {
            out.push(line);
        }
    }
    Ok(Some(out))
}

/// The linear text in `v["text"]`, trimmed; `None` when absent or blank.
fn text_param(v: &Value) -> Result<Option<String>, CmdError> {
    let Some(t) = v.get("text").filter(|x| !x.is_null()) else { return Ok(None) };
    let t = t.as_str().ok_or_else(|| CmdError::Params("`text` is the equation in linear format".into()))?;
    if t.len() > MAX_TEXT {
        return Err(CmdError::Params("`text` is longer than 64 KB".into()));
    }
    let t = t.trim();
    Ok((!t.is_empty()).then(|| t.to_string()))
}

/// The equation for these strokes and text: the text when given, else what the recogniser reads.
/// `Ok((linear, recognized))`.
fn read(s: &Session, text: Option<String>, strokes: &[Vec<[f32; 2]>]) -> Result<(String, bool), CmdError> {
    if let Some(t) = text {
        return Ok((t, false));
    }
    if strokes.is_empty() {
        return Err(CmdError::Params("write the equation (`strokes`) or type it (`text`)".into()));
    }
    match recognize(s, strokes) {
        None => Err(CmdError::Failed(NO_RECOGNIZER.into())),
        Some(Err(why)) => Err(CmdError::Failed(format!("the handwriting wasn't recognised: {why}; type the equation in the box instead"))),
        Some(Ok(t)) if t.trim().is_empty() => Err(CmdError::Failed("the handwriting add-in read no equation; type it in the box instead".into())),
        Some(Ok(t)) => Ok((t.trim().to_string(), true)),
    }
}

/// Inserts `linear` at the caret as an equation, through `insert.equation`.
fn insert_linear(s: &mut Session, linear: &str) -> Result<(), CmdError> {
    // Part of this command's undo step, not one of its own.
    s.join_next_undo();
    s.run("insert.equation", &json!({"linear": linear, "edit": false})).map(|_| ())
}

fn ink_equation(s: &mut Session, v: &Value) -> CmdResult {
    let strokes = strokes_param(v)?;
    let text = text_param(v)?;
    if text.is_none() && strokes.as_ref().is_none_or(Vec::is_empty) {
        if strokes.is_some() {
            return Err(CmdError::Params("`strokes` holds no points: write the equation or type it (`text`)".into()));
        }
        // Nothing written or typed yet: the window opens the Math Input box.
        s.push_ui_request(json!({"open": "inkEquation"}));
        return Ok(json!({"opened": "inkEquation"}));
    }
    let (linear, recognized) = read(s, text, strokes.as_deref().unwrap_or_default())?;
    insert_linear(s, &linear)?;
    Ok(json!({"linear": linear, "recognized": recognized}))
}

/// The lasso-selected ink strokes: where each is, and its paths in page points.
fn selected_ink(s: &mut Session) -> Result<Vec<(wordcraft_doc::Pos, Strokes)>, CmdError> {
    let Some(sel) = lasso_selection(s).cloned() else {
        return Err(CmdError::Failed("select the handwritten equation with the lasso first (Draw › Lasso Select)".into()));
    };
    let layout = s.layout();
    let found: Vec<_> = ink_on(s, &layout, sel.page).into_iter().filter(|k| sel.items.contains(&k.pos)).map(|k| (k.pos.clone(), k.paths())).collect();
    if found.is_empty() {
        return Err(CmdError::Failed("the lasso selection holds no ink strokes".into()));
    }
    Ok(found)
}

fn ink_to_math(s: &mut Session, v: &Value) -> CmdResult {
    let text = text_param(v)?;
    let ink = selected_ink(s)?;
    let strokes: Strokes = ink.iter().flat_map(|(_, paths)| paths.iter().cloned()).collect();
    let (linear, recognized) = match read(s, text, &strokes) {
        Ok(r) => r,
        Err(e) => {
            // Nothing read the ink: the window opens the Math Input box with it, to type the equation.
            if recognize(s, &strokes).is_none() {
                s.push_ui_request(json!({"open": "inkEquation", "strokes": strokes, "fromLasso": true}));
            }
            return Err(e);
        }
    };
    // The strokes go (last first, so the earlier ones keep their place), then the equation goes in
    // at the caret.
    let mut at: Vec<_> = ink.into_iter().map(|(pos, _)| pos).collect();
    at.sort();
    at.dedup();
    for pos in at.iter().rev() {
        delete_object(s, pos)?;
    }
    s.view.draw.lasso = None;
    s.sel = crate::Selection::caret(s.sel.focus.clone());
    insert_linear(s, &linear)?;
    Ok(json!({"linear": linear, "recognized": recognized, "removed": at.len()}))
}

#[cfg(test)]
mod tests;
