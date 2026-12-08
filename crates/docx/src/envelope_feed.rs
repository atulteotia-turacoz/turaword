//! Envelope Options › Printing Options (how envelopes go into the printer) in a DOCX custom XML part.
//!
//! Word keeps the feed with the printer, not in the document, so a `.docx` has no element for it; WordCraft keeps it
//! in its own namespaced store, as it does the Fit One Page budget ([`crate::fit`]), so it can never be mistaken for a
//! user's data.

use craft_docx::DocxError;
use wordcraft_doc::EnvelopeFeed;

/// The part this crate writes and reads back.
pub(crate) const PART: &str = "customxml/wordcraftenvelope.xml";
const ROOT: &str = "wordcraftEnvelope";
const NS: &str = "urn:wordcraft:envelope";
/// Marker attribute the parser keeps (namespace declarations are stripped from `El`).
const KIND: &str = "wordcraft-envelope-v1";

/// Serialize `feed` as the custom XML store.
pub(crate) fn write(feed: &EnvelopeFeed) -> Result<Vec<u8>, DocxError> {
    let json = serde_json::to_string(feed).map_err(|e| DocxError::Xml(e.to_string()))?;
    Ok(format!(r#"<?xml version="1.0" encoding="UTF-8"?><{ROOT} xmlns="{NS}" kind="{KIND}"><feed>{}</feed></{ROOT}>"#, craft_xml::esc(&json))
        .into_bytes())
}

/// Read the feed from a custom XML part's bytes, if it is ours.
pub(crate) fn read_from_bytes(bytes: &[u8]) -> Option<EnvelopeFeed> {
    let root = craft_xml::parse(bytes).ok()?;
    if root.local() != ROOT || root.attr("kind") != Some(KIND) {
        return None;
    }
    serde_json::from_str(root.child_text("feed")?.as_ref()).ok()
}

#[cfg(test)]
mod tests {
    use wordcraft_doc::FeedMethod;

    /// A feed survives a real DOCX write and read; a document without one saves none.
    #[test]
    fn envelope_feed_round_trips_through_docx() {
        let mut doc = wordcraft_doc::Document::from_text("Envelope");
        doc.settings.envelope_feed = Some(wordcraft_doc::EnvelopeFeed { method: FeedMethod::VerticalCenter, face_down: true, clockwise: true });
        let back = crate::read(&crate::write(&doc).expect("write")).expect("read");
        assert_eq!(back.settings.envelope_feed, doc.settings.envelope_feed);
        assert!(!back.passthrough.keys().any(|k| k.eq_ignore_ascii_case(super::PART)), "the store is read, not kept as a part");
        let plain = crate::read(&crate::write(&wordcraft_doc::Document::from_text("Letter")).expect("write")).expect("read");
        assert_eq!(plain.settings.envelope_feed, None);
    }
}
