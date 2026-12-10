//! Cutting live audio into utterances at pauses: a simple energy-based voice activity check.
//!
//! The audio is read in 30 ms frames. A frame is voiced when its RMS level is well above the background (a noise
//! floor that follows the quiet frames) and above an absolute minimum. A chunk starts at the first voiced frame
//! (with a little of the audio before it, so the first sound isn't clipped), and ends after a pause of
//! [`Settings::pause_ms`], or at [`Settings::max_seconds`] whatever is happening. Chunks with too little voiced
//! audio (a click, a cough) are dropped.

use std::collections::VecDeque;

/// How chunks are cut.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// Silence that ends a chunk.
    pub pause_ms: u32,
    /// The longest chunk.
    pub max_seconds: f32,
    /// Voiced audio a chunk needs to be kept.
    pub min_voiced_ms: u32,
    /// Audio kept from before the first voiced frame.
    pub preroll_ms: u32,
    /// The lowest RMS level counted as voice, whatever the background.
    pub min_level: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self { pause_ms: 700, max_seconds: 20.0, min_voiced_ms: 250, preroll_ms: 250, min_level: 0.006 }
    }
}

/// Splits a stream of mono samples into chunks of speech.
#[derive(Debug)]
pub struct Chunker {
    settings: Settings,
    frame_len: usize,
    frame_ms: f32,
    /// Samples not yet making a whole frame.
    partial: Vec<f32>,
    /// The chunk being collected; empty when not in speech.
    chunk: Vec<f32>,
    in_speech: bool,
    silent_frames: u32,
    voiced_frames: u32,
    preroll: VecDeque<f32>,
    floor: f32,
    level: f32,
}

impl Chunker {
    /// A chunker for audio at `rate` Hz.
    pub fn new(rate: u32, settings: Settings) -> Self {
        let frame_len = (rate as usize * 30 / 1000).max(1);
        Self {
            settings,
            frame_len,
            frame_ms: frame_len as f32 * 1000.0 / rate.max(1) as f32,
            partial: Vec::with_capacity(frame_len),
            chunk: Vec::new(),
            in_speech: false,
            silent_frames: 0,
            voiced_frames: 0,
            preroll: VecDeque::new(),
            floor: settings.min_level / 3.0,
            level: 0.0,
        }
    }

    /// Whether a chunk is being collected: someone is speaking, or only just stopped.
    pub fn hearing(&self) -> bool {
        self.in_speech
    }

    /// The last frame's RMS level.
    pub fn level(&self) -> f32 {
        self.level
    }

    /// Takes more samples; gives the chunks they completed.
    pub fn push(&mut self, samples: &[f32]) -> Vec<Vec<f32>> {
        let mut out = Vec::new();
        for s in samples {
            self.partial.push(*s);
            if self.partial.len() == self.frame_len {
                let frame = std::mem::take(&mut self.partial);
                if let Some(chunk) = self.frame(&frame) {
                    out.push(chunk);
                }
                self.partial = frame;
                self.partial.clear();
            }
        }
        out
    }

    /// Ends the stream: the chunk being collected, if it holds enough speech.
    pub fn finish(&mut self) -> Option<Vec<f32>> {
        let partial = std::mem::take(&mut self.partial);
        if self.in_speech {
            self.chunk.extend_from_slice(&partial);
        }
        self.end_chunk()
    }

    fn frame(&mut self, frame: &[f32]) -> Option<Vec<f32>> {
        let rms = (frame.iter().map(|v| v * v).sum::<f32>() / frame.len() as f32).sqrt();
        self.level = rms;
        let voiced = rms > self.settings.min_level && rms > self.floor * 3.0;
        if !voiced {
            // The background: fall at once to a quieter frame, rise slowly towards a louder one.
            self.floor = if rms < self.floor { rms.max(1e-5) } else { self.floor + (rms - self.floor) * 0.05 };
        }
        if !self.in_speech {
            if voiced {
                self.in_speech = true;
                self.chunk = self.preroll.drain(..).collect();
                self.chunk.extend_from_slice(frame);
                self.voiced_frames = 1;
                self.silent_frames = 0;
            } else {
                self.preroll.extend(frame);
                let keep = (self.settings.preroll_ms as f32 / self.frame_ms).ceil() as usize * self.frame_len;
                while self.preroll.len() > keep {
                    self.preroll.pop_front();
                }
            }
            return None;
        }
        self.chunk.extend_from_slice(frame);
        if voiced {
            self.voiced_frames += 1;
            self.silent_frames = 0;
        } else {
            self.silent_frames += 1;
        }
        let paused = self.silent_frames as f32 * self.frame_ms >= self.settings.pause_ms as f32;
        let full = self.chunk.len() as f32 >= self.settings.max_seconds * 1000.0 / self.frame_ms * self.frame_len as f32;
        if paused {
            // Keep a short tail of the pause; the rest is silence the model doesn't need.
            let tail = (200.0 / self.frame_ms).ceil() as usize * self.frame_len;
            let silent = self.silent_frames as usize * self.frame_len;
            let cut = self.chunk.len().saturating_sub(silent.saturating_sub(tail));
            self.chunk.truncate(cut);
            return self.end_chunk();
        }
        if full {
            let chunk = self.end_chunk();
            // Still speaking: the next chunk carries on at once.
            self.in_speech = voiced;
            self.voiced_frames = u32::from(voiced);
            return chunk;
        }
        None
    }

    fn end_chunk(&mut self) -> Option<Vec<f32>> {
        let chunk = std::mem::take(&mut self.chunk);
        let enough = self.voiced_frames as f32 * self.frame_ms >= self.settings.min_voiced_ms as f32;
        self.in_speech = false;
        self.voiced_frames = 0;
        self.silent_frames = 0;
        (enough && !chunk.is_empty()).then_some(chunk)
    }
}

/// Cuts a whole recording into chunks at pauses, each at most `max_seconds`. A recording with no pause the check
/// can find (too quiet, or noisy throughout) is cut every `max_seconds` instead, so nothing is left out.
pub fn split_recording(samples: &[f32], rate: u32, max_seconds: f32) -> Vec<Vec<f32>> {
    let mut c = Chunker::new(rate, Settings { max_seconds, pause_ms: 500, ..Settings::default() });
    let mut chunks = c.push(samples);
    chunks.extend(c.finish());
    if chunks.is_empty() && !samples.is_empty() {
        let len = ((max_seconds * rate as f32) as usize).max(1);
        chunks = samples.chunks(len).map(<[f32]>::to_vec).collect();
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 16_000;

    /// Speech stand-in: a tone that wavers in loudness, as a voice does.
    fn voice(seconds: f32) -> Vec<f32> {
        let n = (seconds * RATE as f32) as usize;
        (0..n)
            .map(|i| {
                let t = i as f32 / RATE as f32;
                (0.15 + 0.1 * (t * 9.0).sin()) * (std::f32::consts::TAU * 220.0 * t).sin()
            })
            .collect()
    }

    /// Background: very quiet noise.
    fn hush(seconds: f32) -> Vec<f32> {
        let n = (seconds * RATE as f32) as usize;
        let mut x = 12345u32;
        (0..n)
            .map(|_| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                ((x >> 16) as f32 / 32768.0 - 1.0) * 0.001
            })
            .collect()
    }

    fn seconds(x: &[f32]) -> f32 {
        x.len() as f32 / RATE as f32
    }

    #[test]
    fn speech_is_cut_at_the_pauses() {
        let mut audio = hush(1.0);
        audio.extend(voice(2.0));
        audio.extend(hush(1.0));
        audio.extend(voice(1.5));
        audio.extend(hush(1.0));
        let mut c = Chunker::new(RATE, Settings::default());
        // Fed in device-sized blocks.
        let mut chunks: Vec<Vec<f32>> = audio.chunks(441).flat_map(|b| c.push(b)).collect();
        chunks.extend(c.finish());
        assert_eq!(chunks.len(), 2, "one chunk per utterance");
        assert!(seconds(&chunks[0]) >= 2.0 && seconds(&chunks[0]) < 3.0, "{}", seconds(&chunks[0]));
        assert!(seconds(&chunks[1]) >= 1.5 && seconds(&chunks[1]) < 2.5, "{}", seconds(&chunks[1]));
        assert!(!c.hearing());
    }

    #[test]
    fn a_long_stretch_without_a_pause_is_cut_at_the_cap() {
        let mut audio = voice(50.0);
        audio.extend(hush(1.0));
        let mut c = Chunker::new(RATE, Settings::default());
        let mut chunks = c.push(&audio);
        chunks.extend(c.finish());
        assert!(chunks.len() >= 3, "{}", chunks.len());
        assert!(chunks.iter().all(|ch| seconds(ch) <= 20.05), "no chunk is longer than the cap");
        let total: f32 = chunks.iter().map(|ch| seconds(ch)).sum();
        assert!(total >= 49.0, "nothing is lost: {total}");
    }

    #[test]
    fn clicks_and_silence_give_no_chunks() {
        let mut audio = hush(1.0);
        audio.extend(voice(0.06));
        audio.extend(hush(2.0));
        let mut c = Chunker::new(RATE, Settings::default());
        let mut chunks = c.push(&audio);
        chunks.extend(c.finish());
        assert!(chunks.is_empty(), "a click isn't speech");
        // Speech still going at the end of the stream is kept.
        let mut c = Chunker::new(RATE, Settings::default());
        assert!(c.push(&voice(1.0)).is_empty());
        assert!(c.hearing());
        assert!(c.finish().is_some());
    }

    #[test]
    fn a_recording_without_pauses_is_still_split_whole() {
        let quiet: Vec<f32> = voice(70.0).iter().map(|v| v * 0.01).collect();
        let parts = split_recording(&quiet, RATE, 28.0);
        assert_eq!(parts.len(), 3);
        assert_eq!(parts.iter().map(Vec::len).sum::<usize>(), quiet.len());
        let mut talk = voice(3.0);
        talk.extend(hush(1.0));
        talk.extend(voice(3.0));
        assert_eq!(split_recording(&talk, RATE, 28.0).len(), 2);
    }
}
