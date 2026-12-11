//! Layout › Position › More Layout Options (also Wrap Text's menu): the selected picture or shape's position across
//! and down (aligned, or at a distance, each measured from the page, margin, column, paragraph…), its text wrapping
//! and distance from text, and its size. OK runs `arrange.wrap`, `arrange.layout` and `arrange.bounds`.

use egui::Context;
use serde_json::{Value, json};

use craft::ui::contract::Bind;
use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind};
use craft::ui::runtime::env::Label;

use super::host::Settle;
use super::simple_forms::{open_hosted, settle_with};
use crate::WordApp;

/// The dialog's key.
pub(crate) const KEY: &str = "advancedLayout";

fn choices(items: &[(&str, &str)]) -> Vec<(String, Label)> {
    items.iter().map(|(key, label)| (key.to_string(), Label::from(label.to_string()))).collect()
}

/// Opens the dialog on the selected object's layout; `None` with no picture or shape selected.
pub(crate) fn open(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> Option<DialogId> {
    let now = wordcraft_engine::cmd::objects::layout_of(&app.session)?;
    let text = |path: &[&str], default: &str| path.iter().try_fold(&now, |v, k| v.get(*k)).and_then(Value::as_str).unwrap_or(default).to_string();
    let number = |path: &[&str]| path.iter().try_fold(&now, |v, k| v.get(*k)).and_then(Value::as_f64).filter(|n| n.is_finite()).unwrap_or(0.0);
    let h_align = now["horizontal"]["align"].as_str().map(str::to_string);
    let v_align = now["vertical"]["align"].as_str().map(str::to_string);
    let fields = DialogFields::from_pairs([
        ("hMode", FieldValue::from(if h_align.is_some() { "align" } else { "absolute" })),
        ("hAlign", FieldValue::from(h_align.unwrap_or_else(|| "left".into()))),
        ("x", FieldValue::from(number(&["horizontal", "x"]))),
        ("hFrom", FieldValue::from(text(&["horizontal", "from"], "column"))),
        ("vMode", FieldValue::from(if v_align.is_some() { "align" } else { "absolute" })),
        ("vAlign", FieldValue::from(v_align.unwrap_or_else(|| "top".into()))),
        ("y", FieldValue::from(number(&["vertical", "y"]))),
        ("vFrom", FieldValue::from(text(&["vertical", "from"], "paragraph"))),
        ("wrap", FieldValue::from(text(&["wrap"], "inline"))),
        ("distTop", FieldValue::from(number(&["distance", "top"]))),
        ("distBottom", FieldValue::from(number(&["distance", "bottom"]))),
        ("distSides", FieldValue::from(number(&["distance", "sides"]))),
        ("width", FieldValue::from(number(&["width"]))),
        ("height", FieldValue::from(number(&["height"]))),
    ]);
    let units = crate::options::lengths(app.session.units());
    let dialog = HostedParamDialog::new(ctx, KEY, fields, move |fields| {
        let length = |key: &str, label: &str, min: f64, max: f64| {
            Param::number(key, label.to_string(), 0.0, units.shown.step(), 2).bounds(Some(min), Some(max)).length(units)
        };
        let modes = || choices(&[("align", crate::tl!("Alignment")), ("absolute", crate::tl!("Absolute position"))]);
        let wraps: Vec<(String, Label)> =
            crate::ribbon::arrange::WRAP_STYLES.iter().map(|(label, _, key)| (key.to_string(), Label::from(crate::tl!(label).to_string()))).collect();
        // Distance from text means nothing for an object in the line or over or under the text.
        let wraps_text = ["square", "tight", "through", "topAndBottom"];
        let params = vec![
            Param::new("hMode", crate::tl!("Horizontal").to_string(), ParamKind::radio(modes(), Some("align".into()))),
            Param::new(
                "hAlign",
                crate::tl!("Alignment").to_string(),
                ParamKind::choice(
                    choices(&[("left", crate::tl!("Left")), ("center", crate::tl!("Centered")), ("right", crate::tl!("Right"))]),
                    Some("left".into()),
                ),
            )
            .enabled_when_in("hMode", ["align"]),
            length("x", crate::tl!("Absolute position"), -1584.0, 1584.0).enabled_when_in("hMode", ["absolute"]),
            Param::new(
                "hFrom",
                crate::tl!("Relative to").to_string(),
                ParamKind::choice(
                    choices(&[
                        ("column", crate::tl!("Column")),
                        ("margin", crate::tl!("Margin")),
                        ("page", crate::tl!("Page")),
                        ("character", crate::tl!("Character")),
                        ("leftMargin", crate::tl!("Left Margin")),
                        ("rightMargin", crate::tl!("Right Margin")),
                    ]),
                    Some("column".into()),
                ),
            ),
            Param::new("vMode", crate::tl!("Vertical").to_string(), ParamKind::radio(modes(), Some("absolute".into()))),
            Param::new(
                "vAlign",
                crate::tl!("Alignment").to_string(),
                ParamKind::choice(
                    choices(&[("top", crate::tl!("Top")), ("center", crate::tl!("Centered")), ("bottom", crate::tl!("Bottom"))]),
                    Some("top".into()),
                ),
            )
            .enabled_when_in("vMode", ["align"]),
            length("y", crate::tl!("Absolute position"), -1584.0, 1584.0).enabled_when_in("vMode", ["absolute"]),
            Param::new(
                "vFrom",
                crate::tl!("Below").to_string(),
                ParamKind::choice(
                    choices(&[
                        ("paragraph", crate::tl!("Paragraph")),
                        ("margin", crate::tl!("Margin")),
                        ("page", crate::tl!("Page")),
                        ("line", crate::tl!("Line")),
                        ("topMargin", crate::tl!("Top Margin")),
                        ("bottomMargin", crate::tl!("Bottom Margin")),
                    ]),
                    Some("paragraph".into()),
                ),
            ),
            Param::new("wrap", crate::tl!("Wrapping style").to_string(), ParamKind::choice(wraps, Some("square".into()))),
            length("distTop", crate::tl!("Distance from text: top"), 0.0, 1584.0).enabled_when_in("wrap", wraps_text),
            length("distBottom", crate::tl!("Distance from text: bottom"), 0.0, 1584.0).enabled_when_in("wrap", wraps_text),
            length("distSides", crate::tl!("Distance from text: left and right"), 0.0, 1584.0).enabled_when_in("wrap", wraps_text),
            length("width", crate::tl!("Width"), 1.0, 1584.0),
            length("height", crate::tl!("Height"), 1.0, 1584.0),
        ];
        ParamDialog::command(KEY, crate::tl!("Layout").to_string(), params).values(Bind::bound(fields)).alt_resets(false)
    });
    Some(open_hosted(app, parent, dialog, settle))
}

fn settle(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        let f = &result.fields;
        let text = |k: &str, d: &str| f.text(k).unwrap_or(d).to_string();
        let length = |k: &str, min: f64| f.number(k).filter(|v| v.is_finite()).unwrap_or(0.0).clamp(min, 1584.0);
        let wrap = text("wrap", "square");
        app.run("arrange.wrap", json!({"wrap": wrap}))?;
        if wrap != "inline" {
            let horizontal = if text("hMode", "align") == "align" {
                json!({"align": text("hAlign", "left"), "from": text("hFrom", "column")})
            } else {
                json!({"x": length("x", -1584.0), "from": text("hFrom", "column")})
            };
            let vertical = if text("vMode", "absolute") == "align" {
                json!({"align": text("vAlign", "top"), "from": text("vFrom", "paragraph")})
            } else {
                json!({"y": length("y", -1584.0), "from": text("vFrom", "paragraph")})
            };
            let distance = json!({"top": length("distTop", 0.0), "bottom": length("distBottom", 0.0), "sides": length("distSides", 0.0)});
            app.run("arrange.layout", json!({"horizontal": horizontal, "vertical": vertical, "distance": distance}))?;
        }
        app.run("arrange.bounds", json!({"width": length("width", 1.0), "height": length("height", 1.0)})).map(|_| ())
    })
}
