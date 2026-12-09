//! Insert › Media › Online Video (`insert.video`): a picture that stands for a web video and links to it.
//!
//! WordCraft has no web view, so the video is never played inside the document: the picture is a poster WordCraft
//! draws (a dark 16:9 frame, a play button and the video's title or the site's name), linked to the video's address,
//! and Ctrl/⌘+click opens it in the system browser. In a .docx the address is the picture's hyperlink
//! (`wp:docPr/a:hlinkClick`), the title its `wp:docPr/@title`, and the embed code with its size Word's web-video
//! properties (`wp15:webVideoPr`), so Word shows a video it can play. A plain address gets an embed code that
//! frames it; whether a site plays inside such a frame is the site's choice.

use super::{CmdError, CmdResult, Float, InlineObject, Rgb, Selection, Session, Value, delete_selection, json, p};
use wordcraft_doc::para::WebVideo;
use wordcraft_doc::props::{Align, CharProps, TextColor};

/// The longest video address taken, in bytes.
pub const MAX_VIDEO_URL: usize = 2048;
/// The longest embed code taken, in bytes.
const MAX_EMBED: usize = 16 * 1024;
/// The longest title taken, in characters; the poster shows fewer.
const MAX_TITLE: usize = 255;
/// The poster's size, points: 16:9.
const POSTER: (f32, f32) = (480.0, 270.0);
/// Pixels per point the poster is drawn at.
const POSTER_SCALE: f32 = 2.0;
/// The frame's colour, and the play button's.
const FRAME: Rgb = Rgb(0x1E, 0x1F, 0x24);
const BUTTON: Rgb = Rgb(0xF2, 0xF2, 0xF2);

/// What the command says about playing, in its result.
pub const PLAYS_IN_BROWSER: &str =
    "WordCraft can't play video inside the document: Ctrl+click (⌘+click on a Mac) the picture to watch it in your browser";

pub(super) fn video(s: &mut Session, v: &Value) -> CmdResult {
    let embed = p::str(v, "embed").map(str::trim).filter(|e| !e.is_empty());
    if embed.is_some_and(|e| e.len() > MAX_EMBED) {
        return Err(CmdError::Params(format!("`embed` is longer than {MAX_EMBED} bytes")));
    }
    let url = match (p::str(v, "url").map(str::trim).filter(|u| !u.is_empty()), embed) {
        (Some(url), _) => url.to_string(),
        (None, Some(embed)) => embed_source(embed).ok_or_else(|| CmdError::Params("the embed code has no src=\"http(s)://…\" address".into()))?,
        (None, None) => {
            s.push_ui_request(json!({"open": "insertVideo"}));
            return Ok(json!({"note": PLAYS_IN_BROWSER}));
        }
    };
    let url = video_url(&url).map_err(CmdError::Params)?;
    let host = host_of(&url).unwrap_or_default();
    let title: String = p::str(v, "title").map(str::trim).filter(|t| !t.is_empty()).unwrap_or(&host).chars().take(MAX_TITLE).collect();
    let poster = poster(&title).ok_or_else(|| CmdError::Failed("couldn't draw the video's picture".into()))?;

    let room = s.room_at(&s.sel.ordered().0);
    let w = p::f32(v, "width").unwrap_or(320.0).clamp(72.0, 1584.0).min(room.max(72.0));
    let h = w * POSTER.1 / POSTER.0;
    let media = s.doc.add_media(poster, "png");
    let mut float = Float::default();
    float.alt.title = title.clone();
    // Word's web-video properties: the embed code given, else one that frames the address, at the picture's size.
    let px = |pt: f32| (pt * 96.0 / 72.0).round() as u32;
    let embedded_html = match embed {
        Some(e) if embed_source(e).is_some() => e.to_string(),
        _ => frame_for(&url, px(w), px(h)),
    };
    float.web_video = Some(Box::new(WebVideo { embedded_html, w: px(w), h: px(h) }));
    let obj = InlineObject::Image {
        media: media.clone(),
        w,
        h,
        alt: wordcraft_doc::para::cap_alt(&format!("Online video: {title} ({url})")),
        float,
        crop: [0.0; 4],
        fx: Default::default(),
        ole: None,
    };
    let mut props = s.typing_props();
    props.link = Some(url.clone());
    let at = delete_selection(s)?;
    let end = s.doc.insert_object(&at, obj, &props)?;
    s.sel = Selection::caret(end);
    Ok(json!({
        "media": media,
        "width": w,
        "height": h,
        "url": url,
        "title": title,
        "plays": "browser",
        "note": PLAYS_IN_BROWSER,
        "missing": "WordCraft doesn't play the video inside the document; Word, which reads the saved embed code, does",
    }))
}

/// `url` as a video address: http or https, with a host, at most [`MAX_VIDEO_URL`] bytes, no spaces or control
/// characters. A `//host/…` address (as embed codes write it) is taken as https.
pub fn video_url(url: &str) -> Result<String, String> {
    let url = url.trim();
    let url = if url.starts_with("//") { format!("https:{url}") } else { url.to_string() };
    if url.len() > MAX_VIDEO_URL {
        return Err(format!("the video's address is longer than {MAX_VIDEO_URL} bytes"));
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("the video's address can't contain spaces or control characters".into());
    }
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return Err("the video's address must start with http:// or https://".into());
    }
    if host_of(&url).is_none_or(|h| h.is_empty()) {
        return Err("the video's address has no site name".into());
    }
    Ok(url)
}

/// An embed code that frames `url` at `w` × `h` pixels, the address escaped for the attribute.
pub fn frame_for(url: &str, w: u32, h: u32) -> String {
    let src = url.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;");
    format!(r#"<iframe width="{w}" height="{h}" src="{src}" frameborder="0" allowfullscreen></iframe>"#)
}

/// The site's name in `url`: what is between `://` and the path, without a user name, port or `www.`.
pub fn host_of(url: &str) -> Option<String> {
    let (_, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if host.starts_with('[') { host.split_inclusive(']').next().unwrap_or(host) } else { host.split(':').next().unwrap_or(host) };
    let host = host.strip_prefix("www.").unwrap_or(host);
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// The address an embed code (`<iframe … src="…">`) plays, if it names one: the first `src` attribute, quoted or
/// not, with `&amp;` read as `&`.
pub fn embed_source(embed: &str) -> Option<String> {
    let lower = embed.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find("src") {
        let at = from + i;
        from = at + 3;
        // A whole attribute name: not `data-src` or `srcdoc`.
        let before = lower[..at].chars().next_back();
        if before.is_some_and(|c| !c.is_whitespace()) {
            continue;
        }
        let rest = embed[at + 3..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else { continue };
        let rest = rest.trim_start();
        let value = match rest.chars().next() {
            Some(q @ ('"' | '\'')) => rest[1..].split(q).next().unwrap_or_default(),
            _ => rest.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or_default(),
        };
        let value = value.trim().replace("&amp;", "&");
        if !value.is_empty() {
            return Some(value);
        }
    }
    None
}

/// The poster: a dark 16:9 frame with a play button and `title` (drawn by WordCraft's own layout and renderer, so
/// any script shows), as PNG bytes.
fn poster(title: &str) -> Option<Vec<u8>> {
    // The title in a line or two under the button; a longer one is cut with an ellipsis.
    let shown: String = if title.chars().count() > 70 { format!("{}…", title.chars().take(69).collect::<String>()) } else { title.to_string() };
    let mut doc = wordcraft_doc::Document::new();
    let props = CharProps { size: Some(16.0), bold: Some(true), color: Some(TextColor::Rgb(Rgb::WHITE)), ..Default::default() };
    let mut para = wordcraft_doc::Paragraph::with_text(&shown, props.clone());
    para.mark = props;
    para.props.align = Some(Align::Center);
    para.props.space_before = Some(0.0);
    para.props.space_after = Some(0.0);
    doc.body = vec![wordcraft_doc::para_block(para)];
    let sect = &mut doc.last_section;
    (sect.page_w, sect.page_h) = POSTER;
    (sect.margin_top, sect.margin_bottom, sect.margin_left, sect.margin_right) = (POSTER.1 * 0.68, 4.0, 28.0, 28.0);
    (sect.header, sect.footer) = (0.0, 0.0);
    doc.settings.page_color = Some(FRAME);
    let laid = wordcraft_layout::layout(&doc, &mut wordcraft_layout::LayoutCache::new(), &wordcraft_layout::LayoutOptions::default());
    let page = laid.pages.first()?;
    let mut image = wordcraft_render::render_page(&doc, page, POSTER_SCALE, &wordcraft_render::RenderOptions::default());
    play_button(&mut image);
    let png = image.to_png();
    (!png.is_empty()).then_some(png)
}

/// Paints a round play button, light with a dark triangle, a little above the poster's centre.
fn play_button(image: &mut wordcraft_render::Rendered) {
    let (w, h) = (image.width as f32, image.height as f32);
    if image.pixels.len() != (image.width as usize) * (image.height as usize) * 4 {
        return;
    }
    let (cx, cy, r) = (w / 2.0, h * 0.4, h * 0.17);
    // The triangle, pointing right, its centre of mass on the circle's centre.
    let t = r * 0.5;
    let tri = [(cx - t * 0.7, cy - t), (cx - t * 0.7, cy + t), (cx + t * 1.1, cy)];
    let inside_tri = |x: f32, y: f32| {
        let edge = |(ax, ay): (f32, f32), (bx, by): (f32, f32)| (bx - ax) * (y - ay) - (by - ay) * (x - ax);
        let (d1, d2, d3) = (edge(tri[0], tri[1]), edge(tri[1], tri[2]), edge(tri[2], tri[0]));
        (d1 >= 0.0 && d2 >= 0.0 && d3 >= 0.0) || (d1 <= 0.0 && d2 <= 0.0 && d3 <= 0.0)
    };
    let (x0, x1) = ((cx - r - 1.0).max(0.0) as u32, ((cx + r + 1.0) as u32).min(image.width));
    let (y0, y1) = ((cy - r - 1.0).max(0.0) as u32, ((cy + r + 1.0) as u32).min(image.height));
    for y in y0..y1 {
        for x in x0..x1 {
            // Four samples a pixel, for smooth edges.
            let (mut button, mut glyph) = (0.0f32, 0.0f32);
            for (sx, sy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                let (px, py) = (x as f32 + sx, y as f32 + sy);
                if (px - cx).powi(2) + (py - cy).powi(2) <= r * r {
                    if inside_tri(px, py) {
                        glyph += 0.25;
                    } else {
                        button += 0.25;
                    }
                }
            }
            if button + glyph == 0.0 {
                continue;
            }
            let i = ((y * image.width + x) * 4) as usize;
            let Some(px) = image.pixels.get_mut(i..i + 4) else { continue };
            // The page under it is opaque, so its premultiplied pixels are plain colour.
            let rest = 1.0 - button - glyph;
            for (c, (b, g)) in [(BUTTON.0, FRAME.0), (BUTTON.1, FRAME.1), (BUTTON.2, FRAME.2)].into_iter().enumerate() {
                px[c] = (f32::from(px[c]) * rest + f32::from(b) * button + f32::from(g) * glyph).round().clamp(0.0, 255.0) as u8;
            }
            px[3] = 255;
        }
    }
}
