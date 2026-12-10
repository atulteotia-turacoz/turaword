//! The Dictate pane (Home › Voice › Dictate): a task pane beside the page, so the words typed at the caret stay in
//! sight while dictating. It shows whether TuraWord is listening (in words, not colour alone) and the last phrase
//! heard; the speech model (download after agreeing, its progress and Cancel, or Remove), the model and language
//! pickers, Start/Stop Listening, Transcribe an Audio File… and the speech add-in. Every button runs `ui.dictate`,
//! `ui.dictateFile` or `tools.speechModel` ([`crate::dictation`]), so the control channel can do what the pane does.
//!
//! The page keeps the keyboard while listening: a pointer press on a button here gives it back to the page, so the
//! caret stays where the words go in.

use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::{Progress, Text};
use craft::ui::layout_components::Row;
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::pickers::Select;
use craft::ui::runtime::env::Label;
use craft::ui::runtime::focus::{self, FocusTarget};
use craft::ui::sections::Section;
use egui::{Id, Ui};
use serde_json::{Value, json};
use wordcraft_engine::addins::{self, SPEECH};

use crate::WordApp;
use crate::dialogs::host::captioned;

/// What a press in the pane asks for; run after drawing, with the app free.
enum Ask {
    Run(&'static str, Value),
    Confirm(bool),
    GetAddins,
}

/// The pane body. The pane area scrolls it, so it brings no scroll area of its own.
pub(crate) fn show(app: &mut WordApp, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    // A press made with the keys keeps the keyboard in the pane; a pointer press hands it back to the page.
    let by_key = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. })));
    let ids = Ids { listen: app.window_id("dictate_pane_listen"), model: app.window_id("dictate_pane_model") };
    let mut asks = Vec::new();
    body(app, ui, &ids, &mut asks);

    // The pane was opened from the keyboard: its first control takes the keyboard, kept until a pass takes it.
    if app.dictation.focus_pane {
        let ready = model_ready(app);
        let target = if crate::dictation::MICROPHONE && (ready || app.dictation.listening()) { ids.listen } else { ids.model };
        if focus::request(&ctx, FocusTarget::Id(target)) {
            app.dictation.focus_pane = false;
        }
    }

    let pressed = !asks.is_empty();
    for ask in asks {
        match ask {
            Ask::Run(id, params) => {
                if let Err(e) = app.run(id, params) {
                    app.status(e);
                }
            }
            Ask::Confirm(on) => app.dictation.confirming = on,
            Ask::GetAddins => {
                let _ = crate::dialogs::open(app, "addins", &Value::Null);
            }
        }
    }
    if pressed && !by_key {
        app.canvas.focus_page(&ctx);
    }
}

/// The ids of the controls that take the keyboard when the pane opens from the keys.
struct Ids {
    listen: Id,
    model: Id,
}

fn model_ready(app: &WordApp) -> bool {
    wordcraft_speech::model(app.dictation.model).is_some_and(|m| crate::dictation::model_state(m).0 == "ready")
}

fn body(app: &WordApp, ui: &mut Ui, ids: &Ids, asks: &mut Vec<Ask>) {
    let d = &app.dictation;
    let listening = d.listening();
    let ready = model_ready(app);

    status(app, ui, ready);
    if let Some(m) = &d.message {
        Notice::new(Tone::Neutral, Label::from(m.clone())).layout(NoticeLayout::Inline).show(ui);
    }

    Section::fixed(tl!("Microphone")).show(ui, |ui, _| {
        if !crate::dictation::MICROPHONE {
            Text::new(Label::from(
                tl!("Live dictation from the microphone isn't in this build of TuraWord yet. Transcribe a recording instead.").to_string(),
            ))
            .show(ui);
            return;
        }
        let (label, action) = if listening { (tl!("Stop Listening"), "stop") } else { (tl!("Start Listening"), "listen") };
        if Button::new(Label::from(label.to_string())).id(ids.listen).enabled(ready || listening).show(ui).clicked() {
            asks.push(Ask::Run("ui.dictate", json!({"action": action})));
        }
        let hint = if ready || listening {
            tl!("The Dictate button on the ribbon also starts and stops listening. Closing this pane stops listening.")
        } else {
            tl!("Download the speech model to dictate from the microphone.")
        };
        Text::new(Label::from(hint.to_string())).show(ui);
    });

    model_section(app, ui, ids, asks);

    let mut languages = vec![
        Entry::new("editing".to_string(), Label::from(tl!("The editing language").to_string())),
        Entry::new("auto".to_string(), Label::from(tl!("Detect the language").to_string())),
    ];
    languages.extend(wordcraft_speech::LANGUAGES.iter().map(|(c, n)| Entry::new(c.to_string(), Label::from(tl!(n).to_string()))));
    let mut language = d.language.clone();
    captioned(ui, tl!("Language:"), |name, ui| Select::new(name, Bind::bound(&mut language), &languages).enabled(!listening).show(ui));
    if language != d.language {
        asks.push(Ask::Run("ui.dictate", json!({"action": "language", "language": language})));
    }

    recording_section(app, ui, ready, asks);
}

/// Whether TuraWord listens, in words (and a symbol), never by colour alone; and the last phrase it heard.
fn status(app: &WordApp, ui: &mut Ui, ready: bool) {
    let d = &app.dictation;
    let (tone, said) = if d.listening() && d.hearing {
        (Tone::Accent, tl!("● Listening… hearing speech."))
    } else if d.listening() {
        (Tone::Accent, tl!("● Listening… speak, then pause: each phrase goes in at the caret."))
    } else if d.finishing() || d.pending > 0 {
        (Tone::Info, tl!("Typing what was said…"))
    } else if ready || !crate::dictation::MICROPHONE {
        (Tone::Neutral, tl!("Not listening."))
    } else {
        (Tone::Neutral, tl!("Not listening: the speech model isn't downloaded."))
    };
    Notice::new(tone, Label::from(said.to_string())).layout(NoticeLayout::Inline).show(ui);
    if let Some(last) = &d.last {
        Text::new(Label::from(crate::i18n::fmt(tl!("Last phrase: {text}"), &[("text", last)]))).show(ui);
    }
}

/// The speech model: the picker, then its download (with the person's yes first, its progress and Cancel), or
/// Ready and Remove.
fn model_section(app: &WordApp, ui: &mut Ui, ids: &Ids, asks: &mut Vec<Ask>) {
    let d = &app.dictation;
    let Some(m) = wordcraft_speech::model(d.model) else { return };
    let listening = d.listening();
    let downloading = d.download.as_ref().map(|x| x.fraction());
    let size = wordcraft_speech::megabytes(m.download_size());
    Section::fixed(tl!("Speech model")).show(ui, |ui, _| {
        let models: Vec<Entry<String>> = wordcraft_speech::MODELS
            .iter()
            .map(|m| {
                let label = crate::i18n::fmt(tl!("{name}, {size}"), &[("name", m.name), ("size", &wordcraft_speech::megabytes(m.download_size()))]);
                Entry::new(m.id.to_string(), Label::from(label))
            })
            .collect();
        let mut model = d.model.to_string();
        captioned(ui, tl!("Model:"), |name, ui| {
            Select::new(name, Bind::bound(&mut model), &models).id(ids.model).enabled(downloading.is_none() && !listening).show(ui)
        });
        if model != d.model {
            asks.push(Ask::Run("ui.dictate", json!({"action": "model", "model": model})));
            asks.push(Ask::Confirm(false));
        }
        if let Some(done) = downloading {
            Text::new(Label::from(crate::i18n::fmt(tl!("Downloading {size}… {percent}%"), &[("size", &size), ("percent", &((done * 100.0) as u32).to_string())]))).show(ui);
            Progress::new(done).show(ui);
            if Button::new(Label::from(tl!("Cancel Download").to_string())).show(ui).clicked() {
                asks.push(Ask::Run("ui.dictate", json!({"action": "cancel"})));
            }
            return;
        }
        let (state, problem) = crate::dictation::model_state(m);
        match state {
            "ready" => {
                Text::new(Label::from(tl!("Ready. Speech is recognised on this computer; nothing is sent anywhere.").to_string())).show(ui);
                if Button::new(Label::from(tl!("Remove Speech Model").to_string())).enabled(!listening).show(ui).clicked() {
                    asks.push(Ask::Run("tools.speechModel", json!({"action": "remove", "model": d.model})));
                }
            }
            "unavailable" => {
                Notice::new(Tone::Neutral, Label::from(crate::i18n::t(&wordcraft_speech::unavailable()).to_string())).layout(NoticeLayout::Inline).show(ui);
            }
            state => {
                let said = if state == "damaged" {
                    crate::i18n::fmt(tl!("The speech model is damaged ({why}). Download it again."), &[("why", problem.as_deref().unwrap_or_default())])
                } else {
                    tl!("Not downloaded.").to_string()
                };
                Text::new(Label::from(said)).show(ui);
                if !d.confirming {
                    let label = crate::i18n::fmt(tl!("Download speech model ({size})…"), &[("size", &size)]);
                    if Button::new(Label::from(label)).show(ui).clicked() {
                        asks.push(Ask::Confirm(true));
                    }
                    return;
                }
                // The one-time yes: what is downloaded, from where, under which licence and what it costs.
                let question = crate::i18n::fmt(
                    tl!("Download {name}? {size} from {source}, under the {licence} licence. It is kept in TuraWord's settings folder and needs about {memory} of memory while dictating."),
                    &[("name", m.name), ("size", &size), ("source", &m.source()), ("licence", m.licence), ("memory", &wordcraft_speech::megabytes(m.memory))],
                );
                Notice::new(Tone::Neutral, Label::from(question)).layout(NoticeLayout::Inline).show(ui);
                Row::new().wrap(true).show(ui, |ui, _| {
                    if Button::new(Label::from(tl!("Download").to_string())).show(ui).clicked() {
                        asks.push(Ask::Run("ui.dictate", json!({"action": "download"})));
                        asks.push(Ask::Confirm(false));
                    }
                    if Button::new(Label::from(tl!("Don't Download").to_string())).show(ui).clicked() {
                        asks.push(Ask::Confirm(false));
                    }
                });
            }
        }
    });
}

/// Transcribe an Audio File…, by the built-in recogniser or else a speech add-in; Get Add-ins… when there is none.
fn recording_section(app: &WordApp, ui: &mut Ui, ready: bool, asks: &mut Vec<Ask>) {
    let busy = app.dictation.running();
    let addin = || addins::host().and_then(|h| addins::pick(h.as_ref(), SPEECH, None).ok()).map(|a| a.name);
    let by = if ready { Some(tl!("TuraWord's speech model").to_string()) } else { addin() };
    Section::fixed(tl!("Recording")).show(ui, |ui, _| {
        if Button::new(Label::from(tl!("Transcribe an audio file…").to_string())).enabled(!busy && by.is_some()).show(ui).clicked() {
            asks.push(Ask::Run("ui.dictateFile", json!({})));
        }
        Text::new(Label::from(tl!("A WAV file, 16-bit PCM, mono or stereo, at most 32 MB. The words go in at the caret.").to_string())).show(ui);
        match &by {
            Some(by) if busy => {
                Text::new(Label::from(crate::i18n::fmt(tl!("{addin} is transcribing the recording…"), &[("addin", by)]))).show(ui);
            }
            Some(by) => {
                Text::new(Label::from(crate::i18n::fmt(tl!("Speech is transcribed by {addin}."), &[("addin", by)]))).show(ui);
            }
            None => {
                Text::new(Label::from(tl!("Download the speech model, or install a speech add-in, to transcribe recordings.").to_string())).show(ui);
                if addins::host().is_some() && Button::new(Label::from(tl!("Get Add-ins…").to_string())).show(ui).clicked() {
                    asks.push(Ask::GetAddins);
                }
            }
        }
    });
}
