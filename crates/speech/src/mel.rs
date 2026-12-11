//! Whisper's input: an 80-band log-mel spectrogram of 30 seconds of 16 kHz audio, 3000 frames.
//!
//! Written from the published definition, not from any implementation:
//!
//! - Short-time Fourier transform: frames of [`N_FFT`] = 400 samples (25 ms) every [`HOP`] = 160 samples (10 ms),
//!   weighted by a periodic Hann window `w[n] = 0.5 − 0.5·cos(2πn/N)`. Frame `t` is centred on sample `t·HOP`: the
//!   signal is mirrored (without repeating the edge sample) for `N/2` samples beyond each end. The power spectrum is
//!   `|X_k|²` for the `N/2 + 1` = 201 bins `k·16000/400` Hz.
//! - Mel bands: the Slaney scale (M. Slaney, *Auditory Toolbox*, 1998), linear below 1 kHz (`m = 3f/200`) and
//!   logarithmic above it (`m = 15 + ln(f/1000)/(ln 6.4/27)`). [`N_MELS`] + 2 points are spaced evenly in mels
//!   from 0 Hz to the Nyquist frequency; band `i` is the triangle rising from point `i` to point `i+1` and falling
//!   to point `i+2`, scaled by `2/(f_{i+2} − f_i)` so every band has the same area.
//! - Compression: `log10` of each band's energy (floored at 10⁻¹⁰), raised to at least 8 (80 dB) below the
//!   loudest value, then mapped by `(x + 4)/4`.

/// Samples per second the model hears.
pub const SAMPLE_RATE: u32 = 16_000;
/// Samples in one analysis frame.
pub const N_FFT: usize = 400;
/// Samples between frames.
pub const HOP: usize = 160;
/// Mel bands of the models TuraWord offers.
pub const N_MELS: usize = 80;
/// Samples in one 30-second window.
pub const N_SAMPLES: usize = 30 * SAMPLE_RATE as usize;
/// Frames in one window.
pub const N_FRAMES: usize = N_SAMPLES / HOP;
/// Frequency bins in a frame's spectrum.
pub const N_BINS: usize = N_FFT / 2 + 1;

/// Hertz to Slaney mels.
pub fn hz_to_mel(f: f64) -> f64 {
    let log_step = 6.4f64.ln() / 27.0;
    if f >= 1000.0 { 15.0 + (f / 1000.0).ln() / log_step } else { f * 3.0 / 200.0 }
}

/// Slaney mels to hertz.
pub fn mel_to_hz(m: f64) -> f64 {
    let log_step = 6.4f64.ln() / 27.0;
    if m >= 15.0 { 1000.0 * ((m - 15.0) * log_step).exp() } else { m * 200.0 / 3.0 }
}

/// The mel filterbank: `n_mels` rows of `n_fft/2 + 1` weights, row after row.
pub fn filterbank(n_mels: usize, n_fft: usize, rate: f64) -> Vec<f32> {
    let bins = n_fft / 2 + 1;
    let top = hz_to_mel(rate / 2.0);
    let points: Vec<f64> = (0..n_mels + 2).map(|i| mel_to_hz(top * i as f64 / (n_mels + 1) as f64)).collect();
    let mut out = vec![0f32; n_mels * bins];
    for (band, row) in out.chunks_exact_mut(bins).enumerate() {
        let (lo, mid, hi) = (points[band], points[band + 1], points[band + 2]);
        let area = 2.0 / (hi - lo);
        for (k, w) in row.iter_mut().enumerate() {
            let f = k as f64 * rate / n_fft as f64;
            let rise = (f - lo) / (mid - lo);
            let fall = (hi - f) / (hi - mid);
            *w = (rise.min(fall).max(0.0) * area) as f32;
        }
    }
    out
}

/// Precomputed tables for [`LogMel::compute`].
pub struct LogMel {
    n_mels: usize,
    filters: Vec<f32>,
    window: Vec<f32>,
    /// `cos(2πkn/N)` and `sin(2πkn/N)` for every bin `k` and sample `n`, bin after bin.
    cos: Vec<f32>,
    sin: Vec<f32>,
}

impl LogMel {
    /// The tables for `n_mels` bands.
    pub fn new(n_mels: usize) -> Self {
        let tau = std::f64::consts::TAU;
        let window = (0..N_FFT).map(|n| (0.5 - 0.5 * (tau * n as f64 / N_FFT as f64).cos()) as f32).collect();
        let mut cos = Vec::with_capacity(N_BINS * N_FFT);
        let mut sin = Vec::with_capacity(N_BINS * N_FFT);
        for k in 0..N_BINS {
            for n in 0..N_FFT {
                let angle = tau * ((k * n) % N_FFT) as f64 / N_FFT as f64;
                cos.push(angle.cos() as f32);
                sin.push(angle.sin() as f32);
            }
        }
        Self { n_mels, filters: filterbank(n_mels, N_FFT, f64::from(SAMPLE_RATE)), window, cos, sin }
    }

    /// Bands this front end makes.
    pub fn n_mels(&self) -> usize {
        self.n_mels
    }

    /// The log-mel spectrogram of `samples` (16 kHz, at most 30 s; longer is cut, shorter is padded with silence):
    /// [`N_FRAMES`] frames for each band, band after band, as the encoder takes them.
    pub fn compute(&self, samples: &[f32]) -> Vec<f32> {
        let len = samples.len().min(N_SAMPLES);
        let audio = samples.get(..len).unwrap_or_default();
        let half = N_FFT / 2;
        // The padded signal at `i` (index into the mirrored, zero-padded 30 s window).
        let at = |i: usize| -> f32 {
            let total = N_SAMPLES;
            let j = if i < half {
                half - i
            } else if i - half < total {
                i - half
            } else {
                // Mirrored past the end of the 30 s window: silence there, except when the audio fills it.
                (2 * total).saturating_sub(i - half + 2)
            };
            audio.get(j).copied().unwrap_or(0.0)
        };
        let mut mel = vec![0f32; self.n_mels * N_FRAMES];
        let mut frame = vec![0f32; N_FFT];
        let mut power = vec![0f32; N_BINS];
        // Frames that only see the silence after the audio have no energy; skipping them makes a short chunk cheap.
        let last_heard = (len + half).div_ceil(HOP).min(N_FRAMES);
        for t in 0..last_heard {
            for (n, v) in frame.iter_mut().enumerate() {
                *v = at(t * HOP + n) * self.window[n];
            }
            for (k, p) in power.iter_mut().enumerate() {
                let (c, s) = (&self.cos[k * N_FFT..(k + 1) * N_FFT], &self.sin[k * N_FFT..(k + 1) * N_FFT]);
                let (mut re, mut im) = (0f32, 0f32);
                for ((x, c), s) in frame.iter().zip(c).zip(s) {
                    re += x * c;
                    im -= x * s;
                }
                *p = re * re + im * im;
            }
            for (band, weights) in self.filters.as_chunks::<N_BINS>().0.iter().enumerate() {
                mel[band * N_FRAMES + t] = weights.iter().zip(&power).map(|(w, p)| w * p).sum();
            }
        }
        for v in &mut mel {
            *v = v.max(1e-10).log10();
        }
        let loudest = mel.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        for v in &mut mel {
            *v = (v.max(loudest - 8.0) + 4.0) / 4.0;
        }
        mel
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, seconds: f32, amplitude: f32) -> Vec<f32> {
        let n = (seconds * SAMPLE_RATE as f32) as usize;
        (0..n).map(|i| amplitude * (std::f32::consts::TAU * hz * i as f32 / SAMPLE_RATE as f32).sin()).collect()
    }

    /// The band holding the most energy, averaged over frames `0..frames`.
    fn loudest_band(mel: &[f32], frames: usize) -> usize {
        let energy = |b: usize| mel[b * N_FRAMES..b * N_FRAMES + frames].iter().sum::<f32>();
        (0..N_MELS).max_by(|a, b| energy(*a).total_cmp(&energy(*b))).unwrap()
    }

    #[test]
    fn the_mel_scale_round_trips_and_rises() {
        for f in [0.0, 300.0, 999.0, 1000.0, 4000.0, 8000.0] {
            assert!((mel_to_hz(hz_to_mel(f)) - f).abs() < 1e-6, "{f}");
        }
        assert!(hz_to_mel(500.0) < hz_to_mel(1500.0) && hz_to_mel(1500.0) < hz_to_mel(6000.0));
        // Linear below 1 kHz, compressed above: the octave 4–8 kHz spans fewer mels than four times 0.5–1 kHz.
        assert!(hz_to_mel(8000.0) - hz_to_mel(4000.0) < 4.0 * (hz_to_mel(1000.0) - hz_to_mel(500.0)));
    }

    /// Every band is a non-negative bump, each centred higher than the one before, and the bands cover the
    /// spectrum up to Nyquist with no gap.
    #[test]
    fn the_filterbank_is_ordered_triangles_that_cover_the_spectrum() {
        let fb = filterbank(N_MELS, N_FFT, 16_000.0);
        assert_eq!(fb.len(), N_MELS * N_BINS);
        assert!(fb.iter().all(|w| *w >= 0.0));
        let centre = |row: &[f32]| row.iter().enumerate().map(|(k, w)| k as f32 * w).sum::<f32>() / row.iter().sum::<f32>();
        let rows: Vec<&[f32]> = fb.as_chunks::<N_BINS>().0.iter().map(|r| r.as_slice()).collect();
        assert!(rows.iter().all(|r| r.iter().any(|w| *w > 0.0)), "no band is empty");
        for pair in rows.windows(2) {
            assert!(centre(pair[1]) > centre(pair[0]), "bands rise in frequency");
        }
        // Higher bands are wider, so their peaks are lower (equal area).
        let peak = |r: &[f32]| r.iter().copied().fold(0.0, f32::max);
        assert!(peak(rows[N_MELS - 1]) < peak(rows[N_MELS / 2]));
        // Every bin between the first band's start and Nyquist is covered by some band.
        for k in 1..N_BINS - 1 {
            assert!(rows.iter().any(|r| r[k] > 0.0), "bin {k} is covered");
        }
    }

    /// A higher tone lands in a higher band; a louder one gives higher values; silence is flat.
    #[test]
    fn the_spectrogram_follows_pitch_and_loudness() {
        let lm = LogMel::new(N_MELS);
        let frames = 100;
        let low = lm.compute(&tone(440.0, 1.0, 0.3));
        let high = lm.compute(&tone(3000.0, 1.0, 0.3));
        assert_eq!(low.len(), N_MELS * N_FRAMES);
        let (b_low, b_high) = (loudest_band(&low, frames), loudest_band(&high, frames));
        assert!(b_high > b_low, "{b_high} > {b_low}");
        // The loudest band's centre is near the tone.
        let points: Vec<f64> = (0..N_MELS + 2).map(|i| mel_to_hz(hz_to_mel(8000.0) * i as f64 / (N_MELS + 1) as f64)).collect();
        assert!((points[b_low] - 50.0..points[b_low + 2] + 50.0).contains(&440.0));

        // Loudness: compare the tone's band in a mixture of a quiet and a loud half second.
        let mut mixed = tone(1000.0, 0.5, 0.01);
        mixed.extend(tone(1000.0, 0.5, 0.5));
        let m = lm.compute(&mixed);
        let band = loudest_band(&m, 100);
        let quiet = m[band * N_FRAMES + 20];
        let loud = m[band * N_FRAMES + 70];
        assert!(loud > quiet, "{loud} > {quiet}");

        let silence = lm.compute(&[]);
        assert!(silence.windows(2).all(|w| w[0] == w[1]), "silence has no structure");
        // After the audio ends the frames fall to the floor.
        assert!(low[b_low * N_FRAMES + 2000] < low[b_low * N_FRAMES + 50]);
    }
}
