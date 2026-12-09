//! The small parameter dialogs: Rename Document, Insert Table, Watermark, Field Code / Edit Field Code, Cell Margins,
//! Signature Line, Save as Quick Part, Greeting Line, Address Block, Adjust List Indents, Mark Table of Contents
//! Entry, Mark Citation, Table of Authorities, Set Numbering Value, Document Property, Define New Number Format, Two
//! Lines in One and Combine Characters.
//! Each is a hosted parameter dialog with a held OK: OK files the values, `settle` runs the command and answers the
//! refusal (shown under the rows) or acceptance.

use egui::Context;
use serde_json::{Value, json};

use craft::ui::contract::Bind;
use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::Label;

use super::host::{DialogHooks, Settle, open_with};
use crate::WordApp;

/// Opens the dialog `name` when it is one of this file's. An unavailable dialog (Edit Field Code without a field, Cell
/// Margins outside a table) opens nothing. The context only recalls a dialog's remembered values
/// (`HostedParamDialog::new`); before the window's first frame there is none, and a bare context recalls nothing, so
/// the dialog still opens for the user who asked (as production's did).
pub(crate) fn open(app: &mut WordApp, name: &str, _params: &Value, parent: Option<DialogId>) -> Option<DialogId> {
    let ctx = app.ctx.clone().unwrap_or_default();
    match name {
        "renameDocument" => Some(open_rename(app, &ctx, parent)),
        "insertTable" => Some(open_insert_table(app, &ctx, parent)),
        "watermark" => Some(open_watermark(app, &ctx, parent)),
        "fieldCode" => Some(open_field_code(app, &ctx, parent, None)),
        "editFieldCode" => {
            let field = wordcraft_engine::cmd::fields::selected(&app.session).into_iter().next()?;
            Some(open_field_code(app, &ctx, parent, Some(field.instr.clone())))
        }
        "tableCellMargins" => open_cell_margins(app, &ctx, parent),
        "signatureLine" => Some(open_signature_line(app, &ctx, parent)),
        "insertVideo" => Some(open_insert_video(app, &ctx, parent)),
        "saveQuickPart" => open_save_quick_part(app, &ctx, parent),
        "greetingLine" => Some(open_greeting_line(app, &ctx, parent)),
        "addressBlock" => Some(open_address_block(app, &ctx, parent)),
        "adjustListIndents" => open_list_indents(app, &ctx, parent),
        "markTocEntry" => Some(open_mark_toc_entry(app, &ctx, parent)),
        "markCitation" => Some(open_mark_citation(app, &ctx, parent)),
        "tableOfAuthorities" => Some(open_table_of_authorities(app, &ctx, parent)),
        "setNumberingValue" => open_numbering_value(app, &ctx, parent),
        "docProperty" => Some(open_doc_property(app, &ctx, parent)),
        "defineNumber" => Some(open_define_number(app, &ctx, parent)),
        "twoLinesInOne" => open_two_lines(app, &ctx, parent),
        "combineCharacters" => open_combine(app, &ctx, parent),
        "fitText" => open_fit_text(app, &ctx, parent),
        "gridSettings" => Some(open_grid_settings(app, &ctx, parent)),
        "defaultPaste" => Some(open_default_paste(app, &ctx, parent)),
        "fillEffects" => Some(open_fill_effects(app, &ctx, parent)),
        _ => None,
    }
}

/// Takes the filed OK of the hosted dialog `id`, runs `run` on its values and answers the dialog with the result. The
/// hook is spent once the dialog is gone; a pass without a filed OK, and a refused one, keep it.
pub(super) fn settle_with(app: &mut WordApp, id: DialogId, run: impl FnOnce(&mut WordApp, &ParamResult) -> Result<(), String>) -> Settle {
    let Some(dialog) = app.dialog_host.get_mut_by_id::<HostedParamDialog>(id) else {
        return Settle::Done;
    };
    let Some(result) = dialog.take_ok() else {
        return Settle::Keep;
    };
    let answer = run(app, &result).map_err(Label::from);
    if let Some(dialog) = app.dialog_host.get_mut_by_id::<HostedParamDialog>(id) {
        dialog.answer_ok(answer);
    }
    Settle::Keep
}

pub(super) fn open_hosted(
    app: &mut WordApp,
    parent: Option<DialogId>,
    dialog: HostedParamDialog,
    settle: fn(&mut WordApp, &Context, DialogId) -> Settle,
) -> DialogId {
    open_with(app, parent, dialog.held_ok(), DialogHooks { prepare: None, settle })
}

fn open_rename(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> DialogId {
    let fields = DialogFields::from_pairs([("name", app.title_stem())]);
    let dialog = HostedParamDialog::new(ctx, "renameDocument", fields, |fields| {
        let params = vec![Param::new("name", tl!("Document name").to_string(), ParamKind::text("")).max_chars(200)];
        ParamDialog::command("renameDocument", tl!("Rename Document").to_string(), params)
            .ok_label(Label::from(tl!("Rename")))
            .values(Bind::bound(fields))
            .alt_resets(false)
    });
    open_hosted(app, parent, dialog, settle_rename)
}

fn settle_rename(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        let name = result.fields.text("name").unwrap_or_default().trim().to_string();
        // An unsaved document would otherwise take the name "Document1" from `file.rename`.
        if name == app.title_stem() {
            return Ok(());
        }
        app.run("file.rename", json!({"name": name})).map(|_| ())
    })
}

fn open_insert_table(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> DialogId {
    let fields = DialogFields::from_pairs([("cols", 5_i64), ("rows", 2_i64)]);
    let dialog = HostedParamDialog::new(ctx, "insertTable", fields, |fields| {
        let params = vec![
            Param::new("cols", tl!("Number of columns").to_string(), ParamKind::int(Some(1), Some(63), 5)),
            Param::new("rows", tl!("Number of rows").to_string(), ParamKind::int(Some(1), Some(1000), 2)),
        ];
        ParamDialog::command("insertTable", tl!("Insert Table").to_string(), params).values(Bind::bound(fields)).alt_resets(false)
    });
    open_hosted(app, parent, dialog, settle_insert_table)
}

fn settle_insert_table(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        let rows = result.fields.int("rows").unwrap_or(2);
        let cols = result.fields.int("cols").unwrap_or(5);
        app.run("insert.table", json!({"rows": rows, "cols": cols})).map(|_| ())
    })
}

fn open_watermark(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> DialogId {
    let fields = DialogFields::from_pairs([("text", "CONFIDENTIAL"), ("layout", "diagonal")]);
    let dialog = HostedParamDialog::new(ctx, "watermark", fields, |fields| {
        let layout = vec![
            ("diagonal".to_string(), Label::from(tl!("Diagonal").to_string())),
            ("horizontal".to_string(), Label::from(tl!("Horizontal").to_string())),
        ];
        let params = vec![
            // The old dialog's text field was about 280 pt wide, wider than the field length: some 38 characters.
            Param::new("text", tl!("Text").to_string(), ParamKind::text("CONFIDENTIAL")).max_chars(200).field_chars(38),
            // The old dialog shows the two layouts side by side under the text, with no caption.
            Param::new("layout", tl!("Layout").to_string(), ParamKind::radio(layout, Some("diagonal".into()))).options_in_row(),
        ];
        ParamDialog::command("watermark", tl!("Custom Watermark").to_string(), params).values(Bind::bound(fields)).alt_resets(false)
    });
    open_hosted(app, parent, dialog, settle_watermark)
}

fn settle_watermark(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        let text = result.fields.text("text").unwrap_or_default().to_string();
        let diagonal = result.fields.text("layout") != Some("horizontal");
        app.run("design.watermark", json!({"text": text, "diagonal": diagonal})).map(|_| ())
    })
}

/// Insert › Signature Line: the name and title printed under the line. `insert.signatureLine` takes nothing more, so
/// the dialog asks for nothing more: WordCraft does not sign documents.
fn open_signature_line(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> DialogId {
    let fields = DialogFields::from_pairs([("signer", ""), ("title", "")]);
    let dialog = HostedParamDialog::new(ctx, "signatureLine", fields, |fields| {
        let params = vec![
            Param::new("signer", tl!("Signer's name").to_string(), ParamKind::text("")).max_chars(200).field_chars(38),
            Param::new("title", tl!("Signer's title").to_string(), ParamKind::text("")).max_chars(200).field_chars(38),
        ];
        ParamDialog::command("signatureLine", tl!("Signature Line").to_string(), params)
            .ok_label(Label::from(tl!("Insert")))
            .values(Bind::bound(fields))
            .alt_resets(false)
    });
    open_hosted(app, parent, dialog, settle_signature_line)
}

fn settle_signature_line(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        let signer = result.fields.text("signer").unwrap_or_default().trim().to_string();
        let title = result.fields.text("title").unwrap_or_default().trim().to_string();
        app.run("insert.signatureLine", json!({"signer": signer, "title": title})).map(|_| ())
    })
}

/// Insert › Media › Online Video: the video's address or its embed code, and a title for the picture. WordCraft has
/// no web view, so the note says where the video plays: in the browser, from the picture's link.
fn open_insert_video(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> DialogId {
    let fields = DialogFields::from_pairs([("source", ""), ("title", "")]);
    let dialog = HostedParamDialog::new(ctx, "insertVideo", fields, |fields| {
        let ready = fields.text("source").is_some_and(|s| !s.trim().is_empty());
        let params = vec![
            Param::new("source", tl!("Video address or embed code").to_string(), ParamKind::text(""))
                .max_chars(wordcraft_engine::cmd::insert::MAX_VIDEO_URL * 4)
                .field_chars(48),
            Param::new("title", tl!("Title (optional)").to_string(), ParamKind::text("")).max_chars(255).field_chars(48),
        ];
        ParamDialog::command("insertVideo", tl!("Online Video").to_string(), params)
            .ok_label(Label::from(tl!("Insert")))
            .ok_enabled(ready)
            .footer_note(Label::from(tl!(
                "WordCraft can't play video inside the document. It inserts a picture linked to the video: Ctrl+click it (⌘+click on a Mac) to watch in your browser."
            )))
            .values(Bind::bound(fields))
            .alt_resets(false)
    });
    open_hosted(app, parent, dialog, settle_insert_video)
}

fn settle_insert_video(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        let source = result.fields.text("source").unwrap_or_default().trim().to_string();
        let title = result.fields.text("title").unwrap_or_default().trim().to_string();
        if source.is_empty() {
            return Err(tl!("Type the video's address or paste its embed code.").to_string());
        }
        // An embed code is markup (`<iframe …>`); anything else is the address.
        let key = if source.starts_with('<') { "embed" } else { "url" };
        let mut params = json!({ key: source });
        if !title.is_empty() {
            params["title"] = json!(title);
        }
        app.run("insert.video", params).map(|_| ())
    })
}

/// The name a new Quick Part is offered: the selection's first few words, as Word offers.
fn quick_part_name(selected: &str) -> String {
    let line = selected.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    line.split_whitespace().take(5).collect::<Vec<_>>().join(" ").chars().take(50).collect()
}

/// Insert › Quick Parts › Save Selection as a Quick Part: a name, the gallery (Quick Parts or AutoText) and where it is
/// kept, the document's file or this session only (gone when WordCraft closes; no template keeps it). Nothing opens
/// without a selection, since there is nothing to save.
fn open_save_quick_part(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> Option<DialogId> {
    if app.session.sel.is_collapsed() {
        return None;
    }
    let name = quick_part_name(&app.session.selected_text());
    let fields = DialogFields::from_pairs([("name", name.as_str()), ("gallery", "quickParts"), ("in", "document")]);
    let dialog = HostedParamDialog::new(ctx, "saveQuickPart", fields, |fields| {
        let ready = fields.text("name").is_some_and(|n| !n.trim().is_empty());
        let galleries = vec![
            ("quickParts".to_string(), Label::from(tl!("Quick Parts").to_string())),
            ("autoText".to_string(), Label::from(tl!("AutoText").to_string())),
        ];
        let places = vec![
            ("document".to_string(), Label::from(tl!("This document (kept in its file)").to_string())),
            ("session".to_string(), Label::from(tl!("This session only (gone when WordCraft closes)").to_string())),
        ];
        let params = vec![
            Param::new("name", tl!("Name").to_string(), ParamKind::text("")).max_chars(200).field_chars(38),
            Param::new("gallery", tl!("Gallery").to_string(), ParamKind::radio(galleries, Some("quickParts".into()))),
            Param::new("in", tl!("Save in").to_string(), ParamKind::radio(places, Some("document".into()))),
        ];
        ParamDialog::command("saveQuickPart", tl!("Save as Quick Part").to_string(), params)
            .ok_label(Label::from(tl!("Save")))
            .ok_enabled(ready)
            .values(Bind::bound(fields))
            .alt_resets(false)
    });
    Some(open_hosted(app, parent, dialog, settle_save_quick_part))
}

fn settle_save_quick_part(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        let name = result.fields.text("name").unwrap_or_default().trim().to_string();
        if name.is_empty() {
            return Err(tl!("A Quick Part needs a name.").to_string());
        }
        let command = if result.fields.text("gallery") == Some("autoText") { "insert.autoText" } else { "insert.quickParts" };
        let params = if result.fields.text("in") == Some("session") { json!({"save": name}) } else { json!({"save": name, "in": "document"}) };
        app.run(command, params).map(|_| ())
    })
}

/// Mailings › Greeting Line: the salutation, how the name is written, the punctuation after it and the line for a
/// record without a name. OK inserts the field with them (`mailings.greetingLine`).
fn open_greeting_line(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> DialogId {
    // The greeting's own words start in the interface language: they go into the letter as typed.
    let fields = DialogFields::from_pairs([
        ("salutation", tl!("Dear").to_string()),
        ("name", "full".to_string()),
        ("punctuation", ",".to_string()),
        ("fallback", tl!("Dear Sir or Madam,").to_string()),
    ]);
    let dialog = HostedParamDialog::new(ctx, "greetingLine", fields, |fields| {
        let names = vec![
            ("first".to_string(), Label::from(tl!("First name (Ann)").to_string())),
            ("full".to_string(), Label::from(tl!("First and last name (Ann Lee)").to_string())),
            ("titleLast".to_string(), Label::from(tl!("Title and last name (Ms. Lee)").to_string())),
            ("titleFull".to_string(), Label::from(tl!("Title and full name (Ms. Ann Lee)").to_string())),
        ];
        let marks = vec![
            (",".to_string(), Label::from(tl!("Comma").to_string())),
            (":".to_string(), Label::from(tl!("Colon").to_string())),
            (String::new(), Label::from(tl!("None").to_string())),
        ];
        let params = vec![
            Param::new("salutation", tl!("Salutation").to_string(), ParamKind::text(tl!("Dear").to_string())).max_chars(60).field_chars(20),
            Param::new("name", tl!("Name format").to_string(), ParamKind::radio(names, Some("full".into()))),
            Param::new("punctuation", tl!("After the name").to_string(), ParamKind::radio(marks, Some(",".into()))).options_in_row(),
            Param::new("fallback", tl!("For a recipient without a name").to_string(), ParamKind::text(tl!("Dear Sir or Madam,").to_string()))
                .max_chars(200)
                .field_chars(38),
        ];
        ParamDialog::command("greetingLine", tl!("Greeting Line").to_string(), params).values(Bind::bound(fields)).alt_resets(false)
    });
    open_hosted(app, parent, dialog, settle_greeting_line)
}

fn settle_greeting_line(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        let text = |key: &str| result.fields.text(key).unwrap_or_default().to_string();
        let params = json!({
            "salutation": text("salutation").trim(),
            "name": text("name"),
            "punctuation": text("punctuation"),
            "fallback": text("fallback").trim(),
        });
        app.run("mailings.greetingLine", params).map(|_| ())
    })
}

/// Mailings › Address Block: whether the recipient's country goes in the block. OK inserts the field with it
/// (`mailings.addressBlock`). The block's lines and their order are fixed: name, company, street, city line, country.
fn open_address_block(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> DialogId {
    let fields = DialogFields::from_pairs([("country", "always"), ("except", "")]);
    let dialog = HostedParamDialog::new(ctx, "addressBlock", fields, |fields| {
        let except = fields.text("country") == Some("except");
        let ready = !except || fields.text("except").is_some_and(|c| !c.trim().is_empty());
        let choices = vec![
            ("always".to_string(), Label::from(tl!("Always include the country or region").to_string())),
            ("never".to_string(), Label::from(tl!("Never include the country or region").to_string())),
            ("except".to_string(), Label::from(tl!("Include it except for this one:").to_string())),
        ];
        let params = vec![
            Param::new("country", tl!("Country or region").to_string(), ParamKind::radio(choices, Some("always".into()))),
            Param::new("except", tl!("Country or region to leave out").to_string(), ParamKind::text("")).max_chars(100).field_chars(30),
        ];
        ParamDialog::command("addressBlock", tl!("Address Block").to_string(), params).ok_enabled(ready).values(Bind::bound(fields)).alt_resets(false)
    });
    open_hosted(app, parent, dialog, settle_address_block)
}

fn settle_address_block(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        let country = result.fields.text("country").unwrap_or("always").to_string();
        let except = result.fields.text("except").unwrap_or_default().trim().to_string();
        let params = if country == "except" { json!({"country": country, "except": except}) } else { json!({"country": country}) };
        app.run("mailings.addressBlock", params).map(|_| ())
    })
}

/// The caret's list and level, and that level's number position, text indent, what follows the number and its tab
/// stop, all in points; `None` outside a list.
fn caret_list_level(app: &WordApp) -> Option<(u32, usize, Value)> {
    let s = &app.session;
    let para = s.doc.para_at(&s.sel.focus)?;
    let at = para.props.numbering.or_else(|| s.doc.styles.resolve_para(&para.props).numbering).filter(|n| n.num != 0)?;
    let level = usize::from(at.level).min(8);
    let levels = wordcraft_engine::cmd::lists::levels_of(s, at.num)?;
    Some((at.num, level, wordcraft_engine::cmd::lists::level_json(levels.get(level)?)))
}

/// Adjust List Indents (the list item's right-click menu): where the caret's list level puts its number and its text,
/// what follows the number, and the tab stop after it. OK changes the level for the whole list, every item at that
/// level following (`list.define` on the list in place). Outside a list nothing opens.
fn open_list_indents(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> Option<DialogId> {
    let (_, _, level) = caret_list_level(app)?;
    let pt = |key: &str| level.get(key).and_then(Value::as_f64).filter(|v| v.is_finite()).unwrap_or(0.0).clamp(-720.0, 1584.0);
    let tab = level.get("tabAt").and_then(Value::as_f64).filter(|v| v.is_finite());
    let follow = level.get("follow").and_then(Value::as_str).unwrap_or("tab").to_string();
    let fields = DialogFields::from_pairs([
        ("alignedAt", FieldValue::from(pt("alignedAt"))),
        ("indentAt", FieldValue::from(pt("indentAt"))),
        ("follow", FieldValue::from(follow)),
        ("addTab", FieldValue::from(tab.is_some())),
        ("tabAt", FieldValue::from(tab.unwrap_or_else(|| pt("indentAt")).clamp(0.0, 1584.0))),
    ]);
    let units = crate::options::lengths(app.session.units());
    let dialog = HostedParamDialog::new(ctx, "adjustListIndents", fields, move |fields| {
        let follows = vec![
            ("tab".to_string(), Label::from(tl!("Tab character").to_string())),
            ("space".to_string(), Label::from(tl!("Space").to_string())),
            ("nothing".to_string(), Label::from(tl!("Nothing").to_string())),
        ];
        let length = |key: &str, label: &str, min: f64| {
            Param::number(key, tl!(label).to_string(), 0.0, units.shown.step(), 2).bounds(Some(min), Some(1584.0)).length(units)
        };
        // Only a tab after the number stops at a tab stop; the stop's place counts only while it is added.
        let add_tab = Param::new("addTab", tl!("Add tab stop").to_string(), ParamKind::bool(false)).enabled_when_in("follow", ["tab"]);
        let tab_at = length("tabAt", "Tab stop at", 0.0).enabled_when_in("addTab", [true]);
        let params = vec![
            length("alignedAt", "Number position", -720.0),
            length("indentAt", "Text indent", -720.0),
            Param::new("follow", tl!("Follow number with").to_string(), ParamKind::radio(follows, Some("tab".into()))),
            add_tab,
            tab_at,
        ];
        ParamDialog::command("adjustListIndents", tl!("Adjust List Indents").to_string(), params).values(Bind::bound(fields)).alt_resets(false)
    });
    Some(open_hosted(app, parent, dialog, settle_list_indents))
}

fn settle_list_indents(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        let (num, level, _) = caret_list_level(app).ok_or_else(|| tl!("Put the caret in a list item first.").to_string())?;
        let length = |key: &str, min: f64| result.fields.number(key).filter(|v| v.is_finite()).unwrap_or(0.0).clamp(min, 1584.0);
        let follow = result.fields.text("follow").unwrap_or("tab").to_string();
        let tab = (follow == "tab" && result.fields.bool("addTab").unwrap_or(false)).then(|| length("tabAt", 0.0));
        let mut levels = vec![Value::Null; level + 1];
        levels[level] = json!({
            "alignedAt": length("alignedAt", -720.0),
            "indentAt": length("indentAt", -720.0),
            "follow": follow,
            "tabAt": tab,
        });
        app.run("list.define", json!({"num": num, "levels": levels, "apply": false})).map(|_| ())
    })
}

/// References › Mark Table of Contents Entry (Alt+Shift+O): the entry's text (the selection's to start with), its
/// level and the identifier of the table that lists it. A table of contents lists it when its options include table
/// entry fields.
fn open_mark_toc_entry(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> DialogId {
    let text: String = app.session.selected_text().split_whitespace().collect::<Vec<_>>().join(" ").chars().take(255).collect();
    let fields =
        DialogFields::from_pairs([("text", FieldValue::from(text)), ("level", FieldValue::from(1_i64)), ("identifier", FieldValue::from("C"))]);
    let dialog = HostedParamDialog::new(ctx, "markTocEntry", fields, |fields| {
        let ready = fields.text("text").is_some_and(|t| !t.trim().is_empty())
            && fields.text("identifier").is_some_and(|i| i.trim().len() == 1 && i.trim().chars().all(|c| c.is_ascii_alphabetic()));
        let params = vec![
            Param::new("text", tl!("Entry").to_string(), ParamKind::text("")).max_chars(255).field_chars(38),
            Param::new("level", tl!("Level").to_string(), ParamKind::int(Some(1), Some(9), 1)),
            Param::new("identifier", tl!("Table identifier").to_string(), ParamKind::text("C"))
                .max_chars(1)
                .field_chars(3)
                .hint(tl!("One letter: C for the table of contents; another letter for a separate table.").to_string()),
        ];
        ParamDialog::command("markTocEntry", tl!("Mark Table of Contents Entry").to_string(), params)
            .ok_label(Label::from(tl!("Mark")))
            .ok_enabled(ready)
            .values(Bind::bound(fields))
            .alt_resets(false)
    });
    open_hosted(app, parent, dialog, settle_mark_toc_entry)
}

fn settle_mark_toc_entry(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        let text = result.fields.text("text").unwrap_or_default().trim().to_string();
        let level = result.fields.int("level").unwrap_or(1).clamp(1, 9);
        let identifier = result.fields.text("identifier").unwrap_or("C").trim().to_string();
        app.run("references.markTocEntry", json!({"text": text, "level": level, "identifier": identifier})).map(|_| ())
    })
}

/// The Table of Authorities categories, numbered from 1 as the engine files them.
fn authority_categories() -> Vec<(String, Label)> {
    [tl!("Cases"), tl!("Statutes"), tl!("Other Authorities"), tl!("Rules"), tl!("Treatises"), tl!("Regulations"), tl!("Constitutional Provisions")]
        .into_iter()
        .enumerate()
        .map(|(i, name)| ((i + 1).to_string(), Label::from(name.to_string())))
        .collect()
}

/// References › Mark Citation (Alt+Shift+I): the long citation (the selection's to start with), a short form and the
/// category it is listed under.
fn open_mark_citation(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> DialogId {
    let text: String = app.session.selected_text().split_whitespace().collect::<Vec<_>>().join(" ").chars().take(255).collect();
    let fields =
        DialogFields::from_pairs([("entry", FieldValue::from(text.clone())), ("short", FieldValue::from(text)), ("category", FieldValue::from("1"))]);
    let dialog = HostedParamDialog::new(ctx, "markCitation", fields, |fields| {
        let ready = fields.text("entry").is_some_and(|t| !t.trim().is_empty());
        let params = vec![
            Param::new("entry", tl!("Long citation").to_string(), ParamKind::text("")).max_chars(255).field_chars(38),
            Param::new("short", tl!("Short citation").to_string(), ParamKind::text("")).max_chars(255).field_chars(38),
            Param::new("category", tl!("Category").to_string(), ParamKind::choice(authority_categories(), Some("1".into()))),
        ];
        ParamDialog::command("markCitation", tl!("Mark Citation").to_string(), params)
            .ok_label(Label::from(tl!("Mark")))
            .ok_enabled(ready)
            .values(Bind::bound(fields))
            .alt_resets(false)
    });
    open_hosted(app, parent, dialog, settle_mark_citation)
}

fn settle_mark_citation(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        let entry = result.fields.text("entry").unwrap_or_default().trim().to_string();
        let short = result.fields.text("short").unwrap_or_default().trim().to_string();
        let category = result.fields.text("category").and_then(|c| c.parse::<u64>().ok()).unwrap_or(1);
        app.run("references.markCitation", json!({"entry": entry, "short": short, "category": category})).map(|_| ())
    })
}

/// References › Insert Table of Authorities: which category it lists (or all of them) and whether an authority cited
/// on five or more pages reads "passim".
fn open_table_of_authorities(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> DialogId {
    let fields = DialogFields::from_pairs([("category", FieldValue::from("all")), ("passim", FieldValue::from(true))]);
    let dialog = HostedParamDialog::new(ctx, "tableOfAuthorities", fields, |fields| {
        let mut categories = vec![("all".to_string(), Label::from(tl!("All").to_string()))];
        categories.extend(authority_categories());
        let params = vec![
            Param::new("category", tl!("Category").to_string(), ParamKind::choice(categories, Some("all".into()))),
            Param::new("passim", tl!("Use passim for five or more pages").to_string(), ParamKind::bool(true)),
        ];
        ParamDialog::command("tableOfAuthorities", tl!("Table of Authorities").to_string(), params).values(Bind::bound(fields)).alt_resets(false)
    });
    open_hosted(app, parent, dialog, settle_table_of_authorities)
}

fn settle_table_of_authorities(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        let passim = result.fields.bool("passim").unwrap_or(true);
        let params = match result.fields.text("category").and_then(|c| c.parse::<u64>().ok()) {
            Some(c) => json!({"category": c, "passim": passim}),
            None => json!({"passim": passim}),
        };
        app.run("references.tableOfAuthorities", params).map(|_| ())
    })
}

/// Home › Numbering › Set Numbering Value (also a numbered item's right-click menu): the number the caret's item starts
/// a new list at; the items after it in the list follow on. `None` outside a numbered list.
fn open_numbering_value(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> Option<DialogId> {
    wordcraft_engine::cmd::lists::caret_list(&app.session)?;
    let fields = DialogFields::from_pairs([("value", FieldValue::from(1_i64))]);
    let dialog = HostedParamDialog::new(ctx, "setNumberingValue", fields, |fields| {
        let params = vec![Param::new("value", tl!("Set value to").to_string(), ParamKind::int(Some(0), Some(100_000), 1))];
        ParamDialog::command("setNumberingValue", tl!("Set Numbering Value").to_string(), params).values(Bind::bound(fields)).alt_resets(false)
    });
    Some(open_hosted(app, parent, dialog, settle_numbering_value))
}

fn settle_numbering_value(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        let value = result.fields.int("value").unwrap_or(1).clamp(0, 100_000);
        app.run("para.setNumberingValue", json!({"value": value})).map(|_| ())
    })
}

/// Insert › Quick Parts › Document Property: which of the document's properties goes in at the caret, as a field
/// showing its value (File › Info's properties).
fn open_doc_property(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> DialogId {
    let fields = DialogFields::from_pairs([("name", "Title")]);
    let dialog = HostedParamDialog::new(ctx, "docProperty", fields, |fields| {
        let choices = [
            ("Title", tl!("Title")),
            ("Author", tl!("Author")),
            ("Subject", tl!("Subject")),
            ("Keywords", tl!("Keywords")),
            ("Comments", tl!("Comments")),
            ("Category", tl!("Category")),
        ]
        .into_iter()
        .map(|(key, label)| (key.to_string(), Label::from(label.to_string())))
        .collect();
        let params = vec![Param::new("name", tl!("Property").to_string(), ParamKind::radio(choices, Some("Title".into())))];
        ParamDialog::command("docProperty", tl!("Document Property").to_string(), params)
            .ok_label(Label::from(tl!("Insert")))
            .values(Bind::bound(fields))
            .alt_resets(false)
    });
    open_hosted(app, parent, dialog, settle_doc_property)
}

fn settle_doc_property(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        let name = result.fields.text("name").unwrap_or("Title").to_string();
        app.run("insert.docProperty", json!({"name": name})).map(|_| ())
    })
}

/// Home › Paragraph › Asian Layout › Two Lines in One: whether the selected text is set as two half-size lines inside
/// one line, and the brackets around them. Opens only with text selected.
fn open_two_lines(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> Option<DialogId> {
    if app.session.sel.is_collapsed() {
        return None;
    }
    let (on, brackets) = wordcraft_engine::cmd::asian_layout::two_lines_at(&app.session);
    let brackets = brackets.ooxml();
    let fields = DialogFields::from_pairs([
        ("on", FieldValue::from(true)),
        ("enclose", FieldValue::from(on && brackets != "none")),
        ("brackets", FieldValue::from(if brackets == "none" { "round" } else { brackets })),
    ]);
    let dialog = HostedParamDialog::new(ctx, "twoLinesInOne", fields, |fields| {
        let pairs = [("round", tl!("()")), ("square", tl!("[]")), ("angle", tl!("<>")), ("curly", tl!("{}"))]
            .into_iter()
            .map(|(key, label)| (key.to_string(), Label::from(label.to_string())))
            .collect();
        let params = vec![
            Param::new("on", tl!("Two lines in one").to_string(), ParamKind::bool(true)),
            Param::new("enclose", tl!("Enclose with brackets").to_string(), ParamKind::bool(false)).enabled_when_in("on", [true]),
            Param::new("brackets", tl!("Bracket pair").to_string(), ParamKind::choice(pairs, Some("round".into())))
                .enabled_when_in("enclose", [true]),
        ];
        ParamDialog::command("twoLinesInOne", tl!("Two Lines in One").to_string(), params).values(Bind::bound(fields)).alt_resets(false)
    });
    Some(open_hosted(app, parent, dialog, settle_two_lines))
}

/// Home › Paragraph › Asian Layout › Combine Characters: up to six characters (the selection's, or the combined
/// characters there) set in one character's cell, two lines high, at a size; Remove gives combined characters back
/// as plain text. Opens with text selected or combined characters at the caret.
fn open_combine(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> Option<DialogId> {
    use wordcraft_engine::cmd::asian_layout::{MAX_COMBINED, combined_at};
    let current = combined_at(&app.session);
    if current.is_none() && app.session.sel.is_collapsed() {
        return None;
    }
    let has = current.is_some();
    let (text, size) = match current {
        Some((_, text, size)) => (text, f64::from(size)),
        None => {
            let text: String = app.session.selected_text().chars().filter(|c| !c.is_control()).take(MAX_COMBINED).collect();
            let full = wordcraft_engine::cmd::format::cached_state(&app.session).get("size").and_then(Value::as_f64).unwrap_or(10.5);
            (text, full / 2.0)
        }
    };
    let fields = DialogFields::from_pairs([
        ("text", FieldValue::from(text)),
        ("size", FieldValue::from(size.clamp(1.0, 1584.0))),
        ("remove", FieldValue::from(false)),
    ]);
    let dialog = HostedParamDialog::new(ctx, "combineCharacters", fields, move |fields| {
        let remove = fields.bool("remove").unwrap_or(false);
        let ready = remove || fields.text("text").is_some_and(|t| !t.trim().is_empty());
        let mut params = vec![
            Param::new("text", tl!("Characters").to_string(), ParamKind::text(""))
                .max_chars(MAX_COMBINED)
                .field_chars(8)
                .enabled_when_in("remove", [false]),
            Param::number("size", tl!("Size").to_string(), 5.0, 0.5, 1).bounds(Some(1.0), Some(1584.0)).enabled_when_in("remove", [false]),
        ];
        if has {
            params.push(Param::new("remove", tl!("Remove (show as ordinary text)").to_string(), ParamKind::bool(false)));
        }
        ParamDialog::command("combineCharacters", tl!("Combine Characters").to_string(), params)
            .ok_enabled(ready)
            .values(Bind::bound(fields))
            .alt_resets(false)
    });
    Some(open_hosted(app, parent, dialog, settle_combine))
}

fn settle_combine(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        if result.fields.bool("remove").unwrap_or(false) {
            return app.run("format.combineCharacters", json!({"remove": true})).map(|_| ());
        }
        let text = result.fields.text("text").unwrap_or_default().trim().to_string();
        let size = result.fields.number("size").filter(|z| z.is_finite()).unwrap_or(5.0).clamp(1.0, 1584.0);
        app.run("format.combineCharacters", json!({"text": text, "size": size})).map(|_| ())
    })
}

/// Home › Paragraph › Asian Layout › Fit Text: the width the selected text is spread out or squeezed to fill, in
/// points; Remove gives fitted text back its own width. Opens only with text selected.
fn open_fit_text(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> Option<DialogId> {
    use wordcraft_doc::props::FitText;
    if app.session.sel.is_collapsed() {
        return None;
    }
    let current = wordcraft_engine::cmd::asian_layout::fit_text_at(&app.session);
    let has = current.is_some();
    let width = current.map_or(72.0, |f| f64::from(f.width));
    let fields = DialogFields::from_pairs([("width", FieldValue::from(width)), ("remove", FieldValue::from(false))]);
    let dialog = HostedParamDialog::new(ctx, "fitText", fields, move |fields| {
        let mut params = vec![
            Param::number("width", tl!("Fit text to (pt)").to_string(), 72.0, 0.5, 1)
                .bounds(Some(0.5), Some(f64::from(FitText::MAX_WIDTH)))
                .enabled_when_in("remove", [false]),
        ];
        if has {
            params.push(Param::new("remove", tl!("Remove").to_string(), ParamKind::bool(false)));
        }
        ParamDialog::command("fitText", tl!("Fit Text").to_string(), params).values(Bind::bound(fields)).alt_resets(false)
    });
    Some(open_hosted(app, parent, dialog, settle_fit_text))
}

fn settle_fit_text(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        if result.fields.bool("remove").unwrap_or(false) {
            return app.run("format.fitText", json!({"remove": true})).map(|_| ());
        }
        let width = result.fields.number("width").filter(|w| w.is_finite()).unwrap_or(72.0);
        app.run("format.fitText", json!({"width": width})).map(|_| ())
    })
}

fn settle_two_lines(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        let on = result.fields.bool("on").unwrap_or(true);
        let brackets = if result.fields.bool("enclose").unwrap_or(false) { result.fields.text("brackets").unwrap_or("round") } else { "none" };
        app.run("format.twoLinesInOne", json!({"value": on, "brackets": brackets})).map(|_| ())
    })
}

/// A colour as a colour field holds it.
fn rgb_field(c: wordcraft_doc::props::Rgb) -> FieldValue {
    FieldValue::Color([f32::from(c.0) / 255.0, f32::from(c.1) / 255.0, f32::from(c.2) / 255.0])
}

/// A colour field's colour as `RRGGBB`.
fn field_hex(c: Option<[f32; 3]>, default: &str) -> String {
    match c.filter(|c| c.iter().all(|v| v.is_finite())) {
        Some(c) => c.iter().map(|v| format!("{:02X}", (v.clamp(0.0, 1.0) * 255.0).round() as u8)).collect(),
        None => default.to_owned(),
    }
}

/// Design › Page Color › Fill Effects: the page background as a two-colour gradient, a two-colour pattern, a texture,
/// a picture (picked after OK), or no fill effect. The page colour stays under it.
fn open_fill_effects(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> DialogId {
    use wordcraft_doc::props::Rgb;
    let page = app.session.doc.settings.page_color.unwrap_or(Rgb(0xFF, 0xFF, 0xFF));
    let current = app.session.doc.settings.page_picture.as_ref().map(|p| p.title.clone()).unwrap_or_default();
    let kind = if current.starts_with("gradient") {
        "gradient"
    } else if current.starts_with("pattern") {
        "pattern"
    } else if current.starts_with("texture") {
        "texture"
    } else {
        "gradient"
    };
    let fields = DialogFields::from_pairs([
        ("kind", FieldValue::from(kind)),
        ("from", rgb_field(Rgb(0x1F, 0x4E, 0x79))),
        ("to", rgb_field(page)),
        ("direction", FieldValue::from("vertical")),
        ("pattern", FieldValue::from("dots25")),
        (
            "texture",
            FieldValue::from(current.strip_prefix("texture ").filter(|t| wordcraft_engine::cmd::page_fill::TEXTURES.contains(t)).unwrap_or("paper")),
        ),
        ("fore", rgb_field(Rgb(0x1F, 0x4E, 0x79))),
        ("back", rgb_field(page)),
        ("tile", FieldValue::from(false)),
    ]);
    let dialog = HostedParamDialog::new(ctx, "fillEffects", fields, |fields| {
        let options = |pairs: &[(&str, &str)]| -> Vec<(String, Label)> {
            pairs.iter().map(|(key, label)| (key.to_string(), Label::from(tl!(*label).to_string()))).collect()
        };
        let kinds =
            options(&[("gradient", "Gradient"), ("pattern", "Pattern"), ("texture", "Texture"), ("picture", "Picture…"), ("none", "No fill effect")]);
        let directions = options(&[
            ("vertical", "Top to bottom"),
            ("horizontal", "Left to right"),
            ("diagonalDown", "Diagonal down"),
            ("diagonalUp", "Diagonal up"),
            ("fromCenter", "From the centre"),
        ]);
        let patterns = options(&[
            ("dots5", "5% dots"),
            ("dots10", "10% dots"),
            ("dots25", "25% dots"),
            ("dots50", "50% dots"),
            ("dots75", "75% dots"),
            ("horizontal", "Horizontal lines"),
            ("vertical", "Vertical lines"),
            ("diagonalDown", "Diagonal lines down"),
            ("diagonalUp", "Diagonal lines up"),
            ("grid", "Grid"),
            ("diagonalGrid", "Diagonal grid"),
            ("checker", "Small checks"),
            ("largeChecker", "Large checks"),
            ("brick", "Brick"),
        ]);
        let textures = options(&[
            ("paper", "Paper"),
            ("canvas", "Canvas"),
            ("denim", "Denim"),
            ("wood", "Wood"),
            ("marble", "Marble"),
            ("granite", "Granite"),
            ("sand", "Sand"),
            ("cork", "Cork"),
        ]);
        let params = vec![
            Param::new("kind", tl!("Fill").to_string(), ParamKind::radio(kinds, Some("gradient".into()))),
            Param::new("from", tl!("First colour").to_string(), ParamKind::color(None)).enabled_when_in("kind", ["gradient"]),
            Param::new("to", tl!("Second colour").to_string(), ParamKind::color(None)).enabled_when_in("kind", ["gradient"]),
            Param::new("direction", tl!("Direction").to_string(), ParamKind::choice(directions, Some("vertical".into())))
                .enabled_when_in("kind", ["gradient"]),
            Param::new("pattern", tl!("Pattern").to_string(), ParamKind::choice(patterns, Some("dots25".into())))
                .enabled_when_in("kind", ["pattern"]),
            Param::new("fore", tl!("Foreground").to_string(), ParamKind::color(None)).enabled_when_in("kind", ["pattern"]),
            Param::new("back", tl!("Background").to_string(), ParamKind::color(None)).enabled_when_in("kind", ["pattern"]),
            Param::new("texture", tl!("Texture").to_string(), ParamKind::choice(textures, Some("paper".into()))).enabled_when_in("kind", ["texture"]),
            Param::new("tile", tl!("Repeat the picture across the page").to_string(), ParamKind::bool(false)).enabled_when_in("kind", ["picture"]),
        ];
        ParamDialog::command("fillEffects", tl!("Fill Effects").to_string(), params).values(Bind::bound(fields)).alt_resets(false)
    });
    open_hosted(app, parent, dialog, settle_fill_effects)
}

fn settle_fill_effects(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        let f = &result.fields;
        match f.text("kind").unwrap_or("gradient") {
            "none" => app.run("design.pageFill", json!({"remove": true})).map(|_| ()),
            "picture" => {
                app.pick_page_fill(f.bool("tile").unwrap_or(false));
                Ok(())
            }
            "pattern" => {
                let pattern = json!({
                    "name": f.text("pattern").unwrap_or("dots25"),
                    "fore": field_hex(f.color("fore"), "000000"),
                    "back": field_hex(f.color("back"), "FFFFFF"),
                });
                app.run("design.pageFill", json!({"pattern": pattern})).map(|_| ())
            }
            "texture" => app.run("design.pageFill", json!({"texture": {"name": f.text("texture").unwrap_or("paper")}})).map(|_| ()),
            _ => {
                let gradient = json!({
                    "from": field_hex(f.color("from"), "000000"),
                    "to": field_hex(f.color("to"), "FFFFFF"),
                    "direction": f.text("direction").unwrap_or("vertical"),
                });
                app.run("design.pageFill", json!({"gradient": gradient})).map(|_| ())
            }
        }
    })
}

/// Home › Paste › Set Default Paste: what Paste (Ctrl+V) keeps of a copy from this document and of one from another
/// document or program.
fn open_default_paste(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> DialogId {
    let key = |m: wordcraft_engine::PasteMode| serde_json::to_value(m).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
    let fields = DialogFields::from_pairs([
        ("within", FieldValue::from(key(app.session.prefs.paste_within))),
        ("elsewhere", FieldValue::from(key(app.session.prefs.paste_from_elsewhere))),
    ]);
    let dialog = HostedParamDialog::new(ctx, "defaultPaste", fields, |fields| {
        let modes = || -> Vec<(String, Label)> {
            [("keep", tl!("Keep its formatting")), ("merge", tl!("Match the formatting where it lands")), ("text", tl!("Text only"))]
                .into_iter()
                .map(|(key, label)| (key.to_string(), Label::from(label.to_string())))
                .collect()
        };
        let params = vec![
            Param::new("within", tl!("Pasting a copy from this document").to_string(), ParamKind::choice(modes(), Some("keep".into()))),
            Param::new("elsewhere", tl!("Pasting from another document or program").to_string(), ParamKind::choice(modes(), Some("keep".into()))),
        ];
        ParamDialog::command("defaultPaste", tl!("Set Default Paste").to_string(), params).values(Bind::bound(fields)).alt_resets(false)
    });
    open_hosted(app, parent, dialog, settle_default_paste)
}

fn settle_default_paste(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        let mode = |key: &str| result.fields.text(key).unwrap_or("keep").to_owned();
        app.run("edit.setDefaultPaste", json!({"within": mode("within"), "elsewhere": mode("elsewhere")})).map(|_| ())
    })
}

/// Layout › Arrange › Align › Grid Settings: what a moved picture or shape snaps to (the alignment guides, the other
/// objects, the drawing grid while it is hidden), the grid's spacing and origin, whether the grid shows and how many
/// steps apart its shown lines are.
fn open_grid_settings(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> DialogId {
    // Leaving the margins starts the origin from their place on the first page.
    let margin_corner = app.session.doc.sections().first().map_or([72.0, 72.0], |(_, sp)| [sp.margin_left, sp.margin_top]);
    let settings = &app.session.doc.settings;
    let fields = DialogFields::from_pairs([
        ("guides", FieldValue::from(app.ui.alignment_guides)),
        ("objects", FieldValue::from(app.ui.snap_to_objects)),
        ("horizontal", FieldValue::from(f64::from(settings.grid_h))),
        ("vertical", FieldValue::from(f64::from(settings.grid_v))),
        ("useMargins", FieldValue::from(settings.grid_origin.is_none())),
        ("horizontalOrigin", FieldValue::from(f64::from(settings.grid_origin.map_or(margin_corner[0], |o| o[0])))),
        ("verticalOrigin", FieldValue::from(f64::from(settings.grid_origin.map_or(margin_corner[1], |o| o[1])))),
        ("show", FieldValue::from(app.session.view.gridlines)),
        ("horizontalEvery", FieldValue::from(i64::from(settings.grid_every[0]))),
        ("verticalEvery", FieldValue::from(i64::from(settings.grid_every[1]))),
        ("hiddenGrid", FieldValue::from(app.ui.snap_to_hidden_grid)),
    ]);
    let dialog = HostedParamDialog::new(ctx, "gridSettings", fields, |fields| {
        let params = vec![
            Param::new("guides", tl!("Show alignment guides while moving objects").to_string(), ParamKind::bool(true)),
            Param::new("objects", tl!("Snap to the edges of other objects").to_string(), ParamKind::bool(true)),
            Param::number("horizontal", tl!("Grid spacing across (pt)").to_string(), 0.5, 0.25, 2).bounds(Some(1.0), Some(288.0)),
            Param::number("vertical", tl!("Grid spacing down (pt)").to_string(), 0.5, 0.25, 2).bounds(Some(1.0), Some(288.0)),
            Param::new("useMargins", tl!("Start the grid at the margins").to_string(), ParamKind::bool(true)),
            Param::number("horizontalOrigin", tl!("Grid origin from the page's left edge (pt)").to_string(), 72.0, 0.5, 2)
                .bounds(Some(0.0), Some(f64::from(wordcraft_doc::MAX_GRID_ORIGIN)))
                .enabled_when_in("useMargins", [false]),
            Param::number("verticalOrigin", tl!("Grid origin from the page's top edge (pt)").to_string(), 72.0, 0.5, 2)
                .bounds(Some(0.0), Some(f64::from(wordcraft_doc::MAX_GRID_ORIGIN)))
                .enabled_when_in("useMargins", [false]),
            Param::new("show", tl!("Show the grid on screen").to_string(), ParamKind::bool(false)),
            Param::new(
                "horizontalEvery",
                tl!("Show vertical lines every (grid steps, 0 for none)").to_string(),
                ParamKind::int(Some(0), Some(i64::from(wordcraft_doc::MAX_GRID_EVERY)), 1),
            )
            .enabled_when_in("show", [true]),
            Param::new(
                "verticalEvery",
                tl!("Show horizontal lines every (grid steps, 0 for none)").to_string(),
                ParamKind::int(Some(0), Some(i64::from(wordcraft_doc::MAX_GRID_EVERY)), 1),
            )
            .enabled_when_in("show", [true]),
            Param::new("hiddenGrid", tl!("Snap to the grid while it is hidden").to_string(), ParamKind::bool(false)).enabled_when_in("show", [false]),
        ];
        ParamDialog::command("gridSettings", tl!("Grid and Guides").to_string(), params).values(Bind::bound(fields)).alt_resets(false)
    });
    open_hosted(app, parent, dialog, settle_grid_settings)
}

fn settle_grid_settings(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        let f = &result.fields;
        let on = |key: &str, default: bool| f.bool(key).unwrap_or(default);
        let settings = &app.session.doc.settings;
        let mut spacing = serde_json::Map::new();
        for (key, old) in [("horizontal", settings.grid_h), ("vertical", settings.grid_v)] {
            if let Some(n) = f.number(key).filter(|n| n.is_finite()).map(|n| n.clamp(1.0, 288.0))
                && (n - f64::from(old)).abs() > 1e-6
            {
                spacing.insert(key.into(), json!(n));
            }
        }
        let margins = on("useMargins", true);
        if margins != settings.grid_origin.is_none() {
            spacing.insert("useMargins".into(), json!(margins));
        }
        if !margins {
            // Leaving the margins sends both places; a kept origin sends only what changed.
            let old = settings.grid_origin.map(|o| o.map(f64::from));
            for (i, key) in ["horizontalOrigin", "verticalOrigin"].into_iter().enumerate() {
                if let Some(n) = f.number(key).filter(|n| n.is_finite()).map(|n| n.clamp(0.0, f64::from(wordcraft_doc::MAX_GRID_ORIGIN)))
                    && old.is_none_or(|o| (n - o[i]).abs() > 1e-6)
                {
                    spacing.insert(key.into(), json!(n));
                }
            }
        }
        for (i, key) in ["horizontalEvery", "verticalEvery"].into_iter().enumerate() {
            if let Some(n) = f.int(key).map(|n| n.clamp(0, i64::from(wordcraft_doc::MAX_GRID_EVERY)))
                && n != i64::from(settings.grid_every[i])
            {
                spacing.insert(key.into(), json!(n));
            }
        }
        if !spacing.is_empty() {
            app.run("arrange.gridSettings", Value::Object(spacing))?;
        }
        if on("show", false) != app.session.view.gridlines {
            app.run("view.gridlines", json!({"value": on("show", false)}))?;
        }
        app.run("ui.alignmentGuides", json!({"value": on("guides", true)}))?;
        app.run("ui.snapping", json!({"objects": on("objects", true), "hiddenGrid": on("hiddenGrid", false)})).map(|_| ())
    })
}

/// Home › Numbering › Define New Number Format: the number style and the text around the number (`%1` stands for the
/// number). OK numbers the selected paragraphs with a new list in that format.
fn open_define_number(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> DialogId {
    let fields = DialogFields::from_pairs([("format", "decimal"), ("text", "%1.")]);
    let dialog = HostedParamDialog::new(ctx, "defineNumber", fields, |fields| {
        let styles = [
            ("decimal", tl!("1, 2, 3, …")),
            ("upperRoman", tl!("I, II, III, …")),
            ("lowerRoman", tl!("i, ii, iii, …")),
            ("upperLetter", tl!("A, B, C, …")),
            ("lowerLetter", tl!("a, b, c, …")),
            ("ordinal", tl!("1st, 2nd, 3rd, …")),
            ("cardinalText", tl!("One, Two, Three, …")),
            ("ordinalText", tl!("First, Second, Third, …")),
            ("decimalZero", tl!("01, 02, 03, …")),
        ]
        .into_iter()
        .map(|(key, label)| (key.to_string(), Label::from(label.to_string())))
        .collect();
        let ready = fields.text("text").is_some_and(|t| t.contains("%1"));
        let params = vec![
            Param::new("format", tl!("Number style").to_string(), ParamKind::choice(styles, Some("decimal".into()))),
            Param::new("text", tl!("Number format").to_string(), ParamKind::text("%1."))
                .max_chars(31)
                .field_chars(16)
                .hint(tl!("%1 stands for the number; the text around it shows on every item, as in \"Step %1:\".").to_string()),
        ];
        ParamDialog::command("defineNumber", tl!("Define New Number Format").to_string(), params)
            .ok_enabled(ready)
            .values(Bind::bound(fields))
            .alt_resets(false)
    });
    open_hosted(app, parent, dialog, settle_define_number)
}

fn settle_define_number(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        let format = result.fields.text("format").unwrap_or("decimal").to_string();
        let text = result.fields.text("text").unwrap_or("%1.").to_string();
        app.run("para.defineNumber", json!({"format": format, "text": text})).map(|_| ())
    })
}

/// The key of the Field Code dialog: Edit Field Code is its own dialog, so both can be told apart by key.
fn field_code_key(edit: bool) -> &'static str {
    if edit { "editFieldCode" } else { "fieldCode" }
}

fn open_field_code(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>, code: Option<String>) -> DialogId {
    let edit = code.is_some();
    let fields = DialogFields::from_pairs([("code", code.unwrap_or_default())]);
    let key = field_code_key(edit);
    let dialog = HostedParamDialog::new(ctx, key, fields, move |fields| {
        let ready = fields.text("code").is_some_and(|c| !c.trim().is_empty());
        // PLAN: the sheet's `below` does not exist on `ParamDialog`; the examples line is the row's `hint`.
        let params = vec![
            Param::new("code", tl!("Field codes").to_string(), ParamKind::text(""))
                .mono()
                .hint(tl!("PAGE · NUMPAGES · DATE \\@ \"MMMM d, yyyy\" · AUTHOR · TITLE · SEQ Figure").to_string()),
        ];
        let title = if edit { tl!("Edit Field Code") } else { tl!("Field Code") };
        ParamDialog::command(key, title.to_string(), params).ok_enabled(ready).values(Bind::bound(fields)).alt_resets(false)
    });
    open_hosted(app, parent, dialog, if edit { settle_edit_field_code } else { settle_field_code })
}

fn run_field_code(app: &mut WordApp, id: DialogId, edit: bool) -> Settle {
    settle_with(app, id, |app, result| {
        let code = result.fields.text("code").unwrap_or_default().trim().to_string();
        if code.is_empty() {
            return Ok(());
        }
        let run = if edit { app.run("fields.setCode", json!({"code": code})) } else { app.run("insert.field", json!({"instr": code})) };
        run.map(|_| ())
    })
}

fn settle_field_code(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    run_field_code(app, id, false)
}

fn settle_edit_field_code(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    run_field_code(app, id, true)
}

/// The caret's table cell margins in points (top, left, bottom, right), `None` outside a table. Word's default
/// stands in for a table that sets none and whose style sets none.
fn cell_margins_pt(app: &WordApp) -> Option<[f64; 4]> {
    let (tp, _, _) = app.session.sel.focus.path.cell()?;
    let table = app.session.doc.table(app.session.sel.focus.story, &tp)?;
    let style = table.props.style.as_deref().and_then(|id| app.session.doc.styles.table_style(id));
    let margins = table.props.cell_margins.or_else(|| style.and_then(|s| s.parts.cell_margins)).unwrap_or([0.0, 5.4, 0.0, 5.4]);
    let fallback = [0.0, 5.4, 0.0, 5.4];
    let mut out = [0.0; 4];
    for (i, slot) in out.iter_mut().enumerate() {
        let v = margins.get(i).copied().unwrap_or(0.0);
        let v = if v.is_finite() { v } else { fallback[i] };
        *slot = f64::from(v).clamp(0.0, 144.0);
    }
    Some(out)
}

const MARGIN_SIDES: [(&str, &str); 4] = [("top", "Top"), ("left", "Left"), ("bottom", "Bottom"), ("right", "Right")];

fn open_cell_margins(app: &mut WordApp, ctx: &Context, parent: Option<DialogId>) -> Option<DialogId> {
    let margins = cell_margins_pt(app)?;
    let fields = DialogFields::from_pairs(MARGIN_SIDES.iter().zip(margins).map(|((key, _), v)| (*key, v)));
    let units = crate::options::lengths(app.session.units());
    let dialog = HostedParamDialog::new(ctx, "tableCellMargins", fields, move |fields| {
        let params: Vec<Param> = MARGIN_SIDES
            .iter()
            .map(|(key, label)| Param::number(*key, tl!(label).to_string(), 0.0, units.shown.step(), 2).bounds(Some(0.0), Some(144.0)).length(units))
            .collect();
        ParamDialog::command("tableCellMargins", tl!("Cell Margins").to_string(), params).values(Bind::bound(fields)).alt_resets(false)
    });
    Some(open_hosted(app, parent, dialog, settle_cell_margins))
}

fn settle_cell_margins(app: &mut WordApp, _: &Context, id: DialogId) -> Settle {
    settle_with(app, id, |app, result| {
        let now = cell_margins_pt(app).ok_or_else(|| tl!("Put the caret in a table first.").to_string())?;
        let mut sent = [0.0; 4];
        for (slot, (key, _)) in sent.iter_mut().zip(MARGIN_SIDES) {
            *slot = result.fields.number(key).filter(|v| v.is_finite()).unwrap_or(0.0).clamp(0.0, 144.0);
        }
        // A confirm with nothing moved changes nothing: the other three sides keep their stored values.
        if sent.iter().zip(now).all(|(a, b)| (a - b).abs() <= 1e-4) {
            return Ok(());
        }
        let params: Value = json!({"top": sent[0], "left": sent[1], "bottom": sent[2], "right": sent[3]});
        app.run("table.cellMargins", params).map(|_| ())
    })
}
