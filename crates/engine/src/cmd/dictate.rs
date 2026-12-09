//! Dictate (Home › Voice): speech turned into text at the caret.
//!
//! WordCraft has no speech recogniser of its own. A `speech` add-in transcribes (`transcribe`, docs/addins.md), and
//! the text goes in through typing ([`type_text`]), so one Undo takes it out again.
//!
//! WordCraft can't listen to the microphone yet: neither it nor craft-libs captures audio, so dictation works on a
//! recording, a WAV file given as `audio` or `path`. The window's Dictate button opens a box that says so and offers
//! to transcribe an audio file.

use serde_json::{Value, json};

use super::addins::{MAX_TEXT, tag};
use super::insert::{base64_decode, base64_encode};
use super::type_text;
use crate::addins::{self, AddinHost, AddinInfo, SPEECH};
use crate::{CmdError, CmdResult, CommandSpec, Session, p};

/// Largest recording taken, bytes: its base64 stays under the add-in protocol's 64 MB line.
pub const MAX_WAV: usize = 32 << 20;

/// Why the Dictate button doesn't listen.
pub const NO_MICROPHONE: &str =
    "Live dictation from the microphone isn't available yet: WordCraft has no microphone support. Transcribe a WAV recording instead.";

pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec::new("tools.dictate", "Dictate", "Home › Voice", dictate).params(
        r#"{"audio"?: base64 WAV (16-bit PCM, mono or stereo, at most 32 MB), "path"?: a .wav file, "language"?: tag (default: the editing language), "addin"?: id, "text"?: string (a transcript to insert as given)}  (the recording is transcribed by a speech add-in and typed at the caret; with none of audio, path and text the window opens the Dictate box; there is no live microphone dictation yet) → {"text", "addin", "seconds"}"#,
    )]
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
    crate::file_access::check_read(path).map_err(CmdError::Failed)?;
    let size = std::fs::metadata(path).map_err(|e| CmdError::Failed(format!("can't read {path}: {e}")))?.len();
    if size > MAX_WAV as u64 {
        return Err(CmdError::Failed("the recording is larger than 32 MB: split it into shorter recordings".into()));
    }
    std::fs::read(path).map(Some).map_err(|e| CmdError::Failed(format!("can't read {path}: {e}")))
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
    let language = language(s, v)?;
    let Some(bytes) = recording(v)? else {
        s.push_ui_request(json!({"open": "dictate"}));
        return Ok(json!({"opened": "dictate", "listening": false, "microphone": false, "note": NO_MICROPHONE}));
    };
    let wav = read_wav(&bytes).map_err(CmdError::Params)?;
    let h = addins::host().ok_or_else(|| CmdError::Disabled(addins::unavailable()))?;
    let addin = addins::pick(h.as_ref(), SPEECH, p::str(v, "addin")).map_err(CmdError::Failed)?;
    let text = transcribe(h.as_ref(), &addin, &wav, &language).map_err(CmdError::Failed)?;
    let typed = insert(s, &text)?;
    Ok(json!({"text": typed, "addin": addin.id, "language": language, "seconds": wav.seconds}))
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
        let out = with_host(fake.clone(), || s.run("tools.dictate", &json!({"audio": audio, "language": "en-GB"}))).unwrap();
        assert_eq!(body(&s), "Notes: hello hello", "the words are at the caret, spaced from the word before");
        assert_eq!(out["addin"], "speech-addin");
        let sent = fake.sent.lock().unwrap()[0].clone();
        assert_eq!(sent["language"], "en-GB");
        let sent_wav = read_wav(&base64_decode(sent["audio"].as_str().unwrap()).unwrap()).unwrap();
        assert!(sent_wav.bytes.len() < wav(16_000, 2, 2, 16).len(), "stereo was mixed down to mono before it went");
        s.run("edit.undo", &json!({})).unwrap();
        assert_eq!(body(&s), "Notes:", "one Undo takes the dictation out");
    }

    /// Without a speech add-in, dictating says to get one and changes nothing; with no recording it opens the box and
    /// says the microphone isn't supported.
    #[test]
    fn without_a_speech_addin_dictation_says_to_get_one() {
        let mut s = Session::new(wordcraft_doc::Document::from_text("Text"));
        let audio = base64_encode(&wav(16_000, 1, 1, 16));
        let fake = Arc::new(Fake { caps: vec![addins::TRANSLATE], ..Default::default() });
        let err = with_host(fake, || s.run("tools.dictate", &json!({"audio": audio}))).unwrap_err();
        assert!(err.to_string().contains(&addins::none_installed(SPEECH)), "{err}");
        assert_eq!(body(&s), "Text");
        let opened = s.run("tools.dictate", &json!({})).unwrap();
        assert_eq!(opened["listening"], false, "it never claims to listen");
        assert!(opened["note"].as_str().is_some_and(|n| n.contains("microphone")));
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
        assert!(with_host(fake.clone(), || s.run("tools.dictate", &json!({"audio": bad}))).is_err());
        assert!(fake.sent.lock().unwrap().is_empty(), "the add-in wasn't asked");
    }
}
