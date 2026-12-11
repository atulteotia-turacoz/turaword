//! Sample-rate conversion to the 16 kHz the model hears: band-limited interpolation with a Blackman-windowed sinc.
//!
//! Each output sample at input time `t` is `Σ x[j]·h(t − j)`, with `h(x) = c·sinc(c·x)·w(x/W)`: `c` is the cut-off
//! as a fraction of the input's Nyquist frequency (a little below the lower of the two rates' Nyquist, so going
//! down doesn't alias), `W` the half-width in input samples, and `w` the Blackman window
//! `0.42 + 0.5·cos(πu) + 0.08·cos(2πu)`. The weights are divided by their sum, so a steady level stays steady even at
//! the ends.

/// Zero crossings of the sinc on each side of the centre.
const ZEROS: f64 = 16.0;

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-9 {
        1.0
    } else {
        let px = std::f64::consts::PI * x;
        px.sin() / px
    }
}

fn blackman(u: f64) -> f64 {
    let pu = std::f64::consts::PI * u;
    0.42 + 0.5 * pu.cos() + 0.08 * (2.0 * pu).cos()
}

/// `input` at `from` Hz, converted to `to` Hz.
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() || from == 0 || to == 0 {
        return input.to_vec();
    }
    let step = f64::from(from) / f64::from(to);
    let cutoff = (f64::from(to) / f64::from(from)).min(1.0) * 0.94;
    let half = (ZEROS / cutoff).ceil();
    let out_len = ((input.len() as f64) / step).round() as usize;
    let last = input.len() as i64 - 1;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let t = i as f64 * step;
        let first = ((t - half).ceil() as i64).max(0);
        let end = ((t + half).floor() as i64).min(last);
        let (mut sum, mut weight) = (0f64, 0f64);
        for j in first..=end {
            let x = t - j as f64;
            let h = cutoff * sinc(cutoff * x) * blackman(x / half);
            sum += h * f64::from(input[j as usize]);
            weight += h;
        }
        out.push(if weight.abs() > 1e-12 { (sum / weight) as f32 } else { 0.0 });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f64, rate: u32, seconds: f64) -> Vec<f32> {
        let n = (seconds * f64::from(rate)) as usize;
        (0..n).map(|i| (std::f64::consts::TAU * hz * i as f64 / f64::from(rate)).sin() as f32 * 0.5).collect()
    }

    /// Sign changes per second / 2: the frequency of a pure tone.
    fn frequency(x: &[f32], rate: u32) -> f64 {
        let crossings = x.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count();
        crossings as f64 / 2.0 / (x.len() as f64 / f64::from(rate))
    }

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
    }

    #[test]
    fn resampling_keeps_the_length_in_time_and_the_pitch() {
        for (from, to) in [(48_000, 16_000), (44_100, 16_000), (8_000, 16_000), (22_050, 16_000)] {
            let x = tone(440.0, from, 1.0);
            let y = resample(&x, from, to);
            let expected = x.len() as f64 * f64::from(to) / f64::from(from);
            assert!((y.len() as f64 - expected).abs() <= 1.0, "{from}→{to}: {} samples", y.len());
            let f = frequency(&y, to);
            assert!((f - 440.0).abs() < 3.0, "{from}→{to}: {f} Hz");
            assert!((rms(&y) - rms(&x)).abs() < 0.03, "{from}→{to}: the level is kept");
        }
        assert_eq!(resample(&[0.1, 0.2], 16_000, 16_000), vec![0.1, 0.2]);
        assert!(resample(&[], 48_000, 16_000).is_empty());
    }

    /// Going down, a tone the new rate can carry passes, and one above its Nyquist frequency is filtered out
    /// instead of folding back as a false lower tone.
    #[test]
    fn going_down_filters_what_the_new_rate_cant_carry() {
        let pass = resample(&tone(5_000.0, 48_000, 0.5), 48_000, 16_000);
        let stop = resample(&tone(12_000.0, 48_000, 0.5), 48_000, 16_000);
        let middle = |x: &[f32]| x[400..x.len() - 400].to_vec();
        assert!(rms(&middle(&pass)) > 0.3, "5 kHz passes");
        assert!(rms(&middle(&stop)) < 0.02, "12 kHz is removed, not aliased to 4 kHz");
    }
}
