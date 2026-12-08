//! Design › Page Color › Fill Effects: a page background of a gradient, a two-colour pattern, a texture or a picture.
//! The gradient, the pattern and the texture are drawn here as a small picture, stretched over the page or tiled, so
//! they save and print as the page's background picture (`w:background`'s fill) does.

mod textures;

pub use textures::TEXTURES;

use image::{ImageFormat, Rgba, RgbaImage};
use serde_json::{Value, json};
use wordcraft_doc::PagePicture;
use wordcraft_doc::props::Rgb;

use super::insert::{base64_decode, image_ext};
use super::sel_result;
use crate::{CmdError, CmdResult, CommandSpec, Session, p};

/// The gradient picture's side, pixels: stretched over the page, smooth enough at any zoom.
const GRADIENT_SIDE: u32 = 256;
/// A pattern tile's side, pixels (6 points at 96 ppi).
const TILE: u32 = 8;
/// Largest background picture taken, bytes.
const MAX_PICTURE_BYTES: usize = 50 << 20;

/// The gradient directions, as `direction` names them.
pub const DIRECTIONS: [&str; 5] = ["horizontal", "vertical", "diagonalUp", "diagonalDown", "fromCenter"];

/// The patterns, as `pattern` names them, each a function of a pixel in an 8×8 tile: true where the foreground is.
pub const PATTERNS: [(&str, fn(u32, u32) -> bool); 14] = [
    ("dots5", |x, y| x == 0 && y == 0),
    ("dots10", |x, y| (x == 0 && y == 0) || (x == 4 && y == 4)),
    ("dots25", |x, y| x % 2 == 0 && y % 2 == 0),
    ("dots50", |x, y| (x + y) % 2 == 0),
    ("dots75", |x, y| !(x % 2 == 0 && y % 2 == 0)),
    ("horizontal", |_, y| y % 4 == 0),
    ("vertical", |x, _| x % 4 == 0),
    ("diagonalDown", |x, y| (x + 8 - y) % 4 == 0),
    ("diagonalUp", |x, y| (x + y) % 4 == 0),
    ("grid", |x, y| x % 4 == 0 || y % 4 == 0),
    ("diagonalGrid", |x, y| (x + y) % 4 == 0 || (x + 8 - y) % 4 == 0),
    ("checker", |x, y| (x / 2 + y / 2) % 2 == 0),
    ("largeChecker", |x, y| (x / 4 + y / 4) % 2 == 0),
    ("brick", |x, y| y % 4 == 0 || (x % 8 == if y < 4 { 0 } else { 4 })),
];

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("design.pageFill", "Fill Effects", "Design › Page Background › Page Color", page_fill).params(
            r#"{"gradient": {"from": "RRGGBB", "to": "RRGGBB", "direction"?: "horizontal|vertical|diagonalUp|diagonalDown|fromCenter"}} | {"pattern": {"name": "dots5|dots10|dots25|dots50|dots75|horizontal|vertical|diagonalDown|diagonalUp|grid|diagonalGrid|checker|largeChecker|brick", "fore"?: "RRGGBB", "back"?: "RRGGBB"}} | {"texture": {"name": "paper|canvas|denim|wood|marble|granite|sand|cork"}} | {"picture": base64 | "path": string, "tile"?: bool} | {"remove": true}  (the page background behind the text, on every page; a page colour stays under it)"#,
        ),
    ]
}

fn page_fill(s: &mut Session, v: &Value) -> CmdResult {
    let (bytes, ext, fill_type, title) = if p::bool(v, "remove") == Some(true) {
        s.doc.settings.page_picture = None;
        return sel_result(s);
    } else if let Some(g) = v.get("gradient") {
        let from = color(g, "from")?.ok_or_else(|| CmdError::Params("`gradient.from`: \"RRGGBB\"".into()))?;
        let to = color(g, "to")?.ok_or_else(|| CmdError::Params("`gradient.to`: \"RRGGBB\"".into()))?;
        let direction = p::str(g, "direction").unwrap_or("vertical");
        if !DIRECTIONS.contains(&direction) {
            return Err(CmdError::Params(format!("`gradient.direction`: one of {}", DIRECTIONS.join(", "))));
        }
        (png(&gradient(from, to, direction))?, "png", "frame", format!("gradient {direction}"))
    } else if let Some(pat) = v.get("pattern") {
        let name = p::str(pat, "name").unwrap_or("");
        let Some((_, on)) = PATTERNS.iter().find(|(n, _)| *n == name) else {
            let names: Vec<&str> = PATTERNS.iter().map(|(n, _)| *n).collect();
            return Err(CmdError::Params(format!("`pattern.name`: one of {}", names.join(", "))));
        };
        let fore = color(pat, "fore")?.unwrap_or(Rgb(0, 0, 0));
        let back = color(pat, "back")?.unwrap_or(Rgb(0xFF, 0xFF, 0xFF));
        let tile = RgbaImage::from_fn(TILE, TILE, |x, y| px(if on(x, y) { fore } else { back }));
        (png(&tile)?, "png", "tile", format!("pattern {name}"))
    } else if let Some(t) = v.get("texture") {
        let name = p::str(t, "name").unwrap_or("");
        let tile = textures::tile(name).ok_or_else(|| CmdError::Params(format!("`texture.name`: one of {}", TEXTURES.join(", "))))?;
        (png(&tile)?, "png", "tile", format!("texture {name}"))
    } else if let Some(bytes) = picture_bytes(v)? {
        if bytes.len() > MAX_PICTURE_BYTES {
            return Err(CmdError::Failed("the picture is larger than 50 MB".into()));
        }
        if wordcraft_geom::picture::background_size(&bytes).is_none() {
            return Err(CmdError::Failed("not a picture WordCraft can show as a page background (PNG, JPEG, GIF, WebP, BMP, TIFF)".into()));
        }
        let ext = image_ext(&bytes);
        let fill_type = if p::bool(v, "tile") == Some(true) { "tile" } else { "frame" };
        (bytes, ext, fill_type, String::new())
    } else {
        return Err(CmdError::Params("give `gradient`, `pattern`, `texture`, `picture` or `path`, or `remove`".into()));
    };
    let media = s.doc.add_media(bytes, ext);
    s.doc.settings.page_picture = Some(PagePicture { media, fill_type: fill_type.into(), title });
    Ok(json!({"fill": fill_type}))
}

fn picture_bytes(v: &Value) -> Result<Option<Vec<u8>>, CmdError> {
    if let Some(d) = p::str(v, "picture") {
        return base64_decode(d).map(Some).ok_or_else(|| CmdError::Params("`picture`: bad base64 data".into()));
    }
    match p::str(v, "path") {
        Some(path) => crate::io::read_file(path).map(Some).map_err(CmdError::Failed),
        None => Ok(None),
    }
}

fn color(v: &Value, key: &str) -> Result<Option<Rgb>, CmdError> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(_) => p::str(v, key).and_then(Rgb::parse).map(Some).ok_or_else(|| CmdError::Params(format!("`{key}`: \"RRGGBB\""))),
    }
}

fn px(c: Rgb) -> Rgba<u8> {
    Rgba([c.0, c.1, c.2, 255])
}

/// A two-colour gradient, `from` at the start of `direction` and `to` at its end (`fromCenter`: `from` in the middle).
fn gradient(from: Rgb, to: Rgb, direction: &str) -> RgbaImage {
    let n = (GRADIENT_SIDE - 1) as f32;
    RgbaImage::from_fn(GRADIENT_SIDE, GRADIENT_SIDE, |x, y| {
        let (x, y) = (x as f32 / n, y as f32 / n);
        let t = match direction {
            "horizontal" => x,
            "diagonalDown" => (x + y) / 2.0,
            "diagonalUp" => (x + 1.0 - y) / 2.0,
            "fromCenter" => (((x - 0.5).powi(2) + (y - 0.5).powi(2)).sqrt() / std::f32::consts::FRAC_1_SQRT_2).min(1.0),
            _ => y,
        };
        let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round().clamp(0.0, 255.0) as u8;
        Rgba([mix(from.0, to.0), mix(from.1, to.1), mix(from.2, to.2), 255])
    })
}

fn png(img: &RgbaImage) -> Result<Vec<u8>, CmdError> {
    wordcraft_geom::picture::encode_format(&image::DynamicImage::ImageRgba8(img.clone()), ImageFormat::Png).map_err(CmdError::Failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn background(s: &Session) -> Option<(String, image::RgbaImage)> {
        let pic = s.doc.settings.page_picture.as_ref()?;
        let bytes = s.doc.media.get(&pic.media)?;
        Some((pic.fill_type.clone(), image::load_from_memory(bytes).ok()?.to_rgba8()))
    }

    /// A gradient runs from one colour to the other across the page; a pattern tiles its two colours; Remove takes the
    /// background away and undo brings it back.
    #[test]
    fn fill_effects_set_the_page_background() {
        let mut s = Session::new(wordcraft_doc::Document::from_text("Hello"));
        s.run("design.pageFill", &json!({"gradient": {"from": "000000", "to": "FFFFFF", "direction": "horizontal"}})).unwrap();
        let (fill, img) = background(&s).unwrap();
        assert_eq!(fill, "frame", "a gradient is stretched over the page");
        let (left, right) = (img.get_pixel(0, 100).0[0], img.get_pixel(img.width() - 1, 100).0[0]);
        assert!(left < right, "dark on the left, light on the right");
        assert_eq!(img.get_pixel(0, 0), img.get_pixel(0, img.height() - 1), "horizontal: the same down a column");

        s.run("design.pageFill", &json!({"pattern": {"name": "dots50", "fore": "FF0000", "back": "0000FF"}})).unwrap();
        let (fill, img) = background(&s).unwrap();
        assert_eq!(fill, "tile");
        let colours: std::collections::HashSet<[u8; 4]> = img.pixels().map(|p| p.0).collect();
        assert_eq!(colours.len(), 2, "the pattern's two colours");

        s.run("design.pageFill", &json!({"texture": {"name": "cork"}})).unwrap();
        let (fill, img) = background(&s).unwrap();
        assert_eq!(fill, "tile", "a texture repeats over the page");
        assert!(img.width() > TILE, "a texture tile is larger than a pattern's");
        assert!(s.run("design.pageFill", &json!({"texture": {"name": "velvet"}})).is_err());

        s.run("design.pageFill", &json!({"remove": true})).unwrap();
        assert!(s.doc.settings.page_picture.is_none());
        s.run("edit.undo", &json!({})).unwrap();
        assert!(s.doc.settings.page_picture.is_some());
        assert!(s.run("design.pageFill", &json!({"pattern": {"name": "nonsense"}})).is_err());
        assert!(s.run("design.pageFill", &json!({"picture": "bm90IGEgcGljdHVyZQ=="})).is_err(), "not a picture");
    }
}
