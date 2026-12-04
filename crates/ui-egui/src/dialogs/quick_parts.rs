//! Insert › Quick Parts › Organize Quick Parts…: every saved Quick Part and AutoText entry, this session's and the
//! document's, with Insert and Delete. The list is read from the session before every pass, so a part saved or
//! deleted elsewhere shows at once.

use craft::ui::dialog::{DialogId, DialogResult};
use craft::ui::patterns::form_dialogs::{ActionEnabled, HostedListManager, ListManagerAction, ListManagerChoice, ListManagerEntry};
use craft::ui::runtime::env::Label;
use serde_json::json;

use super::host::{DialogHooks, Settle, open_with};
use crate::WordApp;

/// The dialog's key.
pub(crate) const KEY: &str = "organizeQuickParts";

/// Where a listed part lives and which gallery it is in: what Insert and Delete need to reach it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Part {
    pub name: String,
    /// `insert.quickParts` or `insert.autoText`.
    pub command: &'static str,
    /// Kept in the document's file (else this session's store).
    pub in_document: bool,
}

impl Part {
    /// The entry id: unique per gallery and place, so two parts of one name stay apart.
    fn id(&self) -> String {
        format!("{}\u{1f}{}\u{1f}{}", self.command, self.in_document, self.name)
    }

    fn detail(&self) -> String {
        let gallery = if self.command == "insert.autoText" { tl!("AutoText") } else { tl!("Quick Parts") };
        let place = if self.in_document { tl!("this document") } else { tl!("this session") };
        format!("{gallery} · {place}")
    }
}

/// Every part the organizer lists: this session's (they are offered as Quick Parts), then the document's Quick Parts
/// and AutoText, each by name.
pub(crate) fn parts(app: &WordApp) -> Vec<Part> {
    let mut out: Vec<Part> =
        app.session.building_blocks.keys().map(|name| Part { name: name.clone(), command: "insert.quickParts", in_document: false }).collect();
    let mut document: Vec<Part> = app
        .session
        .doc
        .glossary
        .iter()
        .filter_map(|e| {
            let command = match e.gallery.as_str() {
                g if g == wordcraft_doc::QUICK_PARTS_GALLERY => "insert.quickParts",
                g if g == wordcraft_doc::AUTO_TEXT_GALLERY => "insert.autoText",
                _ => return None,
            };
            Some(Part { name: e.name.clone(), command, in_document: true })
        })
        .collect();
    document.sort_by(|a, b| (a.command, a.name.to_lowercase()).cmp(&(b.command, b.name.to_lowercase())));
    out.extend(document);
    out
}

fn entries(app: &WordApp) -> Vec<ListManagerEntry> {
    parts(app).iter().map(|p| ListManagerEntry::new(p.id(), p.name.clone()).detail(p.detail())).collect()
}

fn part_of(app: &WordApp, choice: &ListManagerChoice) -> Option<Part> {
    let id = choice.entry.as_deref()?;
    parts(app).into_iter().find(|p| p.id() == id)
}

/// Opens the organizer.
pub(crate) fn open(app: &mut WordApp, parent: Option<DialogId>) -> DialogId {
    let insert = ListManagerAction::new("insert", Label::from(tl!("Insert")), ActionEnabled::on_entry());
    // The list's standard Delete (its id is what the Delete key runs), keeping the dialog open.
    let delete = ListManagerAction::new("delete", Label::from(tl!("Delete")), ActionEnabled::on_entry()).keeps_open();
    let dialog = HostedListManager::new(KEY, Label::from(tl!("Organize Quick Parts")), Label::from(tl!("Name:")), vec![insert, delete])
        .empty(Label::from(tl!("No Quick Parts or AutoText entries are saved yet. Select some text and use Save Selection as a Quick Part.")))
        .note(Label::from(tl!("Parts kept for this session are gone when WordCraft closes.")))
        .entries(entries(app));
    open_with(app, parent, dialog, DialogHooks { prepare: Some(prepare), settle })
}

fn prepare(app: &mut WordApp, id: DialogId) {
    let listed = entries(app);
    if let Some(dialog) = app.dialog_host.get_mut_by_id::<HostedListManager>(id) {
        dialog.set_entries(listed);
    }
}

fn run(app: &mut WordApp, part: &Part, action: &str) {
    let params = match (action, part.in_document) {
        ("insert", _) => json!({"insert": part.name}),
        (_, true) => json!({"delete": part.name, "in": "document"}),
        (_, false) => json!({"delete": part.name}),
    };
    if let Err(e) = app.run(part.command, params) {
        app.status(e);
    }
}

fn settle(app: &mut WordApp, _: &egui::Context, id: DialogId) -> Settle {
    let Some(dialog) = app.dialog_host.get_mut_by_id::<HostedListManager>(id) else {
        if let Some(DialogResult::Ok(choice)) = app.dialog_host.take_by_id::<HostedListManager>(id)
            && let Some(part) = part_of(app, &choice)
        {
            run(app, &part, "insert");
        }
        return Settle::Done;
    };
    let Some(choice) = dialog.take_choice() else { return Settle::Keep };
    if choice.action != "insert"
        && let Some(part) = part_of(app, &choice)
    {
        run(app, &part, "delete");
    }
    Settle::Keep
}

/// The value JSON lists for tests and scripts: each part's name, gallery command and place.
#[cfg(test)]
pub(crate) fn listed(app: &WordApp) -> serde_json::Value {
    json!(parts(app).iter().map(|p| json!({"name": p.name, "command": p.command, "inDocument": p.in_document})).collect::<Vec<_>>())
}
