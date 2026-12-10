//! Dictate (Home › Voice): speech turned into text at the caret.
//!
//! Two recognisers: TuraWord's own (Whisper, `wordcraft-speech`), once its model has been downloaded with
//! `tools.speechModel`, and a `speech` add-in (`transcribe`, docs/addins.md). `engine` picks one; by default the
//! built-in one when its model is there, else the add-in. The text goes in through typing ([`type_text`]), so one
//! Undo takes it out again.
//!
//! The command works on a recording, a WAV file given as `audio` or `path`. Live dictation from the microphone is
//! the window's (crates/ui-egui/src/dictation.rs): it cuts what it hears at pauses, has each piece transcribed, and
//! types it with `tools.dictate {"text": …}`, one Undo step per piece.

use std::cell::RefCell;
use std::sync::Arc;

use serde_json::{Value, json};
use wordcraft_speech::{Builtin, Recognizer};

use super::addins::{MAX_TEXT, tag};
use super::insert::{base64_decode, base64_encode};
use super::type_text;
use crate::addins::{self, AddinHost, AddinInfo, SPEECH};
use crate::{CmdError, CmdResult, CommandSpec, Session, p};

/// Largest recording taken, bytes: its base64 stays under the add-in protocol's 64 MB line.
pub const MAX_WAV: usize = 32 << 20;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("tools.dictate", "Dictate", "Home › Voice", dictate).params(
            r#"{"audio"?: base64 WAV (16-bit PCM, mono or stereo, at most 32 MB), "path"?: a .wav file, "engine"?: "builtin"|"addin" (default: builtin when its speech model is downloaded, else a speech add-in), "language"?: tag or "auto" (default: the editing language when the recogniser knows it, else detected), "addin"?: id, "text"?: string (a transcript to insert as given)}  (the recording is transcribed and typed at the caret, one Undo step; with none of audio, path and text the window opens the Dictate pane, or stops listening when it is listening to the microphone) → {"text", "engine", "addin", "language", "seconds"}"#,
        ),
        CommandSpec::new("tools.speechModel", "Speech Model", "Home › Voice › Dictate", speech_model).params(
            r#"{"action": "status"|"download"|"remove", "model"?: "base"|"tiny"|"small" (default base), "accept"?: true (required to download: you agree to fetch the model, its size and licence as status lists them)}  (the built-in recogniser's Whisper model, kept in the settings folder under speech/<model>/ and checked by SHA-256; download blocks until it is done) → {"models": [{"id", "name", "state", "size", "memory", "source", "licence"}], "installed"}"#,
        ),
    ]
}

thread_local! {
    /// A recogniser put in force by [`with_recognizer`]: `Some(None)` is "none".
    static SCOPED: RefCell<Option<Option<Arc<dyn Recognizer>>>> = const { RefCell::new(None) };
}

/// Runs `f` with `recognizer` (or none) as the built-in recogniser on this thread only (tests, a fake).
pub fn with_recognizer<T>(recognizer: Option<Arc<dyn Recognizer>>, f: impl FnOnce() -> T) -> T {
    let before = SCOPED.with(|s| s.replace(Some(recognizer)));
    let out = f();
    SCOPED.with(|s| *s.borrow_mut() = before);
    out
}

/// The built-in recogniser, when its model is downloaded.
pub fn builtin() -> Option<Arc<dyn Recognizer>> {
    if let Some(scoped) = SCOPED.with(|s| s.borrow().clone()) {
        return scoped;
    }
    Builtin::installed().map(Builtin::shared)
}

/// The language the built-in recogniser listens for: `language` (a tag, or `auto`), else the editing language,
/// as a Whisper code; `None` to detect it, also for a language the models don't know.
pub fn builtin_language(s: &Session, v: &Value) -> Result<Option<&'static str>, CmdError> {
    if p::str(v, "language").map(str::trim) == Some("auto") {
        return Ok(None);
    }
    let tag = tag(v, "language")?.or_else(|| s.editing_lang.clone());
    Ok(tag.as_deref().and_then(wordcraft_speech::whisper_code))
}

/// A recording as a speech add-in is sent it: a 16-bit PCM mono WAV file and its rate.
#[derive(Clone, Debug, PartialEq)]
pub struct Wav {
    pub sample_rate: u32,
    /// The whole WAV file: a plain 44-byte header, then the samples.
    pub bytes: Vec<u8>,
    /// How long it plays, in seconds.
    pub seconds: f64,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

impl Wav {
    /// The samples, −1..1.
    pub fn samples(&self) -> Vec<f32> {
        self.bytes.get(44..).unwrap_or_default().as_chunks::<2>().0.iter().map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0).collect()
    }
}

/// Reads and checks a WAV file: RIFF/WAVE, 16-bit PCM, one or two channels, 8–96 kHz, some samples, at most
/// [`MAX_WAV`]. Two channels are mixed down to one. Gives the file rewritten with a plain header.
pub fn read_wav(bytes: &[u8]) -> Result<Wav, String> {
    if bytes.len() > MAX_WAV {
        return Err("the recording is larger than 32 MB: split it into shorter recordings".into());
    }
    if bytes.get(0..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
        return Err("the recording isn't a WAV file".into());
    }
    let mut at = 12;
    let mut format: Option<(u16, u16, u32, u16, u16)> = None;
    let mut data: Option<&[u8]> = None;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = u32_at(bytes, at + 4).map_or(0, |n| n as usize);
        let body = at + 8;
        // A writer that streamed the file may leave the size too large; the samples end with the file.
        let end = body.saturating_add(size).min(bytes.len());
        let chunk = &bytes[body..end];
        match id {
            b"fmt " => {
                let mut tag = u16_at(chunk, 0).ok_or("the WAV file's format is cut short")?;
                if tag == 0xFFFE {
                    // WAVE_FORMAT_EXTENSIBLE: the real format is the first two bytes of the sub-format.
                    tag = u16_at(chunk, 24).unwrap_or(0);
                }
                let channels = u16_at(chunk, 2).ok_or("the WAV file's format is cut short")?;
                let rate = u32_at(chunk, 4).ok_or("the WAV file's format is cut short")?;
                let align = u16_at(chunk, 12).ok_or("the WAV file's format is cut short")?;
                let bits = u16_at(chunk, 14).ok_or("the WAV file's format is cut short")?;
                format = Some((tag, channels, rate, align, bits));
            }
            b"data" => data = Some(chunk),
            _ => {}
        }
        if data.is_some() && format.is_some() {
            break;
        }
        at = body.saturating_add(size).saturating_add(size & 1);
    }
    let (tag, channels, rate, align, bits) = format.ok_or("the WAV file has no format")?;
    if tag != 1 || bits != 16 {
        return Err("the recording must be 16-bit PCM WAV: convert it, then try again".into());
    }
    if !(1..=2).contains(&channels) || usize::from(align) != usize::from(channels) * 2 {
        return Err("the recording must be mono or stereo".into());
    }
    if !(8_000..=96_000).contains(&rate) {
        return Err("the recording's sample rate must be between 8 and 96 kHz".into());
    }
    let data = data.ok_or("the WAV file has no samples")?;
    let samples: Vec<i16> = data
        .chunks_exact(usize::from(align))
        .map(|frame| {
            let left = i32::from(i16::from_le_bytes([frame[0], frame[1]]));
            let right = frame.get(2..4).map_or(left, |r| i32::from(i16::from_le_bytes([r[0], r[1]])));
            ((left + right) / 2) as i16
        })
        .collect();
    if samples.is_empty() {
        return Err("the recording holds no sound".into());
    }
    let len = samples.len() * 2;
    let mut out = Vec::with_capacity(44 + len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((36 + len) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(len as u32).to_le_bytes());
    for s in &samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    Ok(Wav { sample_rate: rate, seconds: samples.len() as f64 / f64::from(rate), bytes: out })
}

/// Asks the speech add-in `addin` for the words in `wav`: the text it heard, trimmed.
pub fn transcribe(h: &dyn AddinHost, addin: &AddinInfo, wav: &Wav, language: &str) -> Result<String, String> {
    let params = json!({"audio": base64_encode(&wav.bytes), "sampleRate": wav.sample_rate, "language": language});
    let answer = h.call(&addin.id, "transcribe", &params).map_err(|e| format!("{}: {e}", addin.name))?;
    let text = answer.get("text").and_then(Value::as_str).ok_or_else(|| format!("{} gave no text", addin.name))?;
    if text.len() > MAX_TEXT {
        return Err(format!("{}'s transcript is longer than 1 MB", addin.name));
    }
    let text = text.trim();
    if text.is_empty() {
        return Err(format!("{} heard no speech in the recording", addin.name));
    }
    Ok(text.to_string())
}

/// The language dictation listens for: `language` when given, else the editing language, else US English.
pub fn language(s: &Session, v: &Value) -> Result<String, CmdError> {
    Ok(tag(v, "language")?.or_else(|| s.editing_lang.clone()).unwrap_or_else(|| "en-US".into()))
}

/// The recording given as `audio` (base64) or `path`.
fn recording(v: &Value) -> Result<Option<Vec<u8>>, CmdError> {
    if let Some(data) = p::str(v, "audio") {
        if data.len() > MAX_WAV / 3 * 4 + 4 {
            return Err(CmdError::Params("the recording is larger than 32 MB: split it into shorter recordings".into()));
        }
        return base64_decode(data.trim()).map(Some).ok_or_else(|| CmdError::Params("`audio`: base64 WAV".into()));
    }
    let Some(path) = p::str(v, "path") else { return Ok(None) };
    // The checked gateway: read access, a regular file, and the 32 MB cap before anything is read.
    crate::io::read_file_capped(path, MAX_WAV as u64, "recording").map(Some).map_err(CmdError::Failed)
}

/// Types `text` at the caret, with a space before it when it would run on from a word.
fn insert(s: &mut Session, text: &str) -> Result<String, CmdError> {
    let before = s.sel.is_collapsed().then(|| s.doc.para_at(&s.sel.focus).and_then(|p| p.text.get(..s.sel.focus.off)?.chars().last())).flatten();
    let joins = before.is_some_and(|c| !c.is_whitespace()) && text.chars().next().is_some_and(char::is_alphanumeric);
    let typed = if joins { format!(" {text}") } else { text.to_string() };
    type_text(s, &typed)?;
    let words = text.split_whitespace().count();
    s.status = if words == 1 { "Dictated 1 word".into() } else { format!("Dictated {words} words") };
    Ok(typed)
}

/// Has the built-in recogniser transcribe `wav`: the words, trimmed, and the language heard.
pub fn transcribe_builtin(r: &dyn Recognizer, wav: &Wav, language: Option<&str>) -> Result<wordcraft_speech::Transcript, String> {
    let samples = wordcraft_speech::resample::resample(&wav.samples(), wav.sample_rate, wordcraft_speech::mel::SAMPLE_RATE);
    let mut t = r.transcribe(&samples, language)?;
    t.text = t.text.trim().to_string();
    if t.text.len() > MAX_TEXT {
        return Err("the transcript is longer than 1 MB".into());
    }
    if t.text.is_empty() {
        return Err("no speech was heard in the recording".into());
    }
    Ok(t)
}

fn dictate(s: &mut Session, v: &Value) -> CmdResult {
    if let Some(text) = p::str(v, "text") {
        if text.len() > MAX_TEXT {
            return Err(CmdError::Params("`text`: at most 1 MB".into()));
        }
        if text.trim().is_empty() {
            return Err(CmdError::Params("`text` is empty".into()));
        }
        let typed = insert(s, text.trim())?;
        return Ok(json!({"text": typed, "addin": null}));
    }
    let engine = match p::str(v, "engine") {
        None => None,
        Some("builtin") => Some(true),
        Some("addin") => Some(false),
        Some(_) => return Err(CmdError::Params("`engine`: \"builtin\" or \"addin\"".into())),
    };
    let Some(bytes) = recording(v)? else {
        s.push_ui_request(json!({"open": "dictate"}));
        return Ok(json!({"opened": "dictate", "model": builtin().map(|r| r.name())}));
    };
    let wav = read_wav(&bytes).map_err(CmdError::Params)?;
    let recogniser = match engine {
        Some(false) => None,
        Some(true) => Some(builtin().ok_or_else(|| CmdError::Disabled(wordcraft_speech::unavailable()))?),
        // A named add-in, or no model: the add-in.
        None if p::str(v, "addin").is_some() => None,
        None => builtin(),
    };
    if let Some(r) = recogniser {
        let language = builtin_language(s, v)?;
        let t = transcribe_builtin(r.as_ref(), &wav, language).map_err(CmdError::Failed)?;
        let typed = insert(s, &t.text)?;
        return Ok(json!({"text": typed, "engine": "builtin", "addin": null, "model": r.name(), "language": t.language, "seconds": wav.seconds}));
    }
    let language = language(s, v)?;
    let h = addins::host().ok_or_else(|| CmdError::Disabled(no_recogniser(addins::unavailable())))?;
    let addin = addins::pick(h.as_ref(), SPEECH, p::str(v, "addin")).map_err(|e| CmdError::Failed(no_recogniser(e)))?;
    let text = transcribe(h.as_ref(), &addin, &wav, &language).map_err(CmdError::Failed)?;
    let typed = insert(s, &text)?;
    Ok(json!({"text": typed, "engine": "addin", "addin": addin.id, "language": language, "seconds": wav.seconds}))
}

/// `why` there is no add-in, with what to do instead where the built-in recogniser could do it.
fn no_recogniser(why: String) -> String {
    if cfg!(target_arch = "wasm32") { why } else { format!("{why}; or download TuraWord's speech model (tools.speechModel)") }
}

/// `tools.speechModel`.
fn speech_model(_s: &mut Session, v: &Value) -> CmdResult {
    let id = p::str(v, "model").unwrap_or(wordcraft_speech::DEFAULT_MODEL);
    let m = wordcraft_speech::model(id).ok_or_else(|| {
        CmdError::Params(format!("`model`: one of {}", wordcraft_speech::MODELS.iter().map(|m| m.id).collect::<Vec<_>>().join(", ")))
    })?;
    match p::str(v, "action").unwrap_or("status") {
        "status" => {}
        "download" => {
            if v.get("accept").and_then(Value::as_bool) != Some(true) {
                return Err(CmdError::Params(format!(
                    "downloading {} fetches {} from {} ({} licence): pass \"accept\": true to agree",
                    m.name,
                    wordcraft_speech::megabytes(m.download_size()),
                    m.source(),
                    m.licence
                )));
            }
            speech_store::download(m)?;
        }
        "remove" => speech_store::remove(m)?,
        _ => return Err(CmdError::Params("`action`: \"status\", \"download\" or \"remove\"".into())),
    }
    Ok(speech_store::status())
}

#[cfg(not(target_arch = "wasm32"))]
mod speech_store {
    use serde_json::{Value, json};
    use wordcraft_speech::store;

    use crate::CmdError;

    pub(super) fn download(m: &'static wordcraft_speech::ModelInfo) -> Result<(), CmdError> {
        store::download(m, &wordcraft_speech::store::Cancel::new(), &mut |_, _| {}).map(|_| ()).map_err(CmdError::Failed)
    }

    pub(super) fn remove(m: &'static wordcraft_speech::ModelInfo) -> Result<(), CmdError> {
        wordcraft_speech::unload();
        store::remove(m).map_err(CmdError::Failed)
    }

    pub(super) fn status() -> Value {
        let models: Vec<Value> = wordcraft_speech::MODELS
            .iter()
            .map(|m| {
                let state = store::state(m);
                let problem = match &state {
                    store::State::Damaged(why) => Some(why.clone()),
                    _ => None,
                };
                json!({"id": m.id, "name": m.name, "state": state.code(), "problem": problem, "size": m.download_size(), "memory": m.memory,
                    "source": m.source(), "licence": m.licence, "folder": store::model_dir(m)})
            })
            .collect();
        json!({"models": models, "installed": store::installed().map(|m| m.id), "downloading": store::downloading()})
    }
}

#[cfg(target_arch = "wasm32")]
mod speech_store {
    use serde_json::{Value, json};

    use crate::CmdError;

    pub(super) fn download(_: &'static wordcraft_speech::ModelInfo) -> Result<(), CmdError> {
        Err(CmdError::Disabled(wordcraft_speech::unavailable()))
    }

    pub(super) fn remove(_: &'static wordcraft_speech::ModelInfo) -> Result<(), CmdError> {
        Ok(())
    }

    pub(super) fn status() -> Value {
        json!({"models": [], "installed": null, "available": false, "note": wordcraft_speech::unavailable()})
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::addins::{StoreEntry, with_host};
    use wordcraft_doc::StoryRef;

    /// A speech add-in that "hears" one word per second of sound, and records what it was sent.
    #[derive(Default)]
    struct Fake {
        caps: Vec<&'static str>,
        sent: Mutex<Vec<Value>>,
    }

    impl AddinHost for Fake {
        fn list(&self) -> Vec<AddinInfo> {
            self.caps
                .iter()
                .map(|c| AddinInfo { id: format!("{c}-addin"), name: format!("{c} add-in"), capabilities: vec![c.to_string()], ..Default::default() })
                .collect()
        }
        fn call(&self, _: &str, method: &str, params: &Value) -> Result<Value, String> {
            self.sent.lock().unwrap().push(params.clone());
            if method != "transcribe" {
                return Err("unknown method".into());
            }
            let wav = base64_decode(params["audio"].as_str().unwrap_or_default()).ok_or("not base64")?;
            let seconds = (wav.len() - 44) / 2 / params["sampleRate"].as_u64().unwrap_or(1) as usize;
            Ok(json!({"text": vec!["hello"; seconds].join(" ")}))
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

    /// A WAV file of `seconds` of a quiet tone: `channels`, 16-bit, at `rate`.
    fn wav(rate: u32, channels: u16, seconds: u32, bits: u16) -> Vec<u8> {
        let frames = rate * seconds;
        let len = frames * u32::from(channels) * 2;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + len).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&channels.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
        b.extend_from_slice(&(channels * 2).to_le_bytes());
        b.extend_from_slice(&bits.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&len.to_le_bytes());
        for i in 0..frames * u32::from(channels) {
            b.extend_from_slice(&(((i % 64) as i16 - 32) * 100).to_le_bytes());
        }
        b
    }

    fn body(s: &Session) -> String {
        s.doc.plain_text(StoryRef::Body).trim().to_string()
    }

    /// A recording goes to the speech add-in and its words land at the caret, after a space; one Undo takes them out.
    #[test]
    fn a_recording_is_transcribed_into_the_document_at_the_caret() {
        let mut s = Session::new(wordcraft_doc::Document::from_text("Notes:"));
        s.run("select.all", &json!({})).unwrap();
        s.run("caret.docEnd", &json!({})).ok();
        s.sel = crate::Selection::caret(s.sel.focus.clone());
        let fake = Arc::new(Fake { caps: vec![SPEECH], ..Default::default() });
        let audio = base64_encode(&wav(16_000, 2, 2, 16));
        let out =
            with_recognizer(None, || with_host(fake.clone(), || s.run("tools.dictate", &json!({"audio": audio, "language": "en-GB"})))).unwrap();
        assert_eq!(body(&s), "Notes: hello hello", "the words are at the caret, spaced from the word before");
        assert_eq!(out["addin"], "speech-addin");
        let sent = fake.sent.lock().unwrap()[0].clone();
        assert_eq!(sent["language"], "en-GB");
        let sent_wav = read_wav(&base64_decode(sent["audio"].as_str().unwrap()).unwrap()).unwrap();
        assert!(sent_wav.bytes.len() < wav(16_000, 2, 2, 16).len(), "stereo was mixed down to mono before it went");
        s.run("edit.undo", &json!({})).unwrap();
        assert_eq!(body(&s), "Notes:", "one Undo takes the dictation out");
    }

    /// A recogniser standing in for the built-in one: says how long the audio was at 16 kHz, and records the
    /// language it was asked for.
    #[derive(Default)]
    struct Mock {
        asked: Mutex<Vec<(usize, Option<String>)>>,
    }

    impl Recognizer for Mock {
        fn transcribe(&self, samples: &[f32], language: Option<&str>) -> Result<wordcraft_speech::Transcript, String> {
            self.asked.lock().unwrap().push((samples.len(), language.map(str::to_string)));
            Ok(wordcraft_speech::Transcript {
                text: "  नमस्ते दुनिया ".into(), language: language.unwrap_or("hi").into(), seconds: 0.0
            })
        }
        fn name(&self) -> String {
            "Mock".into()
        }
    }

    /// With the built-in recogniser there, a recording is heard by it, not the add-in: resampled to 16 kHz, in the
    /// editing language when it knows it, or detected with `auto`. `engine` picks the add-in instead.
    #[test]
    fn the_builtin_recogniser_is_used_when_its_model_is_there() {
        let mock = Arc::new(Mock::default());
        let fake = Arc::new(Fake { caps: vec![SPEECH], ..Default::default() });
        let mut s = Session::new(wordcraft_doc::Document::new());
        s.editing_lang = Some("hi-IN".into());
        let audio = base64_encode(&wav(48_000, 1, 2, 16));
        let out = with_recognizer(Some(mock.clone()), || with_host(fake.clone(), || s.run("tools.dictate", &json!({"audio": audio})))).unwrap();
        assert_eq!(out["engine"], "builtin");
        assert_eq!(body(&s), "नमस्ते दुनिया", "the words are typed, trimmed");
        let (len, lang) = mock.asked.lock().unwrap()[0].clone();
        assert!((31_900..=32_100).contains(&len), "two seconds at 16 kHz, not 48 kHz: {len}");
        assert_eq!(lang.as_deref(), Some("hi"), "the editing language");
        assert!(fake.sent.lock().unwrap().is_empty(), "the add-in wasn't asked");

        with_recognizer(Some(mock.clone()), || s.run("tools.dictate", &json!({"audio": audio, "language": "auto"}))).unwrap();
        assert_eq!(mock.asked.lock().unwrap()[1].1, None, "auto: the language is detected");
        let out =
            with_recognizer(Some(mock.clone()), || with_host(fake.clone(), || s.run("tools.dictate", &json!({"audio": audio, "engine": "addin"}))))
                .unwrap();
        assert_eq!(out["engine"], "addin");
        assert_eq!(mock.asked.lock().unwrap().len(), 2, "the built-in recogniser wasn't asked");

        s.run("edit.undo", &json!({})).unwrap();
        s.run("edit.undo", &json!({})).unwrap();
        assert_eq!(body(&s), "नमस्ते दुनिया", "each dictation is one Undo step");
    }

    /// Without a model or an add-in, dictating says how to get one and changes nothing; asking for the built-in
    /// recogniser without its model says to download it. With no recording it opens the box.
    #[test]
    fn without_a_recogniser_dictation_says_to_get_one() {
        let mut s = Session::new(wordcraft_doc::Document::from_text("Text"));
        let audio = base64_encode(&wav(16_000, 1, 1, 16));
        let fake = Arc::new(Fake { caps: vec![addins::TRANSLATE], ..Default::default() });
        let err = with_recognizer(None, || with_host(fake, || s.run("tools.dictate", &json!({"audio": audio})))).unwrap_err();
        assert!(err.to_string().contains(&addins::none_installed(SPEECH)), "{err}");
        assert!(err.to_string().contains("tools.speechModel"), "{err}");
        let err = with_recognizer(None, || s.run("tools.dictate", &json!({"audio": audio, "engine": "builtin"}))).unwrap_err();
        assert!(err.to_string().contains("download"), "{err}");
        assert_eq!(body(&s), "Text");
        let opened = s.run("tools.dictate", &json!({})).unwrap();
        assert_eq!(opened["opened"], "dictate");
    }

    /// Downloading needs an explicit yes that names the size and source; an unknown model is refused.
    #[test]
    fn the_model_download_asks_for_agreement_first() {
        let mut s = Session::new(wordcraft_doc::Document::new());
        let err = s.run("tools.speechModel", &json!({"action": "download"})).unwrap_err().to_string();
        assert!(err.contains("MB") && err.contains("huggingface.co") && err.contains("accept"), "{err}");
        assert!(s.run("tools.speechModel", &json!({"action": "status", "model": "huge"})).is_err());
    }

    /// Only 16-bit PCM WAV within the size cap is taken.
    #[test]
    fn bad_recordings_are_refused_before_the_addin_is_asked() {
        assert!(read_wav(&wav(16_000, 1, 1, 16)).is_ok());
        assert!(read_wav(&wav(16_000, 1, 1, 8)).is_err(), "8-bit");
        assert!(read_wav(&wav(16_000, 3, 1, 16)).is_err(), "three channels");
        assert!(read_wav(&wav(4_000, 1, 1, 16)).is_err(), "too slow a rate");
        assert!(read_wav(b"RIFF\0\0\0\0WAVE").is_err(), "no chunks");
        assert!(read_wav(b"not a wav at all").is_err());
        let mut big = wav(16_000, 1, 1, 16);
        big.resize(MAX_WAV + 1, 0);
        assert!(read_wav(&big).is_err(), "over the cap");
        let mut s = Session::new(wordcraft_doc::Document::new());
        let fake = Arc::new(Fake { caps: vec![SPEECH], ..Default::default() });
        let bad = base64_encode(&wav(16_000, 1, 1, 8));
        assert!(with_recognizer(None, || with_host(fake.clone(), || s.run("tools.dictate", &json!({"audio": bad})))).is_err());
        assert!(fake.sent.lock().unwrap().is_empty(), "the add-in wasn't asked");
    }
}
