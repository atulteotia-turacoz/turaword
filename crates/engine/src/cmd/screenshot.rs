//! Insert › Screenshot: a picture of the screen, or of a part of it the person drags out (Screen Clipping). The window
//! takes the capture; this command puts it in, cropped to the part asked for, so a script can insert a capture it has.

use serde_json::{Value, json};

use super::insert::{base64_decode, base64_encode, picture};
use crate::{CmdError, CmdResult, CommandSpec, Session, p};

/// Largest capture taken, bytes (a few 8K monitors).
const MAX_BYTES: usize = 300 << 20;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("insert.screenshot", "Screenshot", "Insert › Illustrations", insert_screenshot).params(
            r#"{"data"?: base64 image (a screen capture), "crop"?: {"x": px, "y": px, "width": px, "height": px} (the part to keep, Screen Clipping), "width"?: pt}  (without `data` the window captures the screen and lets you drag out the part to keep)"#,
        ),
    ]
}

fn insert_screenshot(s: &mut Session, v: &Value) -> CmdResult {
    let Some(data) = p::str(v, "data") else {
        s.push_ui_request(json!({"open": "screenshot"}));
        return super::sel_result(s);
    };
    let bytes = base64_decode(data).ok_or_else(|| CmdError::Params("`data`: bad base64 data".into()))?;
    if bytes.len() > MAX_BYTES {
        return Err(CmdError::Failed("the capture is larger than 300 MB".into()));
    }
    let png = match v.get("crop").filter(|c| !c.is_null()) {
        None => bytes,
        Some(c) => {
            let img =
                wordcraft_geom::picture::decode_memory(&bytes).map_err(|_| CmdError::Failed("the capture isn't a picture WordCraft reads".into()))?;
            let n = |k: &str| p::u64(c, k).map(|x| x.min(u64::from(u32::MAX)) as u32).ok_or_else(|| CmdError::Params(format!("`crop.{k}`: pixels")));
            let (x, y, w, h) = (n("x")?, n("y")?, n("width")?, n("height")?);
            if w == 0 || h == 0 || x.saturating_add(w) > img.width() || y.saturating_add(h) > img.height() {
                return Err(CmdError::Params(format!("`crop`: a part inside the {} × {} capture", img.width(), img.height())));
            }
            let part = img.crop_imm(x, y, w, h);
            wordcraft_geom::picture::encode_format(&part, image::ImageFormat::Png).map_err(CmdError::Failed)?
        }
    };
    let mut params = json!({"data": base64_encode(&png), "alt": "Screenshot"});
    if let Some(w) = p::f32(v, "width") {
        params["width"] = json!(w);
    }
    picture(s, &params)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clipping keeps only the part dragged out, and a part past the capture's edge is refused.
    #[test]
    fn a_screen_clipping_inserts_only_its_part() {
        let screen = image::RgbaImage::from_fn(400, 300, |x, _| image::Rgba([if x < 200 { 255 } else { 0 }, 0, 0, 255]));
        let png = wordcraft_geom::picture::encode_format(&image::DynamicImage::ImageRgba8(screen), image::ImageFormat::Png).unwrap();
        let data = base64_encode(&png);
        let mut s = Session::new(wordcraft_doc::Document::new());
        s.run("insert.screenshot", &json!({"data": data, "crop": {"x": 10, "y": 20, "width": 100, "height": 50}})).unwrap();
        let kept: Vec<(u32, u32)> = s.doc.media.values().filter_map(|b| image::load_from_memory(b).ok()).map(|i| (i.width(), i.height())).collect();
        assert_eq!(kept, vec![(100, 50)], "the part dragged out, not the whole screen");
        assert!(s.run("insert.screenshot", &json!({"data": data, "crop": {"x": 350, "y": 0, "width": 100, "height": 10}})).is_err(), "past the edge");
    }
}
