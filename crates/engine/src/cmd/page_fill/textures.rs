//! Fill Effects' textures: small tiles drawn here from seeded, wrapping noise, so they repeat over the page without a
//! seam and come out the same every time. Each is our own drawing, not a picture from anywhere else.

use image::{Rgba, RgbaImage};

/// A texture tile's side, pixels. Every noise lattice period below divides it, so the tile wraps.
pub(super) const SIDE: u32 = 128;

/// The textures, as `texture.name` names them.
pub const TEXTURES: [&str; 8] = ["paper", "canvas", "denim", "wood", "marble", "granite", "sand", "cork"];

/// The tile of texture `name`, or `None` for a name not in [`TEXTURES`].
pub(super) fn tile(name: &str) -> Option<RgbaImage> {
    let seed = TEXTURES.iter().position(|n| *n == name)? as u32 + 1;
    let shade: fn(u32, f32, f32) -> [f32; 3] = match name {
        "paper" => paper,
        "canvas" => canvas,
        "denim" => denim,
        "wood" => wood,
        "marble" => marble,
        "granite" => granite,
        "sand" => sand,
        _ => cork,
    };
    let n = SIDE as f32;
    Some(RgbaImage::from_fn(SIDE, SIDE, |x, y| {
        let [r, g, b] = shade(seed, x as f32 / n, y as f32 / n);
        let c = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
        Rgba([c(r), c(g), c(b), 255])
    }))
}

/// A well-mixed 32-bit hash of a lattice point and a seed (no randomness from the clock: the same input, the same
/// tile).
fn hash(x: u32, y: u32, seed: u32) -> u32 {
    let mut h = x.wrapping_mul(0x8DA6_B343) ^ y.wrapping_mul(0xD816_3841) ^ seed.wrapping_mul(0xCB1A_B31F);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^ (h >> 15)
}

/// The lattice value at `(x, y)`, in 0..1, the lattice wrapping every `period` points both ways.
fn lattice(x: i64, y: i64, period: u32, seed: u32) -> f32 {
    let p = i64::from(period.max(1));
    let (x, y) = (x.rem_euclid(p) as u32, y.rem_euclid(p) as u32);
    (hash(x, y, seed) >> 8) as f32 / (1u32 << 24) as f32
}

/// Smooth value noise at `(u, v)` in the unit tile, with `period` lattice cells across it; it wraps at the tile's
/// edges.
fn noise(u: f32, v: f32, period: u32, seed: u32) -> f32 {
    let (x, y) = (u * period as f32, v * period as f32);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let (sx, sy) = (s(fx), s(fy));
    let (ix, iy) = (x0 as i64, y0 as i64);
    let a = lattice(ix, iy, period, seed);
    let b = lattice(ix + 1, iy, period, seed);
    let c = lattice(ix, iy + 1, period, seed);
    let d = lattice(ix + 1, iy + 1, period, seed);
    let top = a + (b - a) * sx;
    let bottom = c + (d - c) * sx;
    top + (bottom - top) * sy
}

/// Several octaves of [`noise`] from `period` cells across, each twice as fine and half as strong; 0..1.
fn fbm(u: f32, v: f32, period: u32, octaves: u32, seed: u32) -> f32 {
    let (mut sum, mut weight, mut total, mut p) = (0.0, 1.0, 0.0, period);
    for o in 0..octaves {
        sum += noise(u, v, p, seed.wrapping_add(o * 101)) * weight;
        total += weight;
        weight *= 0.5;
        p = p.saturating_mul(2).min(SIDE);
    }
    if total > 0.0 { sum / total } else { 0.0 }
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn rgb(hex: u32) -> [f32; 3] {
    [((hex >> 16) & 0xFF) as f32 / 255.0, ((hex >> 8) & 0xFF) as f32 / 255.0, (hex & 0xFF) as f32 / 255.0]
}

/// A full turn: periodic functions of `TAU * k * u` with whole `k` wrap at the tile's edges.
const TAU: f32 = std::f32::consts::TAU;

/// Cream paper with soft fibres.
fn paper(seed: u32, u: f32, v: f32) -> [f32; 3] {
    let t = fbm(u, v, 8, 5, seed) * 0.7 + noise(u, v, 64, seed ^ 7) * 0.3;
    mix(rgb(0xE9E2CF), rgb(0xF8F4E8), t)
}

/// Undyed canvas: a plain weave of threads across and down.
fn canvas(seed: u32, u: f32, v: f32) -> [f32; 3] {
    let threads = 32.0;
    let across = (TAU * threads * v).sin() * 0.5 + 0.5;
    let down = (TAU * threads * u).sin() * 0.5 + 0.5;
    let over = ((u * threads).floor() as i64 + (v * threads).floor() as i64).rem_euclid(2) == 0;
    let weave = if over { across } else { down };
    let grain = fbm(u, v, 16, 3, seed);
    mix(rgb(0xBFAE8E), rgb(0xE6DCC4), weave * 0.6 + grain * 0.4)
}

/// Blue denim: a diagonal twill with faded threads.
fn denim(seed: u32, u: f32, v: f32) -> [f32; 3] {
    let twill = (TAU * 32.0 * (u + v)).sin() * 0.5 + 0.5;
    let fade = fbm(u, v, 8, 4, seed);
    let fleck = noise(u, v, 128, seed ^ 3);
    mix(rgb(0x1F3A5F), rgb(0x6E8DB5), twill * 0.45 + fade * 0.35 + fleck * 0.2)
}

/// Wood: growth rings bent by the grain.
fn wood(seed: u32, u: f32, v: f32) -> [f32; 3] {
    let warp = fbm(u, v, 4, 4, seed) * 3.0;
    let rings = (TAU * (6.0 * v + warp)).sin() * 0.5 + 0.5;
    let fibre = noise(u, v, 128, seed ^ 5) * 0.15;
    mix(rgb(0x8A5A2B), rgb(0xC89B63), rings.powf(0.6) * 0.85 + fibre)
}

/// White marble with grey veins.
fn marble(seed: u32, u: f32, v: f32) -> [f32; 3] {
    let turbulence = fbm(u, v, 4, 5, seed) * 4.0;
    let vein = ((TAU * (2.0 * (u + v)) + turbulence * TAU * 0.5).sin()).abs();
    let cloud = fbm(u, v, 8, 3, seed ^ 9);
    mix(rgb(0x8C8C94), rgb(0xF4F3F0), vein.powf(0.35) * 0.85 + cloud * 0.15)
}

/// Granite: grey, pink and black grains.
fn granite(seed: u32, u: f32, v: f32) -> [f32; 3] {
    let base = fbm(u, v, 16, 3, seed);
    let grain = noise(u, v, 64, seed ^ 11);
    let speck = noise(u, v, 128, seed ^ 13);
    let stone = mix(rgb(0x7D7A78), rgb(0xB9A8A2), base);
    let stone = if grain > 0.72 { mix(stone, rgb(0xC98F86), (grain - 0.72) * 3.0) } else { stone };
    if speck < 0.22 { mix(stone, rgb(0x1E1C1C), (0.22 - speck) * 4.0) } else { stone }
}

/// Fine sand: warm and grainy.
fn sand(seed: u32, u: f32, v: f32) -> [f32; 3] {
    let dunes = fbm(u, v, 4, 3, seed);
    let grain = noise(u, v, 128, seed ^ 17);
    mix(rgb(0xC9A86A), rgb(0xEBD6A4), dunes * 0.45 + grain * 0.55)
}

/// Cork: brown granules with dark pits.
fn cork(seed: u32, u: f32, v: f32) -> [f32; 3] {
    let blotch = fbm(u, v, 16, 3, seed);
    let pit = noise(u, v, 32, seed ^ 19);
    let crumb = noise(u, v, 128, seed ^ 23);
    let c = mix(rgb(0x8B5E34), rgb(0xC69666), blotch * 0.6 + crumb * 0.4);
    if pit < 0.2 { mix(c, rgb(0x4A2E16), (0.2 - pit) * 4.0) } else { c }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How far apart two columns of a tile are: the mean channel difference, 0..255.
    fn column_gap(img: &RgbaImage, a: u32, b: u32) -> f32 {
        let mut sum = 0u64;
        for y in 0..img.height() {
            let (p, q) = (img.get_pixel(a, y).0, img.get_pixel(b, y).0);
            sum += (0..3).map(|i| u64::from(p[i].abs_diff(q[i]))).sum::<u64>();
        }
        sum as f32 / (img.height() * 3) as f32
    }

    fn row_gap(img: &RgbaImage, a: u32, b: u32) -> f32 {
        let mut sum = 0u64;
        for x in 0..img.width() {
            let (p, q) = (img.get_pixel(x, a).0, img.get_pixel(x, b).0);
            sum += (0..3).map(|i| u64::from(p[i].abs_diff(q[i]))).sum::<u64>();
        }
        sum as f32 / (img.width() * 3) as f32
    }

    /// Each tile wraps: its right column runs into its left one (and its bottom row into its top) no more abruptly
    /// than neighbouring columns (rows) inside it do.
    #[test]
    fn every_texture_tiles_without_a_seam() {
        for name in TEXTURES {
            let img = tile(name).unwrap();
            let last = img.width() - 1;
            let inside: f32 = (1..last).map(|x| column_gap(&img, x - 1, x)).sum::<f32>() / (last - 1) as f32;
            let seam = column_gap(&img, last, 0);
            assert!(seam <= inside * 2.0 + 2.0, "{name}: left and right edges differ by {seam}, neighbours by {inside}");
            let last = img.height() - 1;
            let inside: f32 = (1..last).map(|y| row_gap(&img, y - 1, y)).sum::<f32>() / (last - 1) as f32;
            let seam = row_gap(&img, last, 0);
            assert!(seam <= inside * 2.0 + 2.0, "{name}: top and bottom edges differ by {seam}, neighbours by {inside}");
        }
    }

    /// The textures look different from one another, each has some grain, and drawing one twice gives the same tile.
    #[test]
    fn textures_differ_and_repeat_exactly() {
        let tiles: Vec<RgbaImage> = TEXTURES.iter().map(|n| tile(n).unwrap()).collect();
        for (i, a) in tiles.iter().enumerate() {
            let colours: std::collections::HashSet<[u8; 4]> = a.pixels().map(|p| p.0).collect();
            assert!(colours.len() > 16, "{} has grain", TEXTURES[i]);
            for (j, b) in tiles.iter().enumerate().skip(i + 1) {
                let gap: u64 = a.pixels().zip(b.pixels()).map(|(p, q)| (0..3).map(|k| u64::from(p.0[k].abs_diff(q.0[k]))).sum::<u64>()).sum();
                assert!(gap > u64::from(SIDE * SIDE), "{} and {} look alike", TEXTURES[i], TEXTURES[j]);
            }
        }
        let (once, again) = (tile("wood"), tile("wood"));
        assert_eq!(once, again, "seeded, not random");
        assert!(tile("velvet").is_none());
    }
}
