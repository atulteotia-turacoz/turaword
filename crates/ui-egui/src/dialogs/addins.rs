//! The add-in dialogs: Add-ins (Insert › Get Add-ins and My Add-ins: the installed add-ins, the person's own store,
//! Install and Remove), Translate (Review › Language), Online Pictures (Insert › Illustrations), the issues a
//! proofing add-in found (Review › Proofing) and Dictate (Home › Voice). Whatever an add-in is asked runs on a thread of its own ([`Job`]), so a
//! slow add-in never stops the window; what changes the document or the add-ins runs the engine's commands.

use std::sync::{Arc, Mutex, PoisonError};

use craft::behavior::{Selection, SelectionChange, keyed};
use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, CollectionEvent, Entry, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _};
use craft::ui::dialog::DialogId;
use craft::ui::display::{Progress, Text};
use craft::ui::layout_components::Row;
use craft::ui::list::{List, ListRow, ThumbSize};
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::patterns::form_dialogs::{FormButtons, FormCx};
use craft::ui::pickers::Select;
use craft::ui::runtime::commands::{ClipItem, ClipboardHandle};
use craft::ui::runtime::env::Label;
use craft::ui::sections::{DialogRole, FooterButton, Section};
use craft::ui::text::TextField;
use egui::Ui;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use wordcraft_doc::Path as DocPath;
use wordcraft_engine::addins::{self, AddinHost, AddinInfo, PICTURES, PROOFING, SPEECH, StoreEntry, TRANSLATE};
use wordcraft_engine::cmd::addins::{RUNS_CODE, check_issues, check_request, picture_bytes, picture_search};

use crate::WordApp;
use crate::dialogs::host::{Asks, Filed, WordForm, labelled, open_form};

/// Work given to an add-in on a thread of its own; clones share it. Done work is taken once.
pub(crate) struct Job<T>(Option<Arc<Mutex<Option<Result<T, String>>>>>);

impl<T> Clone for Job<T> {
    fn clone(&self) -> Self {
        Job(self.0.clone())
    }
}

impl<T> Default for Job<T> {
    fn default() -> Self {
        Job(None)
    }
}

impl<T> PartialEq for Job<T> {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
}

impl<T: Send + 'static> Job<T> {
    /// Runs `work` on a thread and repaints `ctx` when it is done. In the browser, where there are no add-ins, it is
    /// done at once with the reason.
    pub(crate) fn start(ctx: &egui::Context, work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Job<T> {
        let slot = Arc::new(Mutex::new(None));
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (to, ctx) = (slot.clone(), ctx.clone());
            let spawned = std::thread::Builder::new().name("wordcraft-addin-job".into()).spawn(move || {
                let out = work();
                *to.lock().unwrap_or_else(PoisonError::into_inner) = Some(out);
                ctx.request_repaint();
            });
            if let Err(e) = spawned {
                *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(Err(e.to_string()));
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (ctx, work);
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(Err(addins::unavailable()));
        }
        Job(Some(slot))
    }

    /// Work that is already done (tests, an answer known at once).
    pub(crate) fn done(out: Result<T, String>) -> Job<T> {
        Job(Some(Arc::new(Mutex::new(Some(out)))))
    }

    /// Whether it was started and isn't done.
    pub(crate) fn running(&self) -> bool {
        self.0.as_ref().is_some_and(|s| s.lock().unwrap_or_else(PoisonError::into_inner).is_none())
    }

    /// What it gave, once it is done; the job is forgotten then.
    pub(crate) fn take(&mut self) -> Option<Result<T, String>> {
        let out = self.0.as_ref()?.lock().unwrap_or_else(PoisonError::into_inner).take()?;
        self.0 = None;
        Some(out)
    }
}

fn host_or_reason() -> Result<Arc<dyn AddinHost>, String> {
    addins::host().ok_or_else(addins::unavailable)
}

/// Sets the selected row from a list's selection events.
fn select_from<E>(events: impl IntoIterator<Item = CollectionEvent<usize, E>>, selected: &mut Option<usize>) {
    for event in events {
        match event {
            CollectionEvent::Selection { change: SelectionChange::Set(keys), .. } => *selected = keys.last().copied(),
            CollectionEvent::Selection { change: SelectionChange::Toggle(key), .. } => {
                *selected = if *selected == Some(key) { None } else { Some(key) }
            }
            CollectionEvent::Selection { change: SelectionChange::Clear, .. } => *selected = None,
            _ => {}
        }
    }
}

fn selection_of(selected: Option<usize>) -> Selection<usize> {
    selected.map_or_else(|| Selection::new(Vec::new(), None, None), Selection::single)
}

/// A list of `rows` with one selectable row, at most `max` tall.
fn pick_list(ui: &mut Ui, label: &str, empty: &str, rows: &[String], selected: &mut Option<usize>, max: u16) {
    let keys: Vec<usize> = (0..rows.len()).collect();
    let source = keyed(keys.as_slice(), |i: &usize| *i);
    let shown = List::<usize>::new(Label::from(label.to_string()))
        .select(SelectMode::Single)
        .max_rows(max)
        .empty(Label::from(empty.to_string()))
        .selection(Bind::given(selection_of(*selected)))
        .show_items(ui, &source, &mut |i, _| ListRow::new(Label::from(rows.get(*i).cloned().unwrap_or_default())));
    select_from(shown.events, selected);
}

// ---------------------------------------------------------------------------------------------
// Add-ins

/// An add-in waiting for the person's yes: where it comes from and what it says it is.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Pending {
    source: String,
    addin: AddinInfo,
}

/// Insert › Get Add-ins and My Add-ins: the installed add-ins, the store on the person's own server, and installing
/// from a folder, a file or an address.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct AddinsForm {
    /// The store's address, as typed.
    pub store: String,
    /// A folder, an addin.json, a zip or an https:// address to install from.
    pub source: String,
    pub installed_pick: Option<usize>,
    pub store_pick: Option<usize>,
    #[serde(skip)]
    installed: Vec<AddinInfo>,
    #[serde(skip)]
    entries: Vec<StoreEntry>,
    /// The store the listing is from.
    #[serde(skip)]
    listed: String,
    #[serde(skip)]
    listing: Job<Vec<StoreEntry>>,
    #[serde(skip)]
    inspecting: Job<Pending>,
    #[serde(skip)]
    pending: Option<Pending>,
    #[serde(skip)]
    message: Option<(Tone, String)>,
    /// The installed list is read again before the next pass (after Install or Remove).
    #[serde(skip)]
    stale: bool,
    #[serde(skip)]
    opened: bool,
    #[serde(skip)]
    available: bool,
}

impl AddinsForm {
    fn list_store(&mut self, ctx: &egui::Context, store: String) {
        let Ok(host) = host_or_reason() else { return };
        self.listed = store.clone();
        self.listing = Job::start(ctx, move || {
            let entries = host.store_index(&store)?;
            Ok(entries.into_iter().map(|e| StoreEntry { download: addins::download_url(&store, &e.download), ..e }).collect())
        });
    }

    fn inspect(&mut self, ctx: &egui::Context, source: String) {
        let Ok(host) = host_or_reason() else { return };
        self.pending = None;
        self.message = Some((Tone::Neutral, tl!("Reading the add-in…").to_string()));
        self.inspecting = Job::start(ctx, move || host.inspect(&source).map(|addin| Pending { source, addin }));
    }

    fn take_jobs(&mut self) {
        match self.listing.take() {
            Some(Ok(entries)) => self.entries = entries,
            Some(Err(e)) => {
                self.entries.clear();
                self.message = Some((Tone::Bad, tl!("The store couldn't be read: {why}").replace("{why}", &e)));
            }
            None => {}
        }
        match self.inspecting.take() {
            Some(Ok(p)) => {
                self.message = None;
                self.pending = Some(p);
            }
            Some(Err(e)) => self.message = Some((Tone::Bad, tl!("This add-in can't be installed: {why}").replace("{why}", &e))),
            None => {}
        }
    }

    fn confirm(&mut self, ui: &mut Ui, asks: &mut Vec<Asks>) {
        let Some(p) = self.pending.clone() else { return };
        let publisher = if p.addin.publisher.is_empty() { tl!("an unnamed publisher").to_string() } else { p.addin.publisher.clone() };
        let question = tl!("Install “{name}” {version} from {publisher}?")
            .replace("{name}", &p.addin.name)
            .replace("{version}", &p.addin.version)
            .replace("{publisher}", &publisher);
        Section::fixed(tl!("Install this add-in?")).show(ui, |ui, _| {
            Text::new(Label::from(question.clone())).show(ui);
            if !p.addin.description.is_empty() {
                Text::new(Label::from(p.addin.description.clone())).show(ui);
            }
            let does: Vec<&str> = p.addin.capabilities.iter().map(|c| capability_name(c)).collect();
            Text::new(Label::from(tl!("It can: {list}").replace("{list}", &does.join(", ")))).show(ui);
            Notice::new(Tone::Bad, Label::from(tl!(RUNS_CODE).to_string())).layout(NoticeLayout::Inline).show(ui);
            Row::new().show(ui, |ui, _| {
                if Button::new(Label::from(tl!("Install").to_string())).show(ui).clicked() {
                    let key = if is_address(&p.source) { "url" } else { "path" };
                    asks.push(Asks::Run("addins.install".into(), json!({key: p.source, "confirm": true})));
                    self.pending = None;
                    self.stale = true;
                    self.message = Some((Tone::Good, tl!("Installed {name}.").replace("{name}", &p.addin.name)));
                }
                if Button::new(Label::from(tl!("Don't Install").to_string())).show(ui).clicked() {
                    self.pending = None;
                }
            });
        });
    }
}

fn is_address(s: &str) -> bool {
    let l = s.trim().to_ascii_lowercase();
    l.starts_with("https://") || l.starts_with("http://")
}

/// A capability as people read it.
fn capability_name(c: &str) -> &'static str {
    match c {
        TRANSLATE => tl!("translate text"),
        PROOFING => tl!("check writing"),
        PICTURES => tl!("find pictures"),
        addins::HANDWRITING => tl!("read handwriting"),
        SPEECH => tl!("transcribe speech"),
        _ => tl!("add commands"),
    }
}

fn addin_row(a: &AddinInfo) -> String {
    let does: Vec<&str> = a.capabilities.iter().map(|c| capability_name(c)).collect();
    let by = if a.publisher.is_empty() { String::new() } else { format!(" — {}", a.publisher) };
    format!("{} {}{by} ({})", a.name, a.version, does.join(", "))
}

impl WordForm for AddinsForm {
    fn key(&self) -> &'static str {
        "addins"
    }

    fn title(&self) -> Label {
        tl!("Add-ins").into()
    }

    fn buttons(&self) -> FormButtons {
        FormButtons::Close
    }

    fn commands(&self) -> Vec<(String, Value)> {
        Vec::new()
    }

    fn prepare(&mut self, app: &WordApp) {
        let host = addins::host();
        self.available = host.is_some();
        if !self.opened {
            self.opened = true;
            self.store = app.session.prefs.addin_store_url.clone();
            self.stale = true;
        }
        if self.stale
            && let Some(h) = host
        {
            self.stale = false;
            self.installed = h.list();
            if self.installed_pick.is_some_and(|i| i >= self.installed.len()) {
                self.installed_pick = None;
            }
        }
    }

    fn body(&mut self, ui: &mut Ui, _cx: &mut FormCx<'_, '_>, asks: &mut Vec<Asks>) -> bool {
        if !self.available {
            Notice::new(Tone::Neutral, Label::from(crate::i18n::t(&addins::unavailable()).to_string())).layout(NoticeLayout::Inline).show(ui);
            return true;
        }
        let ctx = ui.ctx().clone();
        // The store's listing, the first time the dialog shows with a store set.
        if self.listed.is_empty() && !self.store.is_empty() && !self.listing.running() && self.entries.is_empty() && self.message.is_none() {
            self.list_store(&ctx, self.store.clone());
        }
        self.take_jobs();
        if let Some((tone, text)) = &self.message {
            Notice::new(*tone, Label::from(text.clone())).layout(NoticeLayout::Inline).show(ui);
        }
        self.confirm(ui, asks);

        Section::fixed(tl!("My Add-ins")).show(ui, |ui, _| {
            let rows: Vec<String> = self.installed.iter().map(addin_row).collect();
            pick_list(ui, tl!("Installed add-ins:"), tl!("No add-ins are installed."), &rows, &mut self.installed_pick, 6);
            let picked = self.installed_pick.and_then(|i| self.installed.get(i)).cloned();
            if Button::new(Label::from(tl!("Remove").to_string())).enabled(picked.is_some()).show(ui).clicked()
                && let Some(a) = picked
            {
                asks.push(Asks::Run("addins.remove".into(), json!({"id": a.id})));
                self.installed_pick = None;
                self.stale = true;
                self.message = Some((Tone::Neutral, tl!("Removed {name}.").replace("{name}", &a.name)));
            }
        });

        Section::fixed(tl!("Store")).show(ui, |ui, _| {
            labelled(ui, tl!("Store address:"), |name, ui| {
                TextField::new(name, Bind::bound(&mut self.store)).placeholder(Label::from("https://…".to_string())).show(ui)
            });
            Row::new().show(ui, |ui, _| {
                if Button::new(Label::from(tl!("Use This Store").to_string())).show(ui).clicked() {
                    match addins::store_url(&self.store) {
                        Ok(url) => {
                            self.store = url.clone();
                            asks.push(Asks::Run("addins.storeUrl".into(), json!({"url": url})));
                            self.entries.clear();
                            self.message = None;
                            if !url.is_empty() {
                                self.list_store(&ctx, url);
                            }
                        }
                        Err(e) => self.message = Some((Tone::Bad, e)),
                    }
                }
                let busy = self.listing.running();
                if Button::new(Label::from(tl!("Refresh").to_string())).enabled(!self.listed.is_empty() && !busy).show(ui).clicked() {
                    self.message = None;
                    self.list_store(&ctx, self.listed.clone());
                }
            });
            if self.listing.running() {
                Text::new(Label::from(tl!("Reading the store…").to_string())).show(ui);
            }
            let rows: Vec<String> = self
                .entries
                .iter()
                .map(|e| {
                    let mut row = format!("{} {} — {}", e.name, e.version, e.publisher);
                    if self.installed.iter().any(|a| a.id == e.id) {
                        row.push_str(&format!(" ({})", tl!("installed")));
                    }
                    if !e.description.is_empty() {
                        row.push_str(&format!(": {}", e.description));
                    }
                    row
                })
                .collect();
            let empty =
                if self.listed.is_empty() { tl!("Type your store's address, then Use This Store.") } else { tl!("The store lists no add-ins.") };
            pick_list(ui, tl!("Add-ins in the store:"), empty, &rows, &mut self.store_pick, 8);
            let entry = self.store_pick.and_then(|i| self.entries.get(i)).cloned();
            let busy = self.inspecting.running();
            if Button::new(Label::from(tl!("Install…").to_string())).enabled(entry.is_some() && !busy).show(ui).clicked()
                && let Some(e) = entry
            {
                self.inspect(&ctx, e.download);
            }
        });

        Section::fixed(tl!("Install from a folder, file or address")).show(ui, |ui, _| {
            labelled(ui, tl!("Add-in:"), |name, ui| {
                TextField::new(name, Bind::bound(&mut self.source))
                    .placeholder(Label::from(tl!("A folder, addin.json, .zip or https:// address").to_string()))
                    .show(ui)
            });
            let busy = self.inspecting.running();
            if Button::new(Label::from(tl!("Install…").to_string())).enabled(!self.source.trim().is_empty() && !busy).show(ui).clicked() {
                self.inspect(&ctx, self.source.trim().to_string());
            }
        });
        true
    }
}

// ---------------------------------------------------------------------------------------------
// Translate

/// The languages Translate offers: tag and English name (translated when shown). An add-in may know others; scripts
/// can give any tag to `review.translate`.
const LANGUAGES: [(&str, &str); 24] = [
    ("ar", "Arabic"),
    ("zh-Hans", "Chinese (Simplified)"),
    ("zh-Hant", "Chinese (Traditional)"),
    ("cs", "Czech"),
    ("da", "Danish"),
    ("nl", "Dutch"),
    ("en", "English"),
    ("fi", "Finnish"),
    ("fr", "French"),
    ("de", "German"),
    ("el", "Greek"),
    ("he", "Hebrew"),
    ("hi", "Hindi"),
    ("hu", "Hungarian"),
    ("id", "Indonesian"),
    ("it", "Italian"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("ru", "Russian"),
    ("es", "Spanish"),
    ("sv", "Swedish"),
    ("tr", "Turkish"),
];

/// Review › Language › Translate: the selection, the language to translate it to, the add-in's translation, and
/// Insert (replace the selection) or Copy.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct TranslateForm {
    /// The language tag to translate to.
    pub to: String,
    /// The language tag of the text; `auto` lets the add-in tell.
    pub from: String,
    /// The text to translate: the selection when the dialog opened.
    #[serde(skip)]
    text: String,
    /// The translation, once the add-in gave it.
    pub translation: Option<String>,
    /// The `to` the translation is in.
    #[serde(skip)]
    asked: Option<(String, String)>,
    #[serde(skip)]
    job: Job<String>,
    #[serde(skip)]
    message: Option<String>,
    /// The translation add-in's name; `None` when none is installed.
    #[serde(skip)]
    translator: Option<String>,
    #[serde(skip)]
    opened: bool,
}

impl TranslateForm {
    fn ask(&mut self, ctx: &egui::Context) {
        let Ok(host) = host_or_reason() else { return };
        let (text, to) = (self.text.clone(), self.to.clone());
        let from = (self.from != "auto" && !self.from.is_empty()).then(|| self.from.clone());
        self.asked = Some((to.clone(), self.from.clone()));
        self.translation = None;
        self.message = None;
        self.job = Job::start(ctx, move || {
            let addin = addins::pick(host.as_ref(), TRANSLATE, None)?;
            let answer =
                host.call(&addin.id, "translate", &json!({"text": text, "to": to, "from": from})).map_err(|e| format!("{}: {e}", addin.name))?;
            answer.get("text").and_then(Value::as_str).map(str::to_string).ok_or_else(|| format!("{} gave no translation", addin.name))
        });
    }
}

impl WordForm for TranslateForm {
    fn key(&self) -> &'static str {
        "translate"
    }

    fn title(&self) -> Label {
        tl!("Translate").into()
    }

    fn ok_label(&self) -> Option<Label> {
        Some(tl!("Insert").into())
    }

    fn prepare(&mut self, app: &WordApp) {
        if !self.opened {
            self.opened = true;
            self.text = app.session.selected_text();
            if self.to.is_empty() {
                self.to = "en".into();
            }
            if self.from.is_empty() {
                self.from = "auto".into();
            }
        }
        self.translator = addins::host().and_then(|h| addins::pick(h.as_ref(), TRANSLATE, None).ok()).map(|a| a.name);
    }

    fn body(&mut self, ui: &mut Ui, _cx: &mut FormCx<'_, '_>, asks: &mut Vec<Asks>) -> bool {
        let Some(translator) = self.translator.clone() else {
            let why = if addins::host().is_some() { addins::none_installed(TRANSLATE) } else { addins::unavailable() };
            Notice::new(Tone::Neutral, Label::from(crate::i18n::t(&why).to_string())).layout(NoticeLayout::Inline).show(ui);
            if addins::host().is_some() && Button::new(Label::from(tl!("Get Add-ins…").to_string())).show(ui).clicked() {
                asks.push(Asks::Open("addins".into(), Value::Null));
            }
            return false;
        };
        if self.text.trim().is_empty() {
            Notice::new(Tone::Neutral, Label::from(tl!("Select the text to translate, then open Translate again.").to_string()))
                .layout(NoticeLayout::Inline)
                .show(ui);
            return false;
        }
        let mut to: Vec<Entry<String>> = LANGUAGES.iter().map(|(t, n)| Entry::new(t.to_string(), Label::from(tl!(n).to_string()))).collect();
        if !LANGUAGES.iter().any(|(t, _)| *t == self.to) {
            to.push(Entry::new(self.to.clone(), Label::from(self.to.clone())));
        }
        let mut from = vec![Entry::new("auto".to_string(), Label::from(tl!("Detect the language").to_string()))];
        from.extend(to.iter().cloned());
        labelled(ui, tl!("From:"), |name, ui| Select::new(name, Bind::bound(&mut self.from), &from).show(ui));
        labelled(ui, tl!("To:"), |name, ui| Select::new(name, Bind::bound(&mut self.to), &to).show(ui));
        let mut shown = self.text.clone();
        labelled(ui, tl!("Selected text:"), |name, ui| TextField::new(name, Bind::bound(&mut shown)).lines(4).wraps().enabled(false).show(ui));
        let ctx = ui.ctx().clone();
        match self.job.take() {
            Some(Ok(t)) => self.translation = Some(t),
            Some(Err(e)) => self.message = Some(e),
            None => {}
        }
        if !self.job.running() && self.asked.as_ref() != Some(&(self.to.clone(), self.from.clone())) {
            self.ask(&ctx);
        }
        if self.job.running() {
            Text::new(Label::from(tl!("{addin} is translating…").replace("{addin}", &translator))).show(ui);
        }
        if let Some(m) = &self.message {
            Notice::new(Tone::Bad, Label::from(m.clone())).layout(NoticeLayout::Inline).show(ui);
            if Button::new(Label::from(tl!("Try Again").to_string())).show(ui).clicked() {
                self.ask(&ctx);
            }
        }
        if let Some(t) = &self.translation {
            let mut shown = t.clone();
            labelled(ui, tl!("Translation:"), |name, ui| TextField::new(name, Bind::bound(&mut shown)).lines(6).wraps().enabled(false).show(ui));
            Text::new(Label::from(tl!("Translated by {addin}.").replace("{addin}", &translator))).show(ui);
        }
        self.translation.is_some()
    }

    fn commands(&self) -> Vec<(String, Value)> {
        let Some(t) = &self.translation else { return Vec::new() };
        vec![("review.translate".into(), json!({"to": self.to, "from": self.from, "translation": t, "insert": true}))]
    }

    fn extra_buttons(&self) -> Vec<FooterButton> {
        vec![FooterButton::new(Label::from(tl!("Copy").to_string()), DialogRole::Other).enabled(self.translation.is_some())]
    }

    fn applied(&mut self, app: &mut WordApp, filed: Filed, outcome: Result<&[Value], &str>) {
        match (filed, outcome) {
            (Filed::Extra(_), _) => {
                if let (Some(t), Some(ctx)) = (&self.translation, app.ctx.clone()) {
                    let _ = ClipboardHandle::of(&ctx).offer(&[ClipItem::Text(Arc::from(t.as_str()))]);
                    app.status(tl!("Copied the translation."));
                }
            }
            (Filed::Ok, Ok(_)) => app.status(tl!("Replaced the selection with its translation.")),
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Dictate

/// Home › Voice › Dictate: the built-in recogniser's model (download it after agreeing, its progress, or Ready), the
/// language, Start/Stop Listening, and transcribing a WAV recording into the document at the caret
/// ([`crate::dictation`]). A speech add-in is used for recordings when the model isn't downloaded.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct DictateForm {
    /// The language picked: `editing`, `auto` or a Whisper code.
    pub language: String,
    /// The model picked: `base`, `tiny` or `small`.
    pub model: String,
    /// The speech add-in's name; `None` when none is installed.
    #[serde(skip)]
    recogniser: Option<String>,
    /// The picked model's state: `ready`, `missing`, `damaged`, `unavailable`.
    #[serde(skip)]
    model_state: String,
    #[serde(skip)]
    problem: Option<String>,
    /// How far the download has got, while it runs.
    #[serde(skip)]
    downloading: Option<f32>,
    /// The download is waiting for the person's yes.
    #[serde(skip)]
    confirming: bool,
    #[serde(skip)]
    listening: bool,
    #[serde(skip)]
    finishing: bool,
    #[serde(skip)]
    hearing: bool,
    #[serde(skip)]
    pending: usize,
    #[serde(skip)]
    message: Option<String>,
    /// Whether a recording is being transcribed.
    #[serde(skip)]
    busy: bool,
}

impl DictateForm {
    fn model_section(&mut self, ui: &mut Ui, asks: &mut Vec<Asks>) {
        let Some(m) = wordcraft_speech::model(&self.model) else { return };
        let size = wordcraft_speech::megabytes(m.download_size());
        Section::fixed(tl!("Speech model")).show(ui, |ui, _| {
            let models: Vec<Entry<String>> = wordcraft_speech::MODELS
                .iter()
                .map(|m| {
                    let label = crate::i18n::fmt(tl!("{name}, {size}"), &[("name", m.name), ("size", &wordcraft_speech::megabytes(m.download_size()))]);
                    Entry::new(m.id.to_string(), Label::from(label))
                })
                .collect();
            let before = self.model.clone();
            labelled(ui, tl!("Model:"), |name, ui| Select::new(name, Bind::bound(&mut self.model), &models).enabled(self.downloading.is_none() && !self.listening).show(ui));
            if self.model != before {
                asks.push(Asks::Run("ui.dictate".into(), json!({"action": "model", "model": self.model})));
                self.confirming = false;
            }
            if let Some(done) = self.downloading {
                Text::new(Label::from(crate::i18n::fmt(tl!("Downloading {size}… {percent}%"), &[("size", &size), ("percent", &((done * 100.0) as u32).to_string())]))).show(ui);
                Progress::new(done).show(ui);
                if Button::new(Label::from(tl!("Cancel Download").to_string())).show(ui).clicked() {
                    asks.push(Asks::Run("ui.dictate".into(), json!({"action": "cancel"})));
                }
                return;
            }
            match self.model_state.as_str() {
                "ready" => {
                    Text::new(Label::from(tl!("Ready. Speech is recognised on this computer; nothing is sent anywhere.").to_string())).show(ui);
                    if Button::new(Label::from(tl!("Remove Speech Model").to_string())).enabled(!self.listening).show(ui).clicked() {
                        asks.push(Asks::Run("tools.speechModel".into(), json!({"action": "remove", "model": self.model})));
                    }
                }
                "unavailable" => {
                    Notice::new(Tone::Neutral, Label::from(crate::i18n::t(&wordcraft_speech::unavailable()).to_string())).layout(NoticeLayout::Inline).show(ui);
                }
                state => {
                    let said = if state == "damaged" {
                        crate::i18n::fmt(tl!("The speech model is damaged ({why}). Download it again."), &[("why", self.problem.as_deref().unwrap_or_default())])
                    } else {
                        tl!("Not downloaded.").to_string()
                    };
                    Text::new(Label::from(said)).show(ui);
                    if !self.confirming {
                        let label = crate::i18n::fmt(tl!("Download speech model ({size})…"), &[("size", &size)]);
                        if Button::new(Label::from(label)).show(ui).clicked() {
                            self.confirming = true;
                        }
                        return;
                    }
                    let question = crate::i18n::fmt(
                        tl!("Download {name}? {size} from {source}, under the {licence} licence. It is kept in TuraWord's settings folder and needs about {memory} of memory while dictating."),
                        &[("name", m.name), ("size", &size), ("source", &m.source()), ("licence", m.licence), ("memory", &wordcraft_speech::megabytes(m.memory))],
                    );
                    Notice::new(Tone::Neutral, Label::from(question)).layout(NoticeLayout::Inline).show(ui);
                    Row::new().show(ui, |ui, _| {
                        if Button::new(Label::from(tl!("Download").to_string())).show(ui).clicked() {
                            asks.push(Asks::Run("ui.dictate".into(), json!({"action": "download"})));
                            self.confirming = false;
                        }
                        if Button::new(Label::from(tl!("Don't Download").to_string())).show(ui).clicked() {
                            self.confirming = false;
                        }
                    });
                }
            }
        });
    }
}

impl WordForm for DictateForm {
    fn key(&self) -> &'static str {
        "dictate"
    }

    fn title(&self) -> Label {
        tl!("Dictate").into()
    }

    fn buttons(&self) -> FormButtons {
        FormButtons::Close
    }

    fn commands(&self) -> Vec<(String, Value)> {
        Vec::new()
    }

    fn prepare(&mut self, app: &WordApp) {
        let d = &app.dictation;
        self.recogniser = addins::host().and_then(|h| addins::pick(h.as_ref(), SPEECH, None).ok()).map(|a| a.name);
        self.busy = d.running();
        self.language = d.language.clone();
        self.model = d.model.to_string();
        let (state, problem) = wordcraft_speech::model(d.model).map_or(("missing", None), crate::dictation::model_state);
        self.model_state = state.to_string();
        self.problem = problem;
        self.downloading = d.download.as_ref().map(|x| x.fraction());
        self.listening = d.listening();
        self.finishing = d.finishing();
        self.hearing = d.hearing;
        self.pending = d.pending;
        self.message = d.message.clone();
    }

    fn body(&mut self, ui: &mut Ui, _cx: &mut FormCx<'_, '_>, asks: &mut Vec<Asks>) -> bool {
        if let Some(m) = &self.message {
            Notice::new(Tone::Neutral, Label::from(m.clone())).layout(NoticeLayout::Inline).show(ui);
        }
        self.model_section(ui, asks);
        let ready = self.model_state == "ready";

        let mut languages = vec![
            Entry::new("editing".to_string(), Label::from(tl!("The editing language").to_string())),
            Entry::new("auto".to_string(), Label::from(tl!("Detect the language").to_string())),
        ];
        languages.extend(wordcraft_speech::LANGUAGES.iter().map(|(c, n)| Entry::new(c.to_string(), Label::from(tl!(n).to_string()))));
        let before = self.language.clone();
        labelled(ui, tl!("Language:"), |name, ui| Select::new(name, Bind::bound(&mut self.language), &languages).enabled(!self.listening).show(ui));
        if self.language != before {
            asks.push(Asks::Run("ui.dictate".into(), json!({"action": "language", "language": self.language})));
        }

        Section::fixed(tl!("Microphone")).show(ui, |ui, _| {
            if !crate::dictation::MICROPHONE {
                Text::new(Label::from(
                    tl!("Live dictation from the microphone isn't in this build of TuraWord yet. Transcribe a recording instead.").to_string(),
                ))
                .show(ui);
                return;
            }
            let (label, action) = if self.listening { (tl!("Stop Listening"), "stop") } else { (tl!("Start Listening"), "listen") };
            if Button::new(Label::from(label.to_string())).enabled(ready || self.listening).show(ui).clicked() {
                asks.push(Asks::Run("ui.dictate".into(), json!({"action": action})));
            }
            let state = if self.listening && self.hearing {
                tl!("Listening… hearing speech.")
            } else if self.listening {
                tl!("Listening… speak, then pause: each phrase goes in at the caret.")
            } else if self.finishing || self.pending > 0 {
                tl!("Typing what was said…")
            } else if ready {
                tl!("Not listening. The Dictate button on the ribbon also starts and stops listening.")
            } else {
                tl!("Download the speech model to dictate from the microphone.")
            };
            Text::new(Label::from(state.to_string())).show(ui);
        });

        Section::fixed(tl!("Recording")).show(ui, |ui, _| {
            let by = if ready { Some(tl!("TuraWord's speech model").to_string()) } else { self.recogniser.clone() };
            if Button::new(Label::from(tl!("Transcribe an audio file…").to_string())).enabled(!self.busy && by.is_some()).show(ui).clicked() {
                asks.push(Asks::Run("ui.dictateFile".into(), json!({})));
            }
            Text::new(Label::from(tl!("A WAV file, 16-bit PCM, mono or stereo, at most 32 MB. The words go in at the caret.").to_string())).show(ui);
            match &by {
                Some(by) if self.busy => {
                    Text::new(Label::from(crate::i18n::fmt(tl!("{addin} is transcribing the recording…"), &[("addin", by)]))).show(ui);
                }
                Some(by) => {
                    Text::new(Label::from(crate::i18n::fmt(tl!("Speech is transcribed by {addin}."), &[("addin", by)]))).show(ui);
                }
                None => {
                    Text::new(Label::from(tl!("Download the speech model, or install a speech add-in, to transcribe recordings.").to_string()))
                        .show(ui);
                    if addins::host().is_some() && Button::new(Label::from(tl!("Get Add-ins…").to_string())).show(ui).clicked() {
                        asks.push(Asks::Open("addins".into(), Value::Null));
                    }
                }
            }
        });
        true
    }
}

// ---------------------------------------------------------------------------------------------
// Online Pictures

/// A thumbnail decoded on the job's thread.
type Thumb = Option<([usize; 2], Vec<u8>)>;

/// Largest thumbnail fetched, bytes, and its longest side once decoded, pixels.
const MAX_THUMB_BYTES: usize = 4 << 20;
const THUMB_SIDE: u32 = 160;

fn thumbnail(host: &dyn AddinHost, r: &Value) -> Thumb {
    let bytes = if let Some(d) = r.get("thumbnailData").and_then(Value::as_str) {
        wordcraft_engine::cmd::insert::base64_decode(d)?
    } else if let Some(url) = r.get("thumbnail").and_then(Value::as_str) {
        host.fetch(url, MAX_THUMB_BYTES).ok()?
    } else {
        picture_bytes(Some(host), r).ok()?
    };
    let img = wordcraft_geom::picture::decode_memory(&bytes).ok()?.thumbnail(THUMB_SIDE, THUMB_SIDE).to_rgba8();
    Some(([img.width() as usize, img.height() as usize], img.into_raw()))
}

/// Insert › Online Pictures: a search box, the pictures add-in's results with their thumbnails, and Insert.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct OnlinePicturesForm {
    pub query: String,
    pub selected: Option<usize>,
    #[serde(skip)]
    results: Vec<Value>,
    #[serde(skip)]
    thumbs: Vec<Option<egui::TextureHandle>>,
    #[serde(skip)]
    searching: Job<Vec<Value>>,
    #[serde(skip)]
    loading_thumbs: Job<Vec<Thumb>>,
    #[serde(skip)]
    downloading: Job<(usize, Vec<u8>)>,
    /// The picked result's picture, downloaded: (result, base64).
    #[serde(skip)]
    ready: Option<(usize, String)>,
    #[serde(skip)]
    message: Option<String>,
    #[serde(skip)]
    library: Option<String>,
}

impl OnlinePicturesForm {
    fn search(&mut self, ctx: &egui::Context) {
        let Ok(host) = host_or_reason() else { return };
        let query = self.query.trim().to_string();
        self.results.clear();
        self.thumbs.clear();
        self.selected = None;
        self.ready = None;
        self.message = None;
        self.searching = Job::start(ctx, move || {
            let addin = addins::pick(host.as_ref(), PICTURES, None)?;
            picture_search(host.as_ref(), &addin, &query, 30)
        });
    }

    fn take_jobs(&mut self, ctx: &egui::Context) {
        match self.searching.take() {
            Some(Ok(results)) => {
                if results.is_empty() {
                    self.message = Some(tl!("Nothing found. Try other words.").to_string());
                }
                self.thumbs = vec![None; results.len()];
                self.results = results.clone();
                if let Ok(host) = host_or_reason() {
                    self.loading_thumbs = Job::start(ctx, move || Ok(results.iter().map(|r| thumbnail(host.as_ref(), r)).collect()));
                }
            }
            Some(Err(e)) => self.message = Some(e),
            None => {}
        }
        if let Some(Ok(thumbs)) = self.loading_thumbs.take() {
            self.thumbs = thumbs
                .into_iter()
                .enumerate()
                .map(|(i, t)| {
                    t.map(|(size, rgba)| {
                        ctx.load_texture(
                            format!("wordcraft.onlinePicture.{i}"),
                            egui::ColorImage::from_rgba_unmultiplied(size, &rgba),
                            egui::TextureOptions::LINEAR,
                        )
                    })
                })
                .collect();
        }
        match self.downloading.take() {
            Some(Ok((at, bytes))) => self.ready = Some((at, wordcraft_engine::cmd::insert::base64_encode(&bytes))),
            Some(Err(e)) => self.message = Some(tl!("The picture couldn't be downloaded: {why}").replace("{why}", &e)),
            None => {}
        }
        // The picked picture is downloaded as soon as it is picked, so Insert doesn't wait.
        if let Some(at) = self.selected
            && self.ready.as_ref().is_none_or(|(r, _)| *r != at)
            && !self.downloading.running()
            && let Some(r) = self.results.get(at).cloned()
            && let Ok(host) = host_or_reason()
        {
            self.ready = None;
            self.downloading = Job::start(ctx, move || picture_bytes(Some(host.as_ref()), &r).map(|b| (at, b)));
        }
    }
}

impl WordForm for OnlinePicturesForm {
    fn key(&self) -> &'static str {
        "onlinePictures"
    }

    fn title(&self) -> Label {
        tl!("Online Pictures").into()
    }

    fn ok_label(&self) -> Option<Label> {
        Some(tl!("Insert").into())
    }

    fn collection_body(&self) -> bool {
        true
    }

    fn prepare(&mut self, _app: &WordApp) {
        self.library = addins::host().and_then(|h| addins::pick(h.as_ref(), PICTURES, None).ok()).map(|a| a.name);
    }

    fn body(&mut self, ui: &mut Ui, _cx: &mut FormCx<'_, '_>, asks: &mut Vec<Asks>) -> bool {
        let Some(library) = self.library.clone() else {
            let why = if addins::host().is_some() { addins::none_installed(PICTURES) } else { addins::unavailable() };
            Notice::new(Tone::Neutral, Label::from(crate::i18n::t(&why).to_string())).layout(NoticeLayout::Inline).show(ui);
            if addins::host().is_some() && Button::new(Label::from(tl!("Get Add-ins…").to_string())).show(ui).clicked() {
                asks.push(Asks::Open("addins".into(), Value::Null));
            }
            return false;
        };
        let ctx = ui.ctx().clone();
        self.take_jobs(&ctx);
        let mut go = false;
        Row::new().show(ui, |ui, _| {
            let typed = labelled(ui, tl!("Search {library}:").replace("{library}", &library), |name, ui| {
                TextField::search(name, Bind::bound(&mut self.query)).submits().show(ui)
            });
            go |= typed.is_some_and(|o| o.submitted);
            go |= Button::new(Label::from(tl!("Search").to_string())).enabled(!self.query.trim().is_empty()).show(ui).clicked();
        });
        if go && !self.query.trim().is_empty() {
            self.search(&ctx);
        }
        if self.searching.running() {
            Text::new(Label::from(tl!("Searching…").to_string())).show(ui);
        }
        if let Some(m) = &self.message {
            Notice::new(Tone::Bad, Label::from(m.clone())).layout(NoticeLayout::Inline).show(ui);
        }
        let keys: Vec<usize> = (0..self.results.len()).collect();
        let source = keyed(keys.as_slice(), |i: &usize| *i);
        let (results, thumbs) = (&self.results, &self.thumbs);
        let shown = List::<usize>::new(Label::from(tl!("Pictures found:").to_string()))
            .select(SelectMode::Single)
            .max_rows(6)
            .empty(Label::from(tl!("Type what you're looking for, then Search.").to_string()))
            .selection(Bind::given(selection_of(self.selected)))
            .show_items(ui, &source, &mut |i, _| {
                let r = results.get(*i);
                let title = r.and_then(|r| r.get("title")).and_then(Value::as_str).filter(|t| !t.is_empty()).unwrap_or(tl!("Untitled picture"));
                let mut row = ListRow::new(Label::from(title.to_string()));
                if let Some(credit) = r.and_then(|r| r.get("credit")).and_then(Value::as_str) {
                    row = row.trailing(Label::from(credit.to_string()));
                }
                let tex = thumbs.get(*i).cloned().flatten().map(|t| t.id());
                row.thumb(ThumbSize::Large, move |cx, rect| {
                    if let Some(tex) = tex {
                        cx.painter.image(tex, rect, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)), egui::Color32::WHITE);
                    }
                })
            });
        select_from(shown.events, &mut self.selected);
        let ready = self.ready.as_ref().is_some_and(|(at, _)| Some(*at) == self.selected);
        if self.selected.is_some() && !ready && self.downloading.running() {
            Text::new(Label::from(tl!("Downloading the picture…").to_string())).show(ui);
        }
        Text::new(Label::from(
            tl!("Pictures come from {library}. Check that you may use a picture before you publish it.").replace("{library}", &library),
        ))
        .show(ui);
        ready
    }

    fn commands(&self) -> Vec<(String, Value)> {
        let Some((at, data)) = &self.ready else { return Vec::new() };
        let Some(r) = self.results.get(*at) else { return Vec::new() };
        let mut result = json!({"data": data, "title": r.get("title"), "credit": r.get("credit")});
        if let Some(m) = result.as_object_mut() {
            m.retain(|_, v| !v.is_null());
        }
        vec![("insert.onlinePicture".into(), json!({"result": result}))]
    }
}

// ---------------------------------------------------------------------------------------------
// Proofing add-ins' issues

/// Review › Proofing › Check with Add-ins: what the proofing add-ins found, with Go To, Change and Ignore.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct AddinIssuesForm {
    pub selected: Option<usize>,
    /// The suggestion Change uses, of the picked issue's.
    pub suggestion: usize,
    #[serde(skip)]
    issues: Vec<Value>,
    #[serde(skip)]
    paths: Vec<DocPath>,
    #[serde(skip)]
    job: Job<Vec<(AddinInfo, Result<Value, String>)>>,
    #[serde(skip)]
    errors: Vec<String>,
    #[serde(skip)]
    checked: bool,
    #[serde(skip)]
    start_check: bool,
}

impl AddinIssuesForm {
    /// Starts checking the document as it is in `app`.
    fn check(&mut self, app: &WordApp) {
        let ctx = app.ctx.clone().unwrap_or_default();
        let (paths, params) = check_request(&app.session);
        self.paths = paths;
        self.issues.clear();
        self.errors.clear();
        self.selected = None;
        self.checked = false;
        let Ok(host) = host_or_reason() else {
            self.job = Job::done(Err(addins::unavailable()));
            return;
        };
        self.job = Job::start(&ctx, move || {
            let checkers = addins::with_capability(host.as_ref(), PROOFING);
            if checkers.is_empty() {
                return Err(addins::none_installed(PROOFING));
            }
            Ok(checkers.into_iter().map(|a| (a.clone(), host.call(&a.id, "check", &params))).collect())
        });
    }
}

impl WordForm for AddinIssuesForm {
    fn key(&self) -> &'static str {
        "addinIssues"
    }

    fn title(&self) -> Label {
        tl!("Check with Add-ins").into()
    }

    fn buttons(&self) -> FormButtons {
        FormButtons::Close
    }

    fn commands(&self) -> Vec<(String, Value)> {
        Vec::new()
    }

    fn prepare(&mut self, app: &WordApp) {
        if std::mem::take(&mut self.start_check) || (!self.checked && self.job == Job::default()) {
            self.check(app);
        }
        match self.job.take() {
            Some(Ok(answers)) => {
                for (addin, answer) in answers {
                    match answer {
                        Ok(a) => self.issues.extend(check_issues(&app.session, &self.paths, &addin, &a)),
                        Err(e) => self.errors.push(format!("{}: {e}", addin.name)),
                    }
                }
                self.checked = true;
            }
            Some(Err(e)) => {
                self.errors.push(e);
                self.checked = true;
            }
            None => {}
        }
    }

    fn body(&mut self, ui: &mut Ui, _cx: &mut FormCx<'_, '_>, asks: &mut Vec<Asks>) -> bool {
        for e in &self.errors {
            Notice::new(Tone::Bad, Label::from(crate::i18n::t(e).to_string())).layout(NoticeLayout::Inline).show(ui);
        }
        if self.job.running() {
            Text::new(Label::from(tl!("Checking the document…").to_string())).show(ui);
        }
        let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        let rows: Vec<String> = self.issues.iter().map(|i| format!("“{}” — {} ({})", s(i, "text"), s(i, "message"), s(i, "addinName"))).collect();
        let empty = if self.checked && self.errors.is_empty() { tl!("The add-ins found nothing to change.") } else { tl!("No issues yet.") };
        let before = self.selected;
        pick_list(ui, tl!("Issues found:"), empty, &rows, &mut self.selected, 10);
        if self.selected != before {
            self.suggestion = 0;
        }
        let picked = self.selected.and_then(|i| self.issues.get(i)).cloned();
        let suggestions: Vec<String> = picked
            .as_ref()
            .and_then(|i| i.get("suggestions"))
            .and_then(Value::as_array)
            .map(|v| v.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        if !suggestions.is_empty() {
            let entries: Vec<Entry<usize>> = suggestions.iter().enumerate().map(|(i, t)| Entry::new(i, Label::from(t.clone()))).collect();
            labelled(ui, tl!("Change to:"), |name, ui| Select::new(name, Bind::bound(&mut self.suggestion), &entries).show(ui));
        }
        Row::new().show(ui, |ui, _| {
            if Button::new(Label::from(tl!("Go To").to_string())).enabled(picked.is_some()).show(ui).clicked()
                && let Some(i) = &picked
            {
                asks.push(Asks::Run("select.range".into(), json!({"anchor": i["start"], "focus": i["end"]})));
            }
            let replacement = suggestions.get(self.suggestion).cloned();
            if Button::new(Label::from(tl!("Change").to_string())).enabled(replacement.is_some()).show(ui).clicked()
                && let (Some(i), Some(r), Some(at)) = (&picked, replacement, self.selected)
            {
                asks.push(Asks::Run("review.addinFix".into(), json!({"start": i["start"], "end": i["end"], "text": i["text"], "replacement": r})));
                // Later issues in the paragraph moved: check again for their places.
                self.issues.remove(at);
                self.start_check = true;
            }
            if Button::new(Label::from(tl!("Ignore").to_string())).enabled(picked.is_some()).show(ui).clicked()
                && let Some(at) = self.selected
            {
                self.issues.remove(at);
                self.selected = None;
            }
            if Button::new(Label::from(tl!("Check Again").to_string())).enabled(!self.job.running()).show(ui).clicked() {
                self.start_check = true;
            }
        });
        true
    }
}

/// Opens an add-in dialog by name.
pub(super) fn open(app: &mut WordApp, name: &str, _params: &Value, parent: Option<DialogId>) -> Option<DialogId> {
    match name {
        "addins" => Some(open_form(app, parent, AddinsForm::default())),
        "translate" => Some(open_form(app, parent, TranslateForm::default())),
        "onlinePictures" => Some(open_form(app, parent, OnlinePicturesForm::default())),
        "addinIssues" => Some(open_form(app, parent, AddinIssuesForm::default())),
        "dictate" => Some(open_form(app, parent, DictateForm::default())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use wordcraft_engine::Session;
    use wordcraft_engine::addins::with_host;

    use super::*;

    /// A translator that reverses the text.
    struct Reverser;

    impl AddinHost for Reverser {
        fn list(&self) -> Vec<AddinInfo> {
            vec![AddinInfo { id: "rev".into(), name: "Reverser".into(), capabilities: vec![TRANSLATE.into()], ..Default::default() }]
        }
        fn call(&self, _: &str, _: &str, p: &Value) -> Result<Value, String> {
            Ok(json!({"text": p["text"].as_str().unwrap_or("").chars().rev().collect::<String>()}))
        }
        fn inspect(&self, _: &str) -> Result<AddinInfo, String> {
            Err("no".into())
        }
        fn install(&self, _: &str) -> Result<AddinInfo, String> {
            Err("no".into())
        }
        fn remove(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn store_index(&self, _: &str) -> Result<Vec<StoreEntry>, String> {
            Ok(Vec::new())
        }
        fn fetch(&self, _: &str, _: usize) -> Result<Vec<u8>, String> {
            Err("no".into())
        }
    }

    /// Translate's Insert stays off until the add-in has answered, then replaces the selection with the translation.
    #[test]
    fn translate_inserts_the_addins_translation() {
        with_host(Arc::new(Reverser), || {
            let mut s = Session::new(wordcraft_doc::Document::from_text("stressed"));
            s.run("select.all", &json!({})).unwrap();
            let mut app = WordApp::new(s, crate::Services::default());
            let mut form = TranslateForm::default();
            form.prepare(&app);
            assert_eq!(form.translator.as_deref(), Some("Reverser"));
            assert!(form.commands().is_empty(), "nothing to insert before the translation");
            form.job = Job::done(Ok("desserts".into()));
            form.translation = form.job.take().and_then(Result::ok);
            for (id, params) in form.commands() {
                app.session.run(&id, &params).unwrap();
            }
            assert_eq!(app.session.doc.plain_text(wordcraft_doc::StoryRef::Body).trim(), "desserts");
        });
    }

    /// Without a host, the dialogs say add-ins aren't available instead of offering what can't work.
    #[test]
    fn the_addin_dialogs_open_and_say_when_there_are_no_addins() {
        let app = WordApp::new(Session::new(wordcraft_doc::Document::from_text("Text")), crate::Services::default());
        let mut h = crate::dialogs::host::testing::harness(app);
        for name in ["addins", "translate", "onlinePictures", "addinIssues", "dictate"] {
            let opened = crate::dialogs::open(h.state_mut(), name, &json!({}));
            assert!(opened.is_some(), "{name} opens");
            h.run_steps(3);
            let ctx = h.ctx.clone();
            crate::dialogs::host::close_all(h.state_mut(), &ctx);
            h.run_steps(2);
        }
        let mut form = AddinsForm::default();
        form.prepare(h.state());
        assert!(!form.available, "no host in this test");
    }
}
