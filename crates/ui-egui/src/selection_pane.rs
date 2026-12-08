//! The Selection Pane (Home › Editing › Select, Layout › Arrange): the document's pictures and shapes by name. Clicking
//! a name selects the object (Ctrl+click adds it to the selection); the eye shows or hides a floating one. Double-click
//! a name (or press F2 on it) to rename it in place: Enter keeps the new name, Escape the old one. The list is in stacking
//! order, topmost first (those in front of the text, then in line with it, then behind it); Bring Forward and
//! Send Backward move the selected object, and its row, one step up or down it.

use craft::behavior::IconId;
use craft::ui::buttons::{Button, IconButton, ToggleButton};
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _, clicked};
use craft::ui::display::Text;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::focus::FocusRequest;
use craft::ui::text::TextField;
use egui::Ui;
use serde_json::{Value, json};

use crate::WordApp;

/// Objects listed before the rest are left out: a hostile file can hold many thousands.
const SHOWN: usize = 500;

/// A name being edited in place: the object's Selection Pane index and the typed text.
#[derive(Clone, Default)]
struct Rename {
    index: usize,
    text: String,
    /// The field has taken the focus.
    focused: bool,
}

/// The pane's in-place editing between passes: the name being edited, and the row that takes the focus back once
/// an edit ends.
#[derive(Clone, Default)]
struct Editing {
    rename: Option<Rename>,
    refocus: Option<usize>,
}

fn editing_id() -> egui::Id {
    egui::Id::unique("wordcraft.selectionPane.editing")
}

pub(crate) fn show(app: &mut WordApp, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let objects = app.session.run("arrange.selectionPane", &json!({})).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
    let picked: Vec<Value> = wordcraft_engine::cmd::objects::picked_objects(&app.session).iter().map(wordcraft_engine::cmd::pos_json).collect();
    let floating = objects.iter().any(|o| o["inline"] != json!(true));
    let Editing { mut rename, refocus } = ctx.data(|d| d.get_temp::<Editing>(editing_id())).unwrap_or_default();
    if rename.as_ref().is_some_and(|r| r.index >= objects.len().min(SHOWN)) {
        rename = None;
    }
    let mut next_focus = None;
    Stack::new().fill_width().show(ui, |ui, _| {
        Row::new().wrap(true).show(ui, |ui, _| {
            for (label, value) in [("Show All", true), ("Hide All", false)] {
                if Button::new(tl!(label).to_owned()).enabled(floating).show(ui).clicked() {
                    let _ = app.run("arrange.showObject", json!({"value": value}));
                }
            }
            // Reorder with the ribbon's own stacking commands, on the one selected object.
            for (label, id) in [("Bring Forward", "arrange.bringForward"), ("Send Backward", "arrange.sendBackward")] {
                let enabled = picked.len() == 1 && app.session.why_disabled(id).is_none();
                if Button::new(tl!(label).to_owned()).enabled(enabled).show(ui).clicked()
                    && let Ok(r) = app.run(id, json!({}))
                {
                    // The row moves away from the button: say where it went.
                    let (place, of) = (r["place"].as_u64().unwrap_or(0).to_string(), r["of"].as_u64().unwrap_or(0).to_string());
                    let msg = if r["moved"] == json!(true) {
                        crate::i18n::fmt(tl!("Now {place} of {count} in the stacking order"), &[("place", &place), ("count", &of)])
                    } else {
                        crate::i18n::fmt(tl!("Already {place} of {count} in the stacking order"), &[("place", &place), ("count", &of)])
                    };
                    app.status(msg);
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
            Row::new().id_salt(("selectionPaneRow", i)).show(ui, |ui, _| {
                let (eye, label) = if hidden { ("eyeHidden", tl!("Show")) } else { ("eye", tl!("Hide")) };
                let out =
                    IconButton::new(IconSpec::svg(IconId::new(eye))).label(format!("{label} {name}")).enabled(o["inline"] != json!(true)).show(ui);
                if out.clicked() {
                    let _ = app.run("arrange.showObject", json!({"index": i}));
                }
                if let Some(r) = rename.as_mut().filter(|r| r.index == i) {
                    let mut field =
                        TextField::new(tl!("Name"), Bind::bound(&mut r.text)).limit(wordcraft_doc::para::MAX_OBJECT_NAME).select_on_focus().submits();
                    if !r.focused {
                        field = field.request_focus(FocusRequest::Take);
                    }
                    let field = field.show(ui);
                    r.focused |= field.response.has_focus();
                    // Escape keeps the old name; Enter, or leaving the field, keeps the typed one.
                    let done = if field.escaped {
                        Some(false)
                    } else if field.submitted || (r.focused && field.text_lost_focus) {
                        Some(true)
                    } else {
                        None
                    };
                    if let Some(keep) = done {
                        if keep {
                            let _ = app.run("arrange.renameObject", json!({"index": i, "name": r.text}));
                        }
                        rename = None;
                        next_focus = Some(i);
                    }
                    return;
                }
                let mut row = ToggleButton::new(name.clone(), Bind::given(selected)).enabled(!hidden);
                if refocus == Some(i) {
                    row = row.request_focus(FocusRequest::Take);
                }
                let row = row.show(ui);
                let f2 = row.response.has_focus() && ui.input(|inp| inp.key_pressed(egui::Key::F2));
                if row.clicks >= 2 || f2 {
                    rename = Some(Rename { index: i, text: name.clone(), focused: false });
                } else if clicked(&row.response) {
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
    ctx.data_mut(|d| {
        if rename.is_none() && next_focus.is_none() {
            d.remove::<Editing>(editing_id());
        } else {
            d.insert_temp(editing_id(), Editing { rename, refocus: next_focus });
        }
    });
}
