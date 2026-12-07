//! The Selection Pane (Home › Editing › Select, Layout › Arrange): the document's pictures and shapes by name. Clicking
//! a name selects the object (Ctrl+click adds it to the selection); the eye shows or hides a floating one.

use craft::behavior::IconId;
use craft::ui::buttons::{Button, IconButton, ToggleButton};
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _, clicked};
use craft::ui::display::Text;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::primitives::IconSpec;
use egui::Ui;
use serde_json::{Value, json};

use crate::WordApp;

/// Objects listed before the rest are left out: a hostile file can hold many thousands.
const SHOWN: usize = 500;

pub(crate) fn show(app: &mut WordApp, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let objects = app.session.run("arrange.selectionPane", &json!({})).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
    let picked: Vec<Value> = wordcraft_engine::cmd::objects::picked_objects(&app.session).iter().map(wordcraft_engine::cmd::pos_json).collect();
    let floating = objects.iter().any(|o| o["inline"] != json!(true));
    Stack::new().fill_width().show(ui, |ui, _| {
        Row::new().wrap(true).show(ui, |ui, _| {
            for (label, value) in [("Show All", true), ("Hide All", false)] {
                if Button::new(tl!(label).to_owned()).enabled(floating).show(ui).clicked() {
                    let _ = app.run("arrange.showObject", json!({"value": value}));
                }
            }
        });
        if objects.is_empty() {
            Text::new(tl!("The document has no pictures or shapes.").to_owned()).show(ui);
            return;
        }
        for (i, o) in objects.iter().take(SHOWN).enumerate() {
            let name = o["name"].as_str().unwrap_or_default().to_owned();
            let hidden = o["hidden"].as_bool().unwrap_or(false);
            let selected = picked.contains(&o["pos"]);
            Row::new().show(ui, |ui, _| {
                let (eye, label) = if hidden { ("eyeHidden", tl!("Show")) } else { ("eye", tl!("Hide")) };
                let out =
                    IconButton::new(IconSpec::svg(IconId::new(eye))).label(format!("{label} {name}")).enabled(o["inline"] != json!(true)).show(ui);
                if out.clicked() {
                    let _ = app.run("arrange.showObject", json!({"index": i}));
                }
                let row = ToggleButton::new(name.clone(), Bind::given(selected)).enabled(!hidden).show(ui);
                if clicked(&row.response) {
                    let add = ui.input(|i| i.modifiers.command) && !picked.is_empty();
                    let _ = app.run(if add { "select.addObject" } else { "select.objects" }, json!({"index": i}));
                    app.canvas.focus_page(&ctx);
                }
            });
        }
        if objects.len() > SHOWN {
            Text::new(crate::i18n::fmt(tl!("{count} more objects are not listed."), &[("count", &(objects.len() - SHOWN).to_string())])).show(ui);
        }
    });
}
