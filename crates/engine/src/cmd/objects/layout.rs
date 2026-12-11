//! Layout › Position › More Layout Options (the Advanced Layout dialog): where a picture or shape sits, measured from
//! the page, margin, column or character across and the page, margin, paragraph or line down, or aligned within
//! one of them; and how far surrounding text keeps from it. Wrapping, size and rotation have their own commands.

use serde_json::{Value, json};
use wordcraft_doc::para::{Anchor, Float, FloatAlign, Wrap};

use super::arrange::MAX_OFFSET;
use super::select::{has_placeable, selected_or_text_box, with_float};
use crate::{CmdError, CmdResult, CommandSpec, Session, p};

pub(super) fn spec() -> CommandSpec {
    CommandSpec::new("arrange.layout", "More Layout Options", "Layout › Arrange › Position", layout)
        .params(
            r#"{"horizontal"?: {"align"?: "left|center|right|inside|outside" | "from"?: …, "x"?: pt (to the right of "from"), "from"?: "column|margin|page|character|leftMargin|rightMargin|insideMargin|outsideMargin"}, "vertical"?: {"align"?: "top|center|bottom|inside|outside", "y"?: pt (below "from"), "from"?: "paragraph|margin|page|line|topMargin|bottomMargin|insideMargin|outsideMargin"}, "distance"?: {"top"?: pt, "bottom"?: pt, "sides"?: pt (left and right)}} — an In Line with Text object starts wrapping Square. Without params: the selected object's layout in this shape, with its width and height"#,
        )
        .when(has_placeable)
}

const H_FROM: [(&str, Anchor); 8] = [
    ("column", Anchor::Column),
    ("margin", Anchor::Margin),
    ("page", Anchor::Page),
    ("character", Anchor::Character),
    ("leftMargin", Anchor::LeftMargin),
    ("rightMargin", Anchor::RightMargin),
    ("insideMargin", Anchor::InsideMargin),
    ("outsideMargin", Anchor::OutsideMargin),
];
const V_FROM: [(&str, Anchor); 8] = [
    ("paragraph", Anchor::Paragraph),
    ("margin", Anchor::Margin),
    ("page", Anchor::Page),
    ("line", Anchor::Line),
    ("topMargin", Anchor::TopMargin),
    ("bottomMargin", Anchor::BottomMargin),
    ("insideMargin", Anchor::InsideMargin),
    ("outsideMargin", Anchor::OutsideMargin),
];

/// The selected object's layout, in `arrange.layout`'s own shape; `None` with nothing placeable selected.
pub fn layout_of(s: &Session) -> Option<Value> {
    let (_, o) = selected_or_text_box(s)?;
    let (w, h, f) = o.frame()?;
    let name = |table: &[(&'static str, Anchor)], a: Anchor| table.iter().find(|(_, x)| *x == a).map(|(n, _)| *n).unwrap_or("margin");
    let side = |h: bool, a: Option<FloatAlign>| a.map(|a| a.ooxml(h));
    Some(json!({
        "wrap": f.wrap,
        "horizontal": {"align": side(true, f.h_align), "x": f.x, "from": name(&H_FROM, f.h_rel)},
        "vertical": {"align": side(false, f.v_align), "y": f.y, "from": name(&V_FROM, f.v_rel)},
        "distance": {"top": f.dist_top, "bottom": f.dist_bottom, "sides": f.dist},
        "width": w,
        "height": h,
    }))
}

/// One axis's settings: what it is measured from, its alignment (if aligned) and its offset (if not).
struct Axis {
    from: Option<Anchor>,
    align: Option<Option<FloatAlign>>,
    offset: Option<f32>,
}

fn axis(v: Option<&Value>, table: &[(&str, Anchor)], offset_key: &str) -> Result<Axis, CmdError> {
    let Some(v) = v.filter(|v| !v.is_null()) else { return Ok(Axis { from: None, align: None, offset: None }) };
    let from = match p::str(v, "from") {
        None => None,
        Some(name) => {
            Some(table.iter().find(|(n, _)| *n == name).map(|(_, a)| *a).ok_or_else(|| CmdError::Params(format!("unknown `from` {name:?}")))?)
        }
    };
    let offset = match v.get(offset_key).filter(|x| !x.is_null()) {
        None => None,
        Some(x) => {
            let n = x.as_f64().filter(|n| n.is_finite()).ok_or_else(|| CmdError::Params(format!("`{offset_key}` must be a number")))?;
            Some((n as f32).clamp(-MAX_OFFSET, MAX_OFFSET))
        }
    };
    let align = match p::str(v, "align") {
        Some(a) => Some(Some(FloatAlign::from_ooxml(a).ok_or_else(|| CmdError::Params(format!("unknown `align` {a:?}")))?)),
        // An offset given without an alignment places the object by the offset.
        None if offset.is_some() => Some(None),
        None => None,
    };
    Ok(Axis { from, align, offset })
}

fn distance(v: &Value, key: &str) -> Result<Option<f32>, CmdError> {
    match v.get("distance").and_then(|d| d.get(key)).filter(|x| !x.is_null()) {
        None => Ok(None),
        Some(x) => {
            let n =
                x.as_f64().filter(|n| n.is_finite() && *n >= 0.0).ok_or_else(|| CmdError::Params(format!("distance `{key}` must be 0 or more")))?;
            Ok(Some((n as f32).min(1584.0)))
        }
    }
}

fn layout(s: &mut Session, v: &Value) -> CmdResult {
    let h = axis(v.get("horizontal"), &H_FROM, "x")?;
    let vert = axis(v.get("vertical"), &V_FROM, "y")?;
    let (top, bottom, sides) = (distance(v, "top")?, distance(v, "bottom")?, distance(v, "sides")?);
    let nothing = [h.from.is_none(), h.align.is_none(), vert.from.is_none(), vert.align.is_none(), top.is_none(), bottom.is_none(), sides.is_none()];
    if nothing.iter().all(|x| *x) {
        return layout_of(s).ok_or_else(|| CmdError::Disabled("no picture or shape selected".into()));
    }
    with_float(s, |f: &mut Float| {
        let placed = h.from.is_some() || h.align.is_some() || vert.from.is_some() || vert.align.is_some();
        if placed && f.wrap == Wrap::Inline {
            f.wrap = Wrap::Square;
        }
        if let Some(a) = h.from {
            f.h_rel = a;
        }
        if let Some(a) = h.align {
            f.h_align = a;
        }
        if let Some(x) = h.offset {
            f.x = x;
        }
        if let Some(a) = vert.from {
            f.v_rel = a;
        }
        if let Some(a) = vert.align {
            f.v_align = a;
        }
        if let Some(y) = vert.offset {
            f.y = y;
        }
        if let Some(d) = top {
            f.dist_top = d;
        }
        if let Some(d) = bottom {
            f.dist_bottom = d;
        }
        if let Some(d) = sides {
            f.dist = d;
        }
    })?;
    layout_of(s).ok_or_else(|| CmdError::Failed("the object went away".into()))
}
