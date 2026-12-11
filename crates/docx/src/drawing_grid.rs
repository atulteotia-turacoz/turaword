//! The drawing grid's origin and display intervals (Grid and Guides), which the shared model does not hold:
//! `w:doNotUseMarginsForDrawingGridOrigin`, `w:drawingGridHorizontalOrigin`, `w:drawingGridVerticalOrigin`,
//! `w:displayHorizontalDrawingGridEvery` and `w:displayVerticalDrawingGridEvery` (ECMA-376 §17.15.1).
//!
//! The shared reader keeps the file's settings part as it was (under [`SETTINGS_ORIG`]) and its writer merges the
//! settings it owns into that part, keeping every other child. So these are read from the kept part, and written by
//! putting them into it before the shared writer merges: a document without a kept part gets a small one.

use std::sync::Arc;

use craft_xml::Local;
use wordcraft_doc::{MAX_GRID_EVERY, MAX_GRID_ORIGIN, Settings};

/// The passthrough key the shared reader keeps the original `word/settings.xml` under.
const SETTINGS_ORIG: &str = "wordcraft:settings.orig";
/// Largest kept settings part looked at, bytes.
const MAX_SETTINGS: usize = 4 << 20;

const USE_ORIGIN: &str = "doNotUseMarginsForDrawingGridOrigin";
const ORIGIN_X: &str = "drawingGridHorizontalOrigin";
const ORIGIN_Y: &str = "drawingGridVerticalOrigin";
const EVERY_X: &str = "displayHorizontalDrawingGridEvery";
const EVERY_Y: &str = "displayVerticalDrawingGridEvery";
const OURS: [&str; 5] = [EVERY_X, EVERY_Y, USE_ORIGIN, ORIGIN_X, ORIGIN_Y];

/// `w:settings` children that come after ours (CT_Settings' sequence): ours go before the first of them.
const AFTER: &[&str] = &[
    "w:doNotShadeFormData",
    "w:noPunctuationKerning",
    "w:characterSpacingControl",
    "w:printTwoOnOne",
    "w:strictFirstAndLastChars",
    "w:noLineBreaksAfter",
    "w:noLineBreaksBefore",
    "w:savePreviewPicture",
    "w:doNotValidateAgainstSchema",
    "w:saveInvalidXml",
    "w:ignoreMixedContent",
    "w:alwaysShowPlaceholderText",
    "w:doNotDemarcateInvalidXml",
    "w:saveXmlDataOnly",
    "w:useXSLTWhenSaving",
    "w:saveThroughXslt",
    "w:showXMLTags",
    "w:alwaysMergeEmptyNamespace",
    "w:updateFields",
    "w:hdrShapeDefaults",
    "w:footnotePr",
    "w:endnotePr",
    "w:compat",
    "w:docVars",
    "w:rsids",
    "m:mathPr",
    "w:attachedSchema",
    "w:themeFontLang",
    "w:clrSchemeMapping",
    "w:doNotIncludeSubdocsInStats",
    "w:doNotAutoCompressPictures",
    "w:forceUpgrade",
    "w:captions",
    "w:readModeInkLockDown",
    "w:smartTagType",
    "sl:schemaLibrary",
    "w:shapeDefaults",
    "w:doNotEmbedSmartTags",
    "w:decimalSymbol",
    "w:listSeparator",
];

/// A twips measure (`720`, or a universal measure such as `36pt` in Strict files), in points.
fn twips(v: &str) -> Option<f32> {
    let v = v.trim();
    let pt = match v.strip_suffix("pt") {
        Some(p) => p.trim().parse::<f32>().ok()?,
        None => v.parse::<f32>().ok()? / 20.0,
    };
    pt.is_finite().then(|| pt.clamp(0.0, MAX_GRID_ORIGIN))
}

/// An on/off element: on unless its `val` says otherwise.
fn on(el: &craft_xml::El) -> bool {
    !matches!(el.attr_local("val"), Some("0" | "false" | "off"))
}

/// The drawing grid's origin and intervals from the kept settings part into `settings`.
pub(crate) fn read(passthrough: &std::collections::BTreeMap<String, Arc<Vec<u8>>>, settings: &mut Settings) {
    let Some(bytes) = passthrough.get(SETTINGS_ORIG).filter(|b| b.len() <= MAX_SETTINGS) else { return };
    let Ok(root) = craft_xml::parse(bytes) else { return };
    let every = |name: &str| root.child(Local(name)).and_then(|e| e.attr_local("val")).and_then(|v| v.trim().parse::<u32>().ok());
    if let Some(n) = every(EVERY_X) {
        settings.grid_every[0] = n.min(MAX_GRID_EVERY);
    }
    if let Some(n) = every(EVERY_Y) {
        settings.grid_every[1] = n.min(MAX_GRID_EVERY);
    }
    if root.child(Local(USE_ORIGIN)).is_some_and(on) {
        let at = |name: &str| root.child(Local(name)).and_then(|e| e.attr_local("val")).and_then(twips).unwrap_or(0.0);
        settings.grid_origin = Some([at(ORIGIN_X), at(ORIGIN_Y)]);
    }
}

/// Our elements for `settings`, in CT_Settings order; empty for the defaults.
fn elements(settings: &Settings) -> String {
    let mut out = String::new();
    let [ex, ey] = settings.grid_every;
    if ex != 1 {
        out.push_str(&format!(r#"<w:{EVERY_X} w:val="{}"/>"#, ex.min(MAX_GRID_EVERY)));
    }
    if ey != 1 {
        out.push_str(&format!(r#"<w:{EVERY_Y} w:val="{}"/>"#, ey.min(MAX_GRID_EVERY)));
    }
    if let Some([x, y]) = settings.grid_origin {
        let tw = |pt: f32| (if pt.is_finite() { pt.clamp(0.0, MAX_GRID_ORIGIN) } else { 0.0 } * 20.0).round() as i64;
        out.push_str(&format!(r#"<w:{USE_ORIGIN}/><w:{ORIGIN_X} w:val="{}"/><w:{ORIGIN_Y} w:val="{}"/>"#, tw(x), tw(y)));
    }
    out
}

/// A top-level child of the settings root: its qualified name and byte range.
struct Child {
    name: String,
    start: usize,
    end: usize,
}

/// The end of the tag starting at `xml[0]` (`<`), past its `>`, skipping quoted attribute values.
fn tag_end(xml: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in xml.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), _) if c == q => quote = None,
            (None, '>') => return Some(i + 1),
            _ => {}
        }
    }
    None
}

/// The settings root's content range and its top-level children; `None` for anything unexpected (CDATA, a root
/// that isn't `w:settings`, unbalanced tags).
fn children(xml: &str) -> Option<(usize, usize, Vec<Child>)> {
    let open = xml.find("<w:settings")?;
    let open_end = open + tag_end(xml.get(open..)?)?;
    if xml.get(..open_end)?.ends_with("/>") {
        return None;
    }
    let close = xml.rfind("</w:settings>")?;
    let mut out = Vec::new();
    let (mut i, mut depth, mut cur) = (open_end, 0usize, None::<(String, usize)>);
    while i < close {
        let Some(lt) = xml.get(i..close)?.find('<') else { break };
        let at = i + lt;
        let tail = xml.get(at..close)?;
        if tail.starts_with("<!--") {
            i = at + tail.find("-->")? + 3;
            continue;
        }
        if tail.starts_with("<!") {
            return None;
        }
        if tail.starts_with("<?") {
            i = at + tail.find("?>")? + 2;
            continue;
        }
        let end = at + tag_end(tail)?;
        let tag = xml.get(at..end)?;
        if tag.starts_with("</") {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                let (name, start) = cur.take()?;
                out.push(Child { name, start, end });
            }
        } else {
            let name: String = tag.get(1..)?.chars().take_while(|c| !c.is_whitespace() && *c != '>' && *c != '/').collect();
            if tag.ends_with("/>") {
                if depth == 0 {
                    out.push(Child { name, start: at, end });
                }
            } else {
                if depth == 0 {
                    cur = Some((name, at));
                }
                depth += 1;
            }
        }
        i = end;
    }
    (depth == 0).then_some((open_end, close, out))
}

/// `orig` with our elements taken out and `ours` put in their place; `None` when the part can't be edited safely.
fn patch(orig: &str, ours: &str) -> Option<String> {
    let (_, close, kids) = children(orig)?;
    let is_ours = |name: &str| OURS.iter().any(|o| name.strip_prefix("w:") == Some(*o));
    let at =
        kids.iter().find(|k| AFTER.contains(&k.name.as_str()) || !(k.name.starts_with("w:") || k.name.starts_with("m:"))).map_or(close, |k| k.start);
    let mut out = String::with_capacity(orig.len() + ours.len());
    let mut from = 0;
    for k in kids.iter().filter(|k| is_ours(&k.name)) {
        if k.start >= at && from <= at {
            out.push_str(orig.get(from..at)?);
            out.push_str(ours);
            from = at;
        }
        out.push_str(orig.get(from..k.start)?);
        from = k.end;
    }
    if from <= at {
        out.push_str(orig.get(from..at)?);
        out.push_str(ours);
        from = at;
    }
    out.push_str(orig.get(from..)?);
    Some(out)
}

/// A minimal settings part holding only `ours`, for a document without a kept one.
fn minimal(ours: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">{ours}</w:settings>"#
    )
}

/// Put `settings`' drawing grid origin and intervals into the kept settings part of `passthrough`, which the shared
/// writer merges its own settings into.
pub(crate) fn write(passthrough: &mut std::collections::BTreeMap<String, Arc<Vec<u8>>>, settings: &Settings) {
    let ours = elements(settings);
    match passthrough.get(SETTINGS_ORIG) {
        Some(orig) => {
            let Some(text) = std::str::from_utf8(orig).ok().filter(|t| t.len() <= MAX_SETTINGS) else { return };
            if let Some(patched) = patch(text, &ours)
                && patched != text
            {
                passthrough.insert(SETTINGS_ORIG.into(), Arc::new(patched.into_bytes()));
            }
        }
        None if !ours.is_empty() => {
            passthrough.insert(SETTINGS_ORIG.into(), Arc::new(minimal(&ours).into_bytes()));
        }
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A custom origin and intervals survive a save and an open; the defaults add nothing to the file.
    #[test]
    fn grid_origin_and_intervals_round_trip_through_docx() {
        let mut doc = wordcraft_doc::Document::from_text("Grid");
        doc.settings.grid_origin = Some([36.0, 54.5]);
        doc.settings.grid_every = [0, 3];
        let back = crate::read(&crate::write(&doc).expect("write")).expect("read");
        assert_eq!(back.settings.grid_origin, doc.settings.grid_origin);
        assert_eq!(back.settings.grid_every, doc.settings.grid_every);

        let plain = crate::read(&crate::write(&wordcraft_doc::Document::from_text("Grid")).expect("write")).expect("read");
        assert_eq!(plain.settings.grid_origin, None);
        assert_eq!(plain.settings.grid_every, Settings::default().grid_every);

        // Back to the margins: a document opened with an origin saves without it.
        let mut again = back.clone();
        again.settings.grid_origin = None;
        let third = crate::read(&crate::write(&again).expect("write")).expect("read");
        assert_eq!(third.settings.grid_origin, None);
        assert_eq!(third.settings.grid_every, doc.settings.grid_every, "the intervals stay");
    }

    /// Patching keeps the part's other children and puts ours before the first child that follows them.
    #[test]
    fn patch_keeps_other_settings_in_order() {
        let orig = r#"<w:settings xmlns:w="x"><w:zoom w:percent="100"/><w:displayVerticalDrawingGridEvery w:val="2"/><w:compat><w:x/></w:compat><w:rsids/></w:settings>"#;
        let out = patch(orig, r#"<w:drawingGridHorizontalOrigin w:val="0"/>"#).unwrap();
        assert!(!out.contains("displayVerticalDrawingGridEvery"), "{out}");
        let (zoom, ours, compat) = (out.find("w:zoom").unwrap(), out.find("drawingGridHorizontalOrigin").unwrap(), out.find("w:compat").unwrap());
        assert!(zoom < ours && ours < compat, "{out}");
        assert!(out.contains("<w:rsids/>"));
        assert!(patch("<w:settings/>", "").is_none());
    }
}
