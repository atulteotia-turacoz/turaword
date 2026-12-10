//! TuraWord's built-in speech recogniser, for Home › Voice › Dictate.
//!
//! OpenAI's Whisper (multilingual), run on the CPU in pure Rust through candle. The model isn't part of TuraWord:
//! it is downloaded on request ([`store`]), from the revision and with the SHA-256 pinned in [`models`]. The
//! front end ([`mel`]), the token decoder ([`bpe`]), the resampler ([`resample`]) and the pause detection ([`vad`])
//! are our own. [`mic`] (feature `microphone`) listens to the default input device and turns each utterance into
//! text on a thread of its own.
//!
//! In the browser there is no recogniser: [`Builtin`] says so and [`store`] has nothing installed.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod bpe;
pub mod mel;
pub mod models;
pub mod resample;
pub mod vad;

#[cfg(all(feature = "microphone", not(target_arch = "wasm32")))]
pub mod mic;
#[cfg(not(target_arch = "wasm32"))]
pub mod store;
#[cfg(not(target_arch = "wasm32"))]
mod whisper;

use std::sync::Arc;

pub use models::{DEFAULT_MODEL, LANGUAGES, MODELS, ModelInfo, megabytes, model, whisper_code};

/// What was heard.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Transcript {
    /// The words, trimmed; empty when nothing was said.
    pub text: String,
    /// The language listened for or detected (a Whisper code such as `en`), when known.
    pub language: String,
    /// How long the audio was.
    pub seconds: f64,
}

/// Turns 16 kHz mono audio into text.
pub trait Recognizer: Send + Sync {
    /// The words in `samples` (16 kHz, mono, −1..1), in `language` (a Whisper code) or the language heard.
    fn transcribe(&self, samples: &[f32], language: Option<&str>) -> Result<Transcript, String>;
    /// What it is called in messages.
    fn name(&self) -> String;
}

/// The built-in recogniser with a downloaded model. The model is loaded the first time it is asked and kept, one
/// at a time, for the rest of the process.
#[derive(Clone, Copy, Debug)]
pub struct Builtin {
    pub model: &'static ModelInfo,
}

impl Builtin {
    /// The recogniser for the first downloaded model, if there is one.
    pub fn installed() -> Option<Self> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            store::installed().map(|model| Self { model })
        }
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
    }

    /// As a shared [`Recognizer`].
    pub fn shared(self) -> Arc<dyn Recognizer> {
        Arc::new(self)
    }
}

/// Why there is no built-in recognition here.
pub fn unavailable() -> String {
    if cfg!(target_arch = "wasm32") {
        "speech recognition isn't available in the browser: use the desktop app".into()
    } else {
        "the speech model isn't downloaded: download it in the Dictate pane, or with tools.speechModel {\"action\": \"download\", \"accept\": true}"
            .into()
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod loaded {
    use std::sync::{Mutex, PoisonError};

    use super::whisper::Whisper;

    /// The loaded model and its id.
    pub(super) static MODEL: Mutex<Option<(&'static str, Whisper)>> = Mutex::new(None);

    /// Runs `f` with model `id` loaded (checking its files first when it isn't yet).
    pub(super) fn with<T>(m: &'static crate::ModelInfo, f: impl FnOnce(&mut Whisper) -> Result<T, String>) -> Result<T, String> {
        let mut held = MODEL.lock().unwrap_or_else(PoisonError::into_inner);
        if held.as_ref().is_none_or(|(id, _)| *id != m.id) {
            *held = None;
            let dir = crate::store::verify(m)?;
            *held = Some((m.id, Whisper::load(&dir)?));
        }
        match held.as_mut() {
            Some((_, w)) => f(w),
            None => Err("the speech model isn't loaded".into()),
        }
    }

    /// Forgets the loaded model (it was removed).
    pub(super) fn forget() {
        *MODEL.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// Forgets the loaded model, so the memory is given back and a removed model isn't used.
pub fn unload() {
    #[cfg(not(target_arch = "wasm32"))]
    loaded::forget();
}

impl Recognizer for Builtin {
    fn transcribe(&self, samples: &[f32], language: Option<&str>) -> Result<Transcript, String> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            loaded::with(self.model, |w| w.transcribe(samples, language))
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (samples, language);
            Err(unavailable())
        }
    }

    fn name(&self) -> String {
        format!("TuraWord ({})", self.model.name)
    }
}
