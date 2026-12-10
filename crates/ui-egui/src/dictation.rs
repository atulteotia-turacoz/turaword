//! Home › Voice › Dictate in the window.
//!
//! - Live dictation (macOS and Windows): the microphone is heard on threads of their own
//!   (`wordcraft_speech::mic`); each utterance, cut at a pause, is transcribed by the built-in recogniser and typed
//!   at the caret with `tools.dictate {"text": …}`, one Undo step each. The status bar and a live region say when
//!   it is listening and when it stops.
//! - A recording: a WAV file picked in the Dictate pane is transcribed on a thread of its own, by the built-in
//!   recogniser when its model is downloaded, else by a speech add-in.
//! - The speech model: downloaded on a thread of its own after the person agrees, with progress and Cancel.
//!
//! The Dictate pane ([`crate::dictate_pane`]) is a task pane beside the page, so what is typed stays in sight. Every
//! button of it runs `ui.dictate` ([`command`]), so the control channel can do what the pane does.

use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};
use wordcraft_engine::addins::{self, SPEECH};
use wordcraft_engine::cmd::dictate::{MAX_WAV, builtin, builtin_language, read_wav, transcribe, transcribe_builtin};

use crate::WordApp;
use crate::dialogs::addins::Job;

/// Whether this build can listen to the microphone.
pub(crate) const MICROPHONE: bool = cfg!(any(target_os = "macos", windows));

/// A model download in progress.
pub(crate) struct Download {
    pub(crate) model: &'static wordcraft_speech::ModelInfo,
    /// Bytes done and in all.
    pub(crate) progress: Arc<Mutex<(u64, u64)>>,
    #[cfg(not(target_arch = "wasm32"))]
    cancel: wordcraft_speech::store::Cancel,
    job: Job<()>,
}

impl Download {
    /// How far it has got, 0..1.
    pub(crate) fn fraction(&self) -> f32 {
        let (done, total) = *self.progress.lock().unwrap_or_else(PoisonError::into_inner);
        if total == 0 { 0.0 } else { (done as f64 / total as f64) as f32 }
    }
}

/// Dictation's state in the window.
pub(crate) struct Dictation {
    /// A recording being transcribed.
    job: Job<String>,
    /// The document the words go in.
    document: u64,
    /// The language picked in the pane: `editing`, `auto` or a Whisper code.
    pub(crate) language: String,
    /// The model picked in the pane.
    pub(crate) model: &'static str,
    pub(crate) download: Option<Download>,
    /// What the pane says about the last thing that went wrong or finished.
    pub(crate) message: Option<String>,
    /// The Dictate pane is shown.
    pub(crate) pane: bool,
    /// The pane's first control takes the keyboard when it is next drawn (the pane was opened from the keys).
    pub(crate) focus_pane: bool,
    /// The pane asks the person's yes to download the speech model.
    pub(crate) confirming: bool,
    /// The last phrase typed from speech.
    pub(crate) last: Option<String>,
    /// Whether someone is speaking now.
    pub(crate) hearing: bool,
    /// Utterances sent for transcription and not yet typed.
    pub(crate) pending: usize,
    #[cfg(any(target_os = "macos", windows))]
    listener: Option<wordcraft_speech::mic::Listener>,
}

impl Default for Dictation {
    fn default() -> Self {
        Self {
            job: Job::default(),
            document: 0,
            language: "editing".into(),
            model: wordcraft_speech::DEFAULT_MODEL,
            download: None,
            message: None,
            pane: false,
            focus_pane: false,
            confirming: false,
            last: None,
            hearing: false,
            pending: 0,
            #[cfg(any(target_os = "macos", windows))]
            listener: None,
        }
    }
}

impl Dictation {
    /// Whether a recording is being transcribed.
    pub(crate) fn running(&self) -> bool {
        self.job.running()
    }

    /// Whether the microphone is open.
    pub(crate) fn listening(&self) -> bool {
        #[cfg(any(target_os = "macos", windows))]
        {
            self.listener.as_ref().is_some_and(|l| !l.stopping())
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            false
        }
    }

    /// Whether the microphone has been closed but what was said is still being transcribed.
    pub(crate) fn finishing(&self) -> bool {
        #[cfg(any(target_os = "macos", windows))]
        {
            self.listener.as_ref().is_some_and(|l| l.stopping())
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            false
        }
    }
}

/// The language the built-in recogniser is asked for, from the pane's choice: `None` to detect it.
fn picked_language(app: &WordApp) -> Option<&'static str> {
    match app.dictation.language.as_str() {
        "auto" => None,
        "editing" => builtin_language(&app.session, &json!({})).ok().flatten(),
        code => wordcraft_speech::whisper_code(code),
    }
}

/// The model's state: `ready`, `missing`, `damaged`, or `unavailable` in the browser.
pub(crate) fn model_state(model: &wordcraft_speech::ModelInfo) -> (&'static str, Option<String>) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let state = wordcraft_speech::store::state(model);
        let why = match &state {
            wordcraft_speech::store::State::Damaged(why) => Some(why.clone()),
            _ => None,
        };
        (state.code(), why)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = model;
        ("unavailable", None)
    }
}

/// Reads the WAV file at `path` and starts transcribing it.
pub(crate) fn start_path(app: &mut WordApp, path: &str) -> Result<Value, String> {
    let too_big = std::fs::metadata(path).map_err(|e| e.to_string())?.len() > MAX_WAV as u64;
    if too_big {
        let e = tl!("The recording is larger than 32 MB: split it into shorter recordings.").to_string();
        app.status(e.clone());
        return Err(e);
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    start(app, &bytes)
}

/// Checks the recording `bytes` and has the built-in recogniser, or else the first speech add-in, transcribe it on
/// a thread of its own.
pub(crate) fn start(app: &mut WordApp, bytes: &[u8]) -> Result<Value, String> {
    let started = (|| {
        if app.dictation.running() {
            return Err(tl!("A recording is already being transcribed.").to_string());
        }
        let wav = read_wav(bytes)?;
        let ctx = app.ctx.clone().unwrap_or_default();
        if let Some(r) = builtin() {
            let language = picked_language(app);
            let name = r.name();
            let job = Job::start(&ctx, move || transcribe_builtin(r.as_ref(), &wav, language).map(|t| t.text));
            app.dictation.job = job;
            app.dictation.document = app.session.document_id();
            return Ok(name);
        }
        let host = addins::host().ok_or_else(|| tl!("Download the speech model first, or install a speech add-in.").to_string())?;
        let addin =
            addins::pick(host.as_ref(), SPEECH, None).map_err(|_| tl!("Download the speech model first, or install a speech add-in.").to_string())?;
        let language = wordcraft_engine::cmd::dictate::language(&app.session, &json!({})).map_err(|e| e.to_string())?;
        let name = addin.name.clone();
        let job = Job::start(&ctx, move || transcribe(host.as_ref(), &addin, &wav, &language));
        app.dictation.job = job;
        app.dictation.document = app.session.document_id();
        Ok(name)
    })();
    match started {
        Ok(name) => {
            app.status_long(crate::i18n::fmt(tl!("{addin} is transcribing the recording…"), &[("addin", &name)]));
            Ok(json!({"pending": true}))
        }
        Err(e) => {
            app.status(crate::i18n::t(&e).to_string());
            Err(e)
        }
    }
}

/// Starts downloading the picked model (the person has agreed to it).
fn download(app: &mut WordApp) -> Result<Value, String> {
    let model = wordcraft_speech::model(app.dictation.model).ok_or("no such speech model")?;
    if app.dictation.download.is_some() {
        return Err(tl!("The speech model is already being downloaded.").to_string());
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let progress = Arc::new(Mutex::new((0u64, model.download_size())));
        let cancel = wordcraft_speech::store::Cancel::new();
        let ctx = app.ctx.clone().unwrap_or_default();
        let (to, stop, wake) = (progress.clone(), cancel.clone(), ctx.clone());
        let job = Job::start(&ctx, move || {
            wordcraft_speech::store::download(model, &stop, &mut |done, total| {
                *to.lock().unwrap_or_else(PoisonError::into_inner) = (done, total);
                wake.request_repaint();
            })
            .map(|_| ())
        });
        app.dictation.download = Some(Download { model, progress, cancel, job });
        app.dictation.message = None;
        app.status_long(crate::i18n::fmt(
            tl!("Downloading the speech model ({size})…"),
            &[("size", &wordcraft_speech::megabytes(model.download_size()))],
        ));
        Ok(json!({"downloading": model.id}))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = model;
        Err(wordcraft_speech::unavailable())
    }
}

/// Starts listening to the microphone.
fn listen(app: &mut WordApp) -> Result<Value, String> {
    #[cfg(any(target_os = "macos", windows))]
    {
        if app.dictation.listening() {
            return Ok(json!({"listening": true}));
        }
        let Some(r) = builtin() else {
            let e = tl!("Download the speech model to dictate from the microphone.").to_string();
            app.dictation.message = Some(e.clone());
            return Err(e);
        };
        let language = picked_language(app).map(str::to_string);
        let ctx = app.ctx.clone().unwrap_or_default();
        let wake: wordcraft_speech::mic::Wake = Arc::new(move || ctx.request_repaint());
        match wordcraft_speech::mic::listen(r, language, wake) {
            Ok(l) => {
                app.dictation.listener = Some(l);
                app.dictation.document = app.session.document_id();
                app.dictation.message = None;
                app.dictation.pending = 0;
                Ok(json!({"listening": true}))
            }
            Err(e) => {
                let e = crate::i18n::fmt(tl!("The microphone couldn't be used: {why}"), &[("why", &e)]);
                app.dictation.message = Some(e.clone());
                app.status(e.clone());
                Err(e)
            }
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let e = tl!("Live dictation from the microphone isn't in this build of TuraWord yet. Transcribe a recording instead.").to_string();
        app.dictation.message = Some(e.clone());
        Err(e)
    }
}

/// Stops listening; what was already said is still typed.
fn stop(app: &mut WordApp) -> Value {
    #[cfg(any(target_os = "macos", windows))]
    if let Some(l) = &app.dictation.listener {
        l.stop();
    }
    json!({"listening": false})
}

/// Shows the Dictate pane beside the page; the page keeps the keyboard.
pub(crate) fn open_pane(app: &mut WordApp) -> Value {
    if !app.dictation.pane {
        app.dictation.pane = true;
        say(app, tl!("Dictate pane opened").to_string());
    }
    json!({"pane": true})
}

/// Closes the Dictate pane and stops listening; what was already said is still typed.
pub(crate) fn close_pane(app: &mut WordApp) -> Value {
    let was = app.dictation.pane;
    app.dictation.pane = false;
    app.dictation.focus_pane = false;
    app.dictation.confirming = false;
    stop(app);
    if was && let Some(ctx) = app.ctx.clone() {
        // Focus left in the closed pane goes back to the page, where the words go in.
        app.canvas.focus_page(&ctx);
    }
    json!({"pane": false, "listening": false})
}

/// The ribbon's Dictate button: stops listening when it listens; otherwise opens the Dictate pane and, when the
/// speech model is there, starts listening. Pressed with the keys, the pane's first control takes the keyboard;
/// pressed with the pointer, the page keeps it, so the words typed at the caret stay in sight and can be edited
/// between phrases.
pub(crate) fn ribbon(app: &mut WordApp) {
    if app.dictation.listening() {
        stop(app);
        return;
    }
    let opening = !app.dictation.pane;
    open_pane(app);
    let by_key = app.ctx.as_ref().is_some_and(|ctx| ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. }))));
    if opening && by_key {
        app.dictation.focus_pane = true;
    } else {
        app.canvas.focus_page_after_pass();
    }
    if MICROPHONE && builtin().is_some() {
        let _ = listen(app);
    }
}

/// `ui.dictate {"action": "open"|"close"|"listen"|"stop"|"toggle"|"download"|"cancel"|"language"|"model"|"status", …}`:
/// `open` and `close` show and close the Dictate pane (closing stops listening).
pub(crate) fn command(app: &mut WordApp, p: &Value) -> Result<Value, String> {
    match p.get("action").and_then(Value::as_str).unwrap_or("status") {
        "open" => Ok(open_pane(app)),
        "close" => Ok(close_pane(app)),
        "listen" => listen(app),
        "stop" => Ok(stop(app)),
        "toggle" if app.dictation.listening() => Ok(stop(app)),
        "toggle" => listen(app),
        "download" => download(app),
        "cancel" => {
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(d) = &app.dictation.download {
                d.cancel.cancel();
            }
            Ok(status(app))
        }
        "language" => {
            let l = p.get("language").and_then(Value::as_str).unwrap_or("editing");
            if !matches!(l, "editing" | "auto") && wordcraft_speech::whisper_code(l).is_none() {
                return Err(format!(
                    "`language`: editing, auto or one of {}",
                    wordcraft_speech::LANGUAGES.iter().map(|(c, _)| *c).collect::<Vec<_>>().join(", ")
                ));
            }
            app.dictation.language = l.to_string();
            Ok(status(app))
        }
        "model" => {
            let m = p.get("model").and_then(Value::as_str).and_then(wordcraft_speech::model).ok_or("`model`: base, tiny or small")?;
            app.dictation.model = m.id;
            Ok(status(app))
        }
        "status" => Ok(status(app)),
        other => Err(format!("unknown action `{other}`")),
    }
}

fn status(app: &WordApp) -> Value {
    let d = &app.dictation;
    json!({
        "listening": d.listening(), "finishing": d.finishing(), "hearing": d.hearing, "pending": d.pending,
        "microphone": MICROPHONE, "language": d.language, "model": d.model, "pane": d.pane, "lastPhrase": d.last,
        "modelState": wordcraft_speech::model(d.model).map(|m| model_state(m).0),
        "downloading": d.download.as_ref().map(|x| x.fraction()), "message": d.message, "transcribing": d.running(),
    })
}

/// Takes what the background work has done: a transcript is typed, a download finishes, the microphone's events
/// are acted on.
pub(crate) fn poll(app: &mut WordApp) {
    if let Some(d) = &mut app.dictation.download
        && let Some(out) = d.job.take()
    {
        let name = d.model.name;
        app.dictation.download = None;
        let said = match out {
            Ok(()) => crate::i18n::fmt(tl!("The speech model {model} is ready."), &[("model", name)]),
            Err(e) => crate::i18n::fmt(tl!("The speech model wasn't downloaded: {why}"), &[("why", crate::i18n::t(&e))]),
        };
        app.dictation.message = Some(said.clone());
        app.status(said.clone());
        say(app, said);
    }
    poll_listener(app);
    if app.dictation.document != app.session.document_id() {
        return;
    }
    match app.dictation.job.take() {
        Some(Ok(text)) => match app.run("tools.dictate", json!({"text": text})) {
            Ok(_) => app.dictation.last = Some(text),
            Err(e) => app.status(e),
        },
        Some(Err(e)) => app.status(crate::i18n::t(&e).to_string()),
        None => {}
    }
}

fn say(app: &mut WordApp, text: String) {
    if let Some(ctx) = app.ctx.clone() {
        crate::announce::say(app, text, &ctx);
    }
}

#[cfg(any(target_os = "macos", windows))]
fn poll_listener(app: &mut WordApp) {
    use wordcraft_speech::mic::Event;
    let Some(events) = app.dictation.listener.as_ref().map(|l| l.events()) else { return };
    for event in events {
        match event {
            Event::Listening { device } => {
                let s = crate::i18n::fmt(tl!("Listening… ({device}) Speak, then pause; the words go in at the caret."), &[("device", &device)]);
                app.status_long(s);
                say(app, tl!("Listening").to_string());
            }
            Event::Hearing(h) => app.dictation.hearing = h,
            Event::Transcribing => app.dictation.pending += 1,
            Event::Text(t) => {
                app.dictation.pending = app.dictation.pending.saturating_sub(1);
                // Words for another document than the one shown are dropped rather than typed into the wrong one.
                if app.dictation.document == app.session.document_id() {
                    match app.run("tools.dictate", json!({"text": t.text})) {
                        Ok(_) => app.dictation.last = Some(t.text),
                        Err(e) => app.status(e),
                    }
                }
            }
            Event::NoSound => {
                let e = tl!("TuraWord hears only silence from the microphone. Allow it in System Settings › Privacy & Security › Microphone, or check the input device.").to_string();
                app.dictation.message = Some(e.clone());
                app.status_long(e.clone());
                say(app, e);
            }
            Event::Error(e) => {
                app.dictation.pending = app.dictation.pending.saturating_sub(1);
                let e = crate::i18n::t(&e).to_string();
                app.dictation.message = Some(e.clone());
                app.status(e);
            }
            Event::Stopped => {
                app.dictation.listener = None;
                app.dictation.hearing = false;
                app.dictation.pending = 0;
                app.status(tl!("Stopped listening."));
                say(app, tl!("Stopped listening").to_string());
            }
        }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn poll_listener(_: &mut WordApp) {}

#[cfg(test)]
mod tests {
    use super::*;

    /// A finished transcript goes in at the caret as typing, once.
    #[test]
    fn a_finished_transcript_is_typed_into_its_document() {
        let mut app = WordApp::new(wordcraft_engine::Session::new(wordcraft_doc::Document::new()), crate::Services::default());
        let before = app.session.doc.plain_text(wordcraft_doc::StoryRef::Body);
        app.dictation.job = Job::done(Ok("dictated words".into()));
        app.dictation.document = app.session.document_id();
        poll(&mut app);
        let after = app.session.doc.plain_text(wordcraft_doc::StoryRef::Body);
        assert!(after.contains("dictated words") && after != before, "{after:?}");
        poll(&mut app);
        assert_eq!(app.session.doc.plain_text(wordcraft_doc::StoryRef::Body), after, "it goes in only once");
    }

    /// Without the model, listening says to download it instead of pretending to listen; the language picker takes
    /// only languages the recogniser knows.
    #[test]
    fn listening_without_the_model_says_what_is_missing() {
        let mut app = WordApp::new(wordcraft_engine::Session::new(wordcraft_doc::Document::new()), crate::Services::default());
        wordcraft_engine::cmd::dictate::with_recognizer(None, || {
            assert!(command(&mut app, &json!({"action": "listen"})).is_err());
            assert!(!app.dictation.listening());
            assert!(app.dictation.message.is_some(), "the pane says why");
        });
        assert!(command(&mut app, &json!({"action": "language", "language": "hi"})).is_ok());
        assert!(command(&mut app, &json!({"action": "language", "language": "tlh"})).is_err());
        assert_eq!(app.dictation.language, "hi");
    }

    /// A listener fed by the test instead of a microphone, and the sender that feeds it.
    #[cfg(any(target_os = "macos", windows))]
    fn scripted(app: &mut WordApp) -> std::sync::mpsc::Sender<wordcraft_speech::mic::Event> {
        let (tx, rx) = std::sync::mpsc::channel();
        app.dictation.listener = Some(wordcraft_speech::mic::Listener::scripted(rx));
        app.dictation.document = app.session.document_id();
        tx
    }

    /// Words heard while the Dictate pane is open go in at the caret, and the pane shows the last phrase.
    #[test]
    #[cfg(any(target_os = "macos", windows))]
    fn words_heard_with_the_pane_open_go_into_the_document() {
        use wordcraft_speech::mic::Event;
        let mut app = WordApp::new(wordcraft_engine::Session::new(wordcraft_doc::Document::new()), crate::Services::default());
        command(&mut app, &json!({"action": "open"})).unwrap();
        let tx = scripted(&mut app);
        assert!(app.dictation.listening());
        let heard = wordcraft_speech::Transcript { text: "spoken words".into(), language: "en".into(), seconds: 1.0 };
        tx.send(Event::Transcribing).unwrap();
        tx.send(Event::Text(heard)).unwrap();
        poll(&mut app);
        assert!(app.session.doc.plain_text(wordcraft_doc::StoryRef::Body).contains("spoken words"));
        assert!(app.dictation.pane && app.dictation.listening(), "the pane stays open and listening");
        assert_eq!(status(&app)["lastPhrase"], "spoken words");
        assert_eq!(app.dictation.pending, 0);
    }

    /// Closing the Dictate pane, from its Close button or `ui.dictate {"action": "close"}`, stops listening.
    #[test]
    #[cfg(any(target_os = "macos", windows))]
    fn closing_the_dictate_pane_stops_listening() {
        use crate::panes::Pane;
        use craft::ui::patterns::dock::PaneRequest;
        let mut app = WordApp::new(wordcraft_engine::Session::new(wordcraft_doc::Document::new()), crate::Services::default());
        command(&mut app, &json!({"action": "open"})).unwrap();
        let _tx = scripted(&mut app);
        assert!(crate::panes::open(&app).contains(&Pane::Dictate));
        crate::panes::apply(&mut app, PaneRequest::Close(Pane::Dictate), false);
        assert!(!app.dictation.listening(), "closing the pane stops listening");
        assert!(!crate::panes::open(&app).contains(&Pane::Dictate));

        command(&mut app, &json!({"action": "open"})).unwrap();
        let _tx = scripted(&mut app);
        assert_eq!(command(&mut app, &json!({"action": "close"})).unwrap()["listening"], false);
        assert!(!app.dictation.listening() && !app.dictation.pane);
    }
}
