//! Home › Voice › Dictate in the window: a WAV recording picked in the Dictate box is transcribed by a speech add-in
//! on a thread of its own, so the window keeps working, and the words go in at the caret through `tools.dictate`
//! (one Undo step). WordCraft can't listen to the microphone yet; the box says so.

use serde_json::{Value, json};
use wordcraft_engine::addins::{self, SPEECH};
use wordcraft_engine::cmd::dictate::{MAX_WAV, read_wav, transcribe};

use crate::WordApp;
use crate::dialogs::addins::Job;

/// A recording being transcribed, and the document its words go in.
#[derive(Default)]
pub(crate) struct Dictation {
    job: Job<String>,
    document: u64,
}

impl Dictation {
    /// Whether the speech add-in is still transcribing.
    pub(crate) fn running(&self) -> bool {
        self.job.running()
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

/// Checks the recording `bytes` and has the first speech add-in transcribe it on a thread of its own.
pub(crate) fn start(app: &mut WordApp, bytes: &[u8]) -> Result<Value, String> {
    let started = (|| {
        if app.dictation.running() {
            return Err(tl!("A recording is already being transcribed.").to_string());
        }
        let wav = read_wav(bytes)?;
        let host = addins::host().ok_or_else(addins::unavailable)?;
        let addin = addins::pick(host.as_ref(), SPEECH, None)?;
        let language = wordcraft_engine::cmd::dictate::language(&app.session, &json!({})).map_err(|e| e.to_string())?;
        let ctx = app.ctx.clone().unwrap_or_default();
        let name = addin.name.clone();
        let job = Job::start(&ctx, move || transcribe(host.as_ref(), &addin, &wav, &language));
        app.dictation = Dictation { job, document: app.session.document_id() };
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

/// Puts the transcript in once the add-in has answered, while its document is the one shown.
pub(crate) fn poll(app: &mut WordApp) {
    if app.dictation.document != app.session.document_id() {
        return;
    }
    match app.dictation.job.take() {
        Some(Ok(text)) => {
            if let Err(e) = app.run("tools.dictate", json!({"text": text})) {
                app.status(e);
            }
        }
        Some(Err(e)) => app.status(crate::i18n::t(&e).to_string()),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A finished transcript goes in at the caret as typing, once.
    #[test]
    fn a_finished_transcript_is_typed_into_its_document() {
        let mut app = WordApp::new(wordcraft_engine::Session::new(wordcraft_doc::Document::new()), crate::Services::default());
        let before = app.session.doc.plain_text(wordcraft_doc::StoryRef::Body);
        app.dictation = Dictation { job: Job::done(Ok("dictated words".into())), document: app.session.document_id() };
        poll(&mut app);
        let after = app.session.doc.plain_text(wordcraft_doc::StoryRef::Body);
        assert!(after.contains("dictated words") && after != before, "{after:?}");
        poll(&mut app);
        assert_eq!(app.session.doc.plain_text(wordcraft_doc::StoryRef::Body), after, "it goes in only once");
    }
}
