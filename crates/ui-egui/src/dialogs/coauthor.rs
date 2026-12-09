//! File › Share › Co-author on a server…: the server address, the token and the document id,
//! Connect and Disconnect, and the connection's status and the people in the document. The
//! buttons run `share.coauthorConnect` and `share.coauthorDisconnect`.

use craft::ui::contract::{Bind, Show as _, ShowContainer as _};
use craft::ui::dialog::DialogId;
use craft::ui::display::Text;
use craft::ui::form::Field;
use craft::ui::patterns::form_dialogs::FormCx;
use craft::ui::runtime::env::Label;
use craft::ui::sections::{DialogRole, FooterButton};
use craft::ui::text::TextField;
use egui::Ui;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::host::{Asks, WordForm, open_form};
use crate::WordApp;

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct CoauthorForm {
    pub url: String,
    /// Held only while the dialog is open; never saved.
    pub token: String,
    pub document: String,
    /// The status line, read from the session before every pass.
    #[serde(skip)]
    status: String,
    #[serde(skip)]
    people: Vec<String>,
    #[serde(skip)]
    on: bool,
}

/// The status in words.
pub(crate) fn status_words(status: &Value) -> String {
    let n = status["people"].as_array().map_or(0, Vec::len);
    match status["state"].as_str().unwrap_or("off") {
        "connecting" | "joining" => tl!("Connecting…").to_string(),
        "connected" => crate::i18n::tn(n as u64, "Connected: {n} person in the document", "Connected: {n} people in the document"),
        "retrying" => crate::i18n::fmt(tl!("Connection lost, trying again: {why}"), &[("why", status["error"].as_str().unwrap_or_default())]),
        "failed" => crate::i18n::fmt(tl!("Not connected: {why}"), &[("why", status["error"].as_str().unwrap_or_default())]),
        _ => match status["why"].as_str() {
            Some(why) => crate::i18n::fmt(tl!("Not available: {why}"), &[("why", why)]),
            None => tl!("Not connected").to_string(),
        },
    }
}

impl WordForm for CoauthorForm {
    fn key(&self) -> &'static str {
        "coauthor"
    }

    fn title(&self) -> Label {
        Label::from(tl!("Co-author on a Server"))
    }

    fn ok_label(&self) -> Option<Label> {
        Some(Label::from(tl!("Connect")))
    }

    fn body(&mut self, ui: &mut Ui, _cx: &mut FormCx<'_, '_>, _asks: &mut Vec<Asks>) -> bool {
        Text::new(Label::from(tl!(
            "Edit this document together with others through a co-authoring server. Paragraphs are merged as whole paragraphs: when two people change the same paragraph at once, the later change wins and the other person is told."
        )))
        .show(ui);
        Field::new(Label::from(tl!("Server address:"))).show(ui, |ui, _| {
            TextField::new(Label::from(tl!("Server address:")), Bind::bound(&mut self.url)).show(ui);
        });
        Field::new(Label::from(tl!("Token:"))).show(ui, |ui, _| {
            TextField::new(Label::from(tl!("Token:")), Bind::bound(&mut self.token)).masked().show(ui);
        });
        Field::new(Label::from(tl!("Document id:"))).show(ui, |ui, _| {
            TextField::new(Label::from(tl!("Document id:")), Bind::bound(&mut self.document)).show(ui);
        });
        Field::new(Label::from(tl!("Status:"))).show(ui, |ui, _| {
            Text::new(Label::from(self.status.clone())).show(ui);
        });
        if !self.people.is_empty() {
            Field::new(Label::from(tl!("People:"))).show(ui, |ui, _| {
                Text::new(Label::from(self.people.join(", "))).show(ui);
            });
        }
        !self.url.trim().is_empty() && !self.token.is_empty() && !self.document.trim().is_empty()
    }

    fn check(&self, _app: &WordApp) -> Result<(), Label> {
        wordcraft_engine::coauthor::check_url(&self.url).map_err(Label::from)?;
        wordcraft_engine::coauthor::check_document(self.document.trim()).map_err(Label::from)
    }

    fn commands(&self) -> Vec<(String, Value)> {
        vec![("share.coauthorConnect".into(), json!({"url": self.url.trim(), "token": self.token, "document": self.document.trim()}))]
    }

    fn extra_buttons(&self) -> Vec<FooterButton> {
        if self.on { vec![FooterButton::new(Label::from(tl!("Disconnect")), DialogRole::Destructive)] } else { Vec::new() }
    }

    fn extra(&mut self, _at: usize) -> Vec<(String, Value)> {
        vec![("share.coauthorDisconnect".into(), json!({}))]
    }

    fn prepare(&mut self, app: &WordApp) {
        let st = app.session.coauthor_status();
        self.status = status_words(&st);
        self.on = app.session.coauthor_on();
        self.people = st["people"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| {
                let name = p["name"].as_str().unwrap_or_default().to_string();
                if p["you"] == true { crate::i18n::fmt(tl!("{name} (you)"), &[("name", &name)]) } else { name }
            })
            .collect();
        if self.url.is_empty()
            && let Some(u) = st["url"].as_str()
        {
            self.url = u.to_string();
        }
        if self.document.is_empty()
            && let Some(d) = st["document"].as_str()
        {
            self.document = d.to_string();
        }
    }
}

/// Opens the dialog (name `coauthor`).
pub(crate) fn open(app: &mut WordApp, _name: &str, _params: &Value, parent: Option<DialogId>) -> Option<DialogId> {
    let mut form = CoauthorForm::default();
    form.prepare(app);
    Some(open_form(app, parent, form))
}
