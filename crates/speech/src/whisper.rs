//! Running Whisper: the encoder–decoder from candle-transformers, with TuraWord's own front end ([`crate::mel`]),
//! token decoding ([`crate::bpe`]) and greedy search.
//!
//! Each window of up to 30 s is encoded once. The decoder is prompted with `<|startoftranscript|>`, the language,
//! `<|transcribe|>` and `<|notimestamps|>`, and the most likely token is taken until `<|endoftext|>`. Control tokens
//! other than the end are never chosen. With no language given, the decoder's guess after the first token picks
//! one. A window the model thinks holds no speech, and is unsure of the words for, gives no text: a pause doesn't
//! become a made-up sentence.
//!
//! Hindi, Marathi, Nepali and Sanskrit are written in Devanagari, but the smaller models often write Hindi speech
//! in the Perso-Arabic script (as Urdu). For those languages, tokens that start an Arabic-script character
//! (UTF-8 lead bytes D8–DB, U+0600–U+06FF) are never chosen, so the words come out in the script the language uses.

use std::path::Path;

use candle_core::{DType, Device, IndexOp, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::whisper::{Config, model::Whisper as Model};

use crate::bpe::Tokenizer;
use crate::mel::{LogMel, N_FRAMES, N_SAMPLES, SAMPLE_RATE};
use crate::{Transcript, vad};

/// Most tokens one window may give (half the decoder's context, as Whisper allows).
const MAX_TOKENS: usize = 224;
/// A window with a "no speech" probability above this, and an average log-probability below
/// [`LOGPROB_THRESHOLD`], is taken as silence.
const NO_SPEECH_THRESHOLD: f32 = 0.6;
const LOGPROB_THRESHOLD: f32 = -1.0;

fn err(e: candle_core::Error) -> String {
    format!("the speech model failed: {e}")
}

/// A loaded Whisper model.
pub struct Whisper {
    model: Model,
    tokenizer: Tokenizer,
    front: LogMel,
    device: Device,
    sot: u32,
    eot: u32,
    transcribe: u32,
    no_timestamps: u32,
    no_speech: Option<u32>,
    /// The language tokens: (code, id).
    languages: Vec<(String, u32)>,
    /// 0 for tokens that may be chosen, −∞ for those that may not.
    suppress: Vec<f32>,
    /// The language tokens of the languages written in Devanagari.
    devanagari: Vec<u32>,
    /// Tokens holding the start of an Arabic-script character.
    arabic_script: Vec<u32>,
}

impl Whisper {
    /// Loads the model in `dir` (config.json, tokenizer.json, model.safetensors), on the CPU.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let device = Device::Cpu;
        let read = |name: &str| std::fs::read(dir.join(name)).map_err(|e| format!("{name}: {e}"));
        let config: Config = serde_json::from_slice(&read("config.json")?).map_err(|e| format!("config.json: {e}"))?;
        let tokenizer = Tokenizer::from_json(&read("tokenizer.json")?)?;
        let weights = {
            let bytes = read("model.safetensors")?;
            candle_core::safetensors::load_buffer(&bytes, &device).map_err(err)?
        };
        let vb = VarBuilder::from_tensors(weights, DType::F32, &device);
        let model = Model::load(&vb, config.clone()).map_err(err)?;
        let token = |t: &str| tokenizer.token(t).ok_or_else(|| format!("the tokenizer has no {t}"));
        let (sot, eot) = (token("<|startoftranscript|>")?, token("<|endoftext|>")?);
        let (transcribe, no_timestamps) = (token("<|transcribe|>")?, token("<|notimestamps|>")?);
        let no_speech = tokenizer.token("<|nospeech|>").or_else(|| tokenizer.token("<|nocaptions|>"));
        let languages = tokenizer.languages();
        if languages.is_empty() {
            return Err("this speech model knows no languages: it isn't a multilingual Whisper model".into());
        }
        let mut suppress = vec![0f32; config.vocab_size];
        for (id, s) in suppress.iter_mut().enumerate() {
            if tokenizer.is_control(id as u32) && id as u32 != eot {
                *s = f32::NEG_INFINITY;
            }
        }
        for id in &config.suppress_tokens {
            if let Some(s) = suppress.get_mut(*id as usize) {
                *s = f32::NEG_INFINITY;
            }
        }
        let devanagari = languages.iter().filter(|(c, _)| matches!(c.as_str(), "hi" | "mr" | "ne" | "sa")).map(|(_, id)| *id).collect();
        let arabic_script = (0..tokenizer.len() as u32).filter(|id| tokenizer.piece(*id).is_some_and(|b| !devanagari_bytes(b))).collect();
        Ok(Self {
            model,
            tokenizer,
            front: LogMel::new(config.num_mel_bins),
            device,
            sot,
            eot,
            transcribe,
            no_timestamps,
            no_speech,
            languages,
            suppress,
            devanagari,
            arabic_script,
        })
    }

    /// The words in `samples` (16 kHz mono), in `language` (a Whisper code such as `hi`) or the language it hears.
    /// A recording longer than one window is cut at its pauses first.
    pub fn transcribe(&mut self, samples: &[f32], language: Option<&str>) -> Result<Transcript, String> {
        let language = match language {
            Some(code) => Some(self.language_token(code).ok_or_else(|| format!("the speech model doesn't know the language “{code}”"))?),
            None => None,
        };
        let mut text = String::new();
        let mut heard = None;
        let windows: Vec<Vec<f32>> =
            if samples.len() <= N_SAMPLES { vec![samples.to_vec()] } else { vad::split_recording(samples, SAMPLE_RATE, 28.0) };
        for window in windows {
            let (words, lang) = self.window(&window, language)?;
            heard = heard.or(Some(lang));
            let words = words.trim();
            if !words.is_empty() {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(words);
            }
        }
        let language = heard.and_then(|id| self.languages.iter().find(|(_, t)| *t == id)).map(|(c, _)| c.clone()).unwrap_or_default();
        Ok(Transcript { text, language, seconds: samples.len() as f64 / f64::from(SAMPLE_RATE) })
    }

    fn language_token(&self, code: &str) -> Option<u32> {
        self.languages.iter().find(|(c, _)| c == code).map(|(_, id)| *id)
    }

    /// The last position's logits for `tokens`, as a vector, and the logits at the first position.
    fn step(&mut self, tokens: &[u32], audio: &Tensor, first: bool) -> Result<(Vec<f32>, Option<Vec<f32>>), String> {
        let input = Tensor::new(tokens, &self.device).and_then(|t| t.unsqueeze(0)).map_err(err)?;
        let ys = self.model.decoder.forward(&input, audio, first).map_err(err)?;
        let (_, len, _) = ys.dims3().map_err(err)?;
        let last = ys
            .i((..1, len - 1..))
            .and_then(|y| self.model.decoder.final_linear(&y))
            .and_then(|l| l.i((0, 0)))
            .and_then(|l| l.to_vec1::<f32>())
            .map_err(err)?;
        let start = if first {
            Some(
                ys.i((..1, ..1))
                    .and_then(|y| self.model.decoder.final_linear(&y))
                    .and_then(|l| l.i((0, 0)))
                    .and_then(|l| l.to_vec1::<f32>())
                    .map_err(err)?,
            )
        } else {
            None
        };
        Ok((last, start))
    }

    fn window(&mut self, samples: &[f32], language: Option<u32>) -> Result<(String, u32), String> {
        let mel = self.front.compute(samples);
        let n_mels = self.front.n_mels();
        let mel = Tensor::from_vec(mel, (1, n_mels, N_FRAMES), &self.device).map_err(err)?;
        let audio = self.model.encoder.forward(&mel, true).map_err(err)?;
        let language = match language {
            Some(id) => id,
            None => {
                let (logits, _) = self.step(&[self.sot], &audio, true)?;
                self.languages
                    .iter()
                    .map(|(_, id)| *id)
                    .max_by(|a, b| logits.get(*a as usize).unwrap_or(&f32::MIN).total_cmp(logits.get(*b as usize).unwrap_or(&f32::MIN)))
                    .unwrap_or(self.sot)
            }
        };
        let mut tokens = vec![self.sot, language, self.transcribe, self.no_timestamps];
        let prompt = tokens.len();
        let mut logprob_sum = 0f32;
        let mut no_speech = 0f32;
        for i in 0..MAX_TOKENS {
            let (mut logits, start) = self.step(&tokens, &audio, i == 0)?;
            if let (Some(start), Some(ns)) = (start, self.no_speech) {
                no_speech = softmax_at(&start, ns as usize);
            }
            for (l, s) in logits.iter_mut().zip(&self.suppress) {
                *l += s;
            }
            if self.devanagari.contains(&language) {
                for id in &self.arabic_script {
                    if let Some(l) = logits.get_mut(*id as usize) {
                        *l = f32::NEG_INFINITY;
                    }
                }
            }
            if i == 0 {
                // Whisper never starts with a bare space or with the end.
                for id in [220usize, self.eot as usize] {
                    if let Some(l) = logits.get_mut(id) {
                        *l = f32::NEG_INFINITY;
                    }
                }
            }
            let (best, _) = logits.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).ok_or("the speech model gave no answer")?;
            logprob_sum += log_softmax_at(&logits, best);
            if best as u32 == self.eot {
                break;
            }
            tokens.push(best as u32);
            if let Some(extra) = repeating(&tokens[prompt..]) {
                tokens.truncate(tokens.len() - extra);
                break;
            }
        }
        let said = &tokens[prompt..];
        let average = logprob_sum / (said.len() + 1) as f32;
        if no_speech > NO_SPEECH_THRESHOLD && average < LOGPROB_THRESHOLD {
            return Ok((String::new(), language));
        }
        Ok((self.tokenizer.decode(said), language))
    }
}

/// Whether `bytes` could be part of Devanagari text: Devanagari characters (U+0900–U+097F, UTF-8 `E0 A4|A5 xx`)
/// or pieces of them, digits, spaces and punctuation; no other script's letters.
fn devanagari_bytes(bytes: &[u8]) -> bool {
    bytes.iter().enumerate().all(|(i, b)| match b {
        0x00..=0x7F => !b.is_ascii_alphabetic(),
        0x80..=0xBF => i != 1 || bytes[0] != 0xE0 || matches!(b, 0xA4 | 0xA5),
        0xE0 => bytes.get(i + 1).is_none_or(|n| matches!(n, 0xA4 | 0xA5)),
        _ => false,
    })
}

fn softmax_at(logits: &[f32], at: usize) -> f32 {
    log_softmax_at(logits, at).exp()
}

fn log_softmax_at(logits: &[f32], at: usize) -> f32 {
    let max = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let sum: f32 = logits.iter().map(|l| (l - max).exp()).sum();
    logits.get(at).map_or(f32::NEG_INFINITY, |l| l - max - sum.ln())
}

/// When the tokens end in the same run of tokens over and over (the model is stuck in a loop), how many tokens
/// the repeats past the first copy take up.
fn repeating(said: &[u32]) -> Option<usize> {
    (1..=48).find_map(|n| {
        let times = (24 / n + 2).max(3);
        let stuck = said.len() >= n * times && {
            let tail = &said[said.len() - n..];
            (1..times).all(|k| &said[said.len() - n * (k + 1)..said.len() - n * k] == tail)
        };
        stuck.then_some(n * (times - 1))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stuck_loop_is_noticed() {
        let mut loop_ = vec![1, 2, 3];
        for _ in 0..20 {
            loop_.extend([7, 8]);
        }
        let extra = repeating(&loop_).unwrap();
        assert!(loop_.len() - extra > 3, "one copy of the loop is kept");
        assert!(repeating(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]).is_none());
        assert!(repeating(&[5, 5, 5]).is_none(), "a few repeats are fine");
        let phrase: Vec<u32> = (100..112).collect();
        let long: Vec<u32> = phrase.iter().cycle().take(12 * 4).copied().collect();
        assert!(repeating(&long).is_some(), "a long phrase said again and again is a loop too");
    }
}
