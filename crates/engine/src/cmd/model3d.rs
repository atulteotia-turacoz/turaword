//! Insert › 3D Models: a 3-D model file (STL, text or binary, or OBJ) read here and drawn by our own small renderer as
//! a shaded picture from the angle asked for, put in at the caret like a picture. The document keeps the picture, not
//! the model: turning it again means inserting it again.

use image::{ImageFormat, Rgba, RgbaImage};
use serde_json::{Value, json};
use wordcraft_doc::props::Rgb;

use super::insert::{base64_decode, base64_encode, picture};
use crate::{CmdError, CmdResult, CommandSpec, Session, p};

/// Largest model file taken, bytes.
const MAX_BYTES: usize = 100 << 20;
/// Most triangles drawn: a model past it is refused rather than drawn slowly.
pub const MAX_TRIANGLES: usize = 2_000_000;
/// The picture's size, pixels (shown at 96 ppi, so 300 × 225 points before the width asked for).
const W: u32 = 400;
const H: u32 = 300;
/// Room around the model in the picture, pixels.
const PAD: f32 = 12.0;
/// The model files taken, by extension.
pub const EXTENSIONS: [&str; 2] = ["stl", "obj"];

type V3 = [f32; 3];

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("insert.model3d", "3D Models", "Insert › Illustrations", insert_model).params(
            r#"{"path"?: string, "data"?: base64, "format"?: "stl|obj" (from the path's extension or the data), "yaw"?: degrees (turn left or right, default 30), "pitch"?: degrees (tip toward you, default 20), "color"?: "RRGGBB", "width"?: pt}  (the model is drawn as a picture from that angle; the document keeps the picture)"#,
        ),
    ]
}

fn insert_model(s: &mut Session, v: &Value) -> CmdResult {
    let (bytes, ext) = if let Some(d) = p::str(v, "data") {
        (base64_decode(d).ok_or_else(|| CmdError::Params("`data`: bad base64 data".into()))?, None)
    } else if let Some(path) = p::str(v, "path") {
        let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
        (crate::io::read_file(path).map_err(CmdError::Failed)?, ext)
    } else {
        s.push_ui_request(json!({"open": "insertModel3d"}));
        return super::sel_result(s);
    };
    if bytes.len() > MAX_BYTES {
        return Err(CmdError::Failed("the model file is larger than 100 MB".into()));
    }
    let format = p::str(v, "format").map(str::to_ascii_lowercase).or(ext);
    let tris = parse(&bytes, format.as_deref())?;
    let deg = |k: &str, d: f32| p::f32(v, k).filter(|x| x.is_finite()).unwrap_or(d);
    let color = match p::str(v, "color") {
        Some(c) => Rgb::parse(c).ok_or_else(|| CmdError::Params("`color`: \"RRGGBB\"".into()))?,
        None => Rgb(0x6F, 0x9F, 0xD8),
    };
    let img = render(&tris, deg("yaw", 30.0), deg("pitch", 20.0), color);
    let png = wordcraft_geom::picture::encode_format(&image::DynamicImage::ImageRgba8(img), ImageFormat::Png).map_err(CmdError::Failed)?;
    let mut params = json!({"data": base64_encode(&png), "alt": "3D model"});
    if let Some(w) = p::f32(v, "width") {
        params["width"] = json!(w);
    }
    let mut out = picture(s, &params)?;
    out["triangles"] = json!(tris.len());
    Ok(out)
}

/// The model's triangles. `format` names it; without one, binary STL is told by its size and the rest by their words.
pub fn parse(bytes: &[u8], format: Option<&str>) -> Result<Vec<[V3; 3]>, CmdError> {
    let tris = match format {
        Some("obj") => parse_obj(bytes)?,
        Some("stl") => parse_stl(bytes)?,
        Some(other) => return Err(CmdError::Failed(format!("`.{other}` models aren't supported; use STL or OBJ"))),
        None if looks_like_obj(bytes) => parse_obj(bytes)?,
        None => parse_stl(bytes)?,
    };
    if tris.is_empty() {
        return Err(CmdError::Failed("the model has no triangles to draw".into()));
    }
    Ok(tris)
}

fn looks_like_obj(bytes: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]);
    !head.trim_start().starts_with("solid") && head.lines().any(|l| l.starts_with("v ") || l.starts_with("f "))
}

fn too_many() -> CmdError {
    CmdError::Failed(format!("the model has more than {MAX_TRIANGLES} triangles"))
}

fn finite(v: V3) -> bool {
    v.iter().all(|x| x.is_finite())
}

/// STL: binary (an 80-byte header, a count, then 50 bytes a triangle) when the size says so, else text (`facet` …
/// `vertex x y z` × 3 … `endfacet`).
fn parse_stl(bytes: &[u8]) -> Result<Vec<[V3; 3]>, CmdError> {
    if bytes.len() >= 84 {
        let n = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as usize;
        if n.checked_mul(50).and_then(|b| b.checked_add(84)) == Some(bytes.len()) {
            if n > MAX_TRIANGLES {
                return Err(too_many());
            }
            let f = |at: usize| f32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
            let mut out = Vec::with_capacity(n);
            for t in 0..n {
                let base = 84 + t * 50 + 12;
                let v = |k: usize| [f(base + k * 12), f(base + k * 12 + 4), f(base + k * 12 + 8)];
                let tri = [v(0), v(1), v(2)];
                if tri.iter().all(|v| finite(*v)) {
                    out.push(tri);
                }
            }
            return Ok(out);
        }
    }
    let text = std::str::from_utf8(bytes).map_err(|_| CmdError::Failed("not an STL file".into()))?;
    if !text.trim_start().starts_with("solid") {
        return Err(CmdError::Failed("not an STL file".into()));
    }
    let mut out = Vec::new();
    let mut corners: Vec<V3> = Vec::with_capacity(3);
    for line in text.lines() {
        let mut words = line.split_whitespace();
        match words.next() {
            Some("vertex") => {
                let n: Vec<f32> = words.take(3).filter_map(|w| w.parse().ok()).collect();
                if let [x, y, z] = n[..] {
                    corners.push([x, y, z]);
                }
            }
            Some("endfacet") => {
                if let [a, b, c] = corners[..]
                    && finite(a)
                    && finite(b)
                    && finite(c)
                {
                    if out.len() >= MAX_TRIANGLES {
                        return Err(too_many());
                    }
                    out.push([a, b, c]);
                }
                corners.clear();
            }
            _ => {}
        }
    }
    Ok(out)
}

/// OBJ: `v x y z` corners and `f a b c …` faces (1-based, negative from the end, `a/t/n` forms), fanned into triangles.
fn parse_obj(bytes: &[u8]) -> Result<Vec<[V3; 3]>, CmdError> {
    let text = String::from_utf8_lossy(bytes);
    let mut verts: Vec<V3> = Vec::new();
    let mut out = Vec::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        match words.next() {
            Some("v") => {
                let n: Vec<f32> = words.take(3).filter_map(|w| w.parse().ok()).collect();
                if let [x, y, z] = n[..] {
                    if verts.len() >= MAX_TRIANGLES * 3 {
                        return Err(too_many());
                    }
                    verts.push([x, y, z]);
                }
            }
            Some("f") => {
                let idx: Vec<usize> = words
                    .filter_map(|w| w.split('/').next()?.parse::<i64>().ok())
                    .filter_map(|i| match i {
                        i if i > 0 => Some(i as usize - 1),
                        i if i < 0 => verts.len().checked_sub(i.unsigned_abs() as usize),
                        _ => None,
                    })
                    .collect();
                for k in 1..idx.len().saturating_sub(1) {
                    let (Some(a), Some(b), Some(c)) = (verts.get(idx[0]), verts.get(idx[k]), verts.get(idx[k + 1])) else { continue };
                    if out.len() >= MAX_TRIANGLES {
                        return Err(too_many());
                    }
                    if finite(*a) && finite(*b) && finite(*c) {
                        out.push([*a, *b, *c]);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// The model turned by `yaw` about the up axis and tipped by `pitch`, seen from the front (orthographic), filling the
/// picture; each triangle flat-shaded by a light from the upper left front, nearer ones drawn over farther ones. The
/// background is transparent.
pub fn render(tris: &[[V3; 3]], yaw: f32, pitch: f32, color: Rgb) -> RgbaImage {
    let (sy, cy) = yaw.to_radians().sin_cos();
    let (sp, cp) = pitch.to_radians().sin_cos();
    // Model files often have Z up; turn it to the picture's Y up when the model is taller in Z than in Y.
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for v in tris.iter().flatten() {
        for k in 0..3 {
            lo[k] = lo[k].min(v[k]);
            hi[k] = hi[k].max(v[k]);
        }
    }
    let z_up = hi[2] - lo[2] > hi[1] - lo[1];
    let centre = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0];
    let view = |v: V3| -> V3 {
        let c = sub(v, centre);
        let (x, y, z) = if z_up { (c[0], c[2], -c[1]) } else { (c[0], c[1], c[2]) };
        // Yaw about Y, then pitch about X.
        let (x, z) = (x * cy + z * sy, -x * sy + z * cy);
        let (y, z) = (y * cp - z * sp, y * sp + z * cp);
        [x, y, z]
    };
    let turned: Vec<[V3; 3]> = tris.iter().map(|t| [view(t[0]), view(t[1]), view(t[2])]).collect();
    let (mut lx, mut hx, mut ly, mut hy) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
    for v in turned.iter().flatten() {
        (lx, hx, ly, hy) = (lx.min(v[0]), hx.max(v[0]), ly.min(v[1]), hy.max(v[1]));
    }
    let span = (hx - lx).max(hy - ly).max(1e-6);
    let scale = ((W as f32 - 2.0 * PAD) / (hx - lx).max(1e-6)).min((H as f32 - 2.0 * PAD) / (hy - ly).max(1e-6)).min(1e6 / span);
    let (mx, my) = ((lx + hx) / 2.0, (ly + hy) / 2.0);
    let to_px = |v: V3| -> V3 { [W as f32 / 2.0 + (v[0] - mx) * scale, H as f32 / 2.0 - (v[1] - my) * scale, v[2]] };
    let light = {
        let l: V3 = [-0.4, 0.6, 0.7];
        let n = (l[0] * l[0] + l[1] * l[1] + l[2] * l[2]).sqrt();
        [l[0] / n, l[1] / n, l[2] / n]
    };
    let mut img = RgbaImage::from_pixel(W, H, Rgba([0, 0, 0, 0]));
    let mut depth = vec![f32::MIN; (W * H) as usize];
    for t in &turned {
        let n = cross(sub(t[1], t[0]), sub(t[2], t[0]));
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if !(len.is_finite() && len > 0.0) {
            continue;
        }
        // Either winding: the face toward the viewer is lit.
        let n = if n[2] < 0.0 { [-n[0] / len, -n[1] / len, -n[2] / len] } else { [n[0] / len, n[1] / len, n[2] / len] };
        let lit = 0.35 + 0.65 * (n[0] * light[0] + n[1] * light[1] + n[2] * light[2]).max(0.0);
        let shade = |c: u8| (f32::from(c) * lit).round().clamp(0.0, 255.0) as u8;
        let px = Rgba([shade(color.0), shade(color.1), shade(color.2), 255]);
        let [a, b, c] = [to_px(t[0]), to_px(t[1]), to_px(t[2])];
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area.abs() < 1e-9 {
            continue;
        }
        let x0 = a[0].min(b[0]).min(c[0]).floor().max(0.0) as u32;
        let x1 = (a[0].max(b[0]).max(c[0]).ceil() as i64).clamp(0, i64::from(W) - 1) as u32;
        let y0 = a[1].min(b[1]).min(c[1]).floor().max(0.0) as u32;
        let y1 = (a[1].max(b[1]).max(c[1]).ceil() as i64).clamp(0, i64::from(H) - 1) as u32;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let w0 = ((b[0] - fx) * (c[1] - fy) - (b[1] - fy) * (c[0] - fx)) / area;
                let w1 = ((c[0] - fx) * (a[1] - fy) - (c[1] - fy) * (a[0] - fx)) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                let z = w0 * a[2] + w1 * b[2] + w2 * c[2];
                let at = (y * W + x) as usize;
                if z > depth[at] {
                    depth[at] = z;
                    img.put_pixel(x, y, px);
                }
            }
        }
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unit cube as text STL, twelve triangles.
    fn cube_stl() -> String {
        let v = |i: usize| [(i & 1) as f32, ((i >> 1) & 1) as f32, ((i >> 2) & 1) as f32];
        let faces = [[0, 1, 3, 2], [4, 6, 7, 5], [0, 4, 5, 1], [2, 3, 7, 6], [0, 2, 6, 4], [1, 5, 7, 3]];
        let mut s = String::from("solid cube\n");
        for f in faces {
            for t in [[f[0], f[1], f[2]], [f[0], f[2], f[3]]] {
                s.push_str("facet normal 0 0 0\nouter loop\n");
                for i in t {
                    let p = v(i);
                    s.push_str(&format!("vertex {} {} {}\n", p[0], p[1], p[2]));
                }
                s.push_str("endloop\nendfacet\n");
            }
        }
        s + "endsolid cube\n"
    }

    /// The cube's twelve triangles, written as binary STL.
    fn binary(tris: &[[V3; 3]]) -> Vec<u8> {
        let mut b = vec![0u8; 80];
        b.extend((tris.len() as u32).to_le_bytes());
        for t in tris {
            b.extend([0u8; 12]);
            for v in t {
                for x in v {
                    b.extend(x.to_le_bytes());
                }
            }
            b.extend([0u8; 2]);
        }
        b
    }

    /// Text and binary STL and OBJ give the same cube; the drawing has its shaded faces in more than one shade and
    /// leaves the corners clear; the inserted picture is in the document.
    #[test]
    fn a_model_is_read_and_drawn_as_a_shaded_picture() {
        let text = parse(cube_stl().as_bytes(), None).unwrap();
        assert_eq!(text.len(), 12);
        assert_eq!(parse(&binary(&text), Some("stl")).unwrap(), text);
        let obj = "v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1 2 3 4\nf -4 -2 -1\n";
        assert_eq!(parse(obj.as_bytes(), None).unwrap().len(), 3, "a quad fans into two, plus one by negative indices");

        let img = render(&text, 30.0, 20.0, Rgb(0x80, 0x80, 0xFF));
        let shades: std::collections::HashSet<[u8; 4]> = img.pixels().filter(|p| p.0[3] == 255).map(|p| p.0).collect();
        assert!(shades.len() >= 2, "turned, more than one face shows, each lit differently");
        assert_eq!(img.get_pixel(0, 0).0[3], 0, "the background is clear");

        let mut s = Session::new(wordcraft_doc::Document::new());
        let data = base64_encode(cube_stl().as_bytes());
        s.run("insert.model3d", &json!({"data": data})).unwrap();
        assert_eq!(s.run("arrange.selectionPane", &json!({})).unwrap().as_array().map(Vec::len), Some(1));
        assert!(s.run("insert.model3d", &json!({"data": base64_encode(b"hello")})).is_err(), "not a model");
        assert!(s.run("insert.model3d", &json!({"data": data, "format": "fbx"})).is_err(), "a format we don't read");
    }
}
