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

/// What the store keeps: the feed, and whether the document's first section is the envelope
/// ([`wordcraft_doc::SectionProps::envelope`]), which `w:sectPr` has no element for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Stored {
    pub feed: Option<EnvelopeFeed>,
    pub first_section: bool,
}

/// Serialize the store; `None` when there is nothing to keep.
pub(crate) fn write(stored: Stored) -> Result<Option<Vec<u8>>, DocxError> {
    if stored == Stored::default() {
        return Ok(None);
    }
    let feed = match &stored.feed {
        Some(feed) => format!("<feed>{}</feed>", craft_xml::esc(&serde_json::to_string(feed).map_err(|e| DocxError::Xml(e.to_string()))?)),
        None => String::new(),
    };
    let section = if stored.first_section { "<envelopeSection>first</envelopeSection>" } else { "" };
    Ok(Some(format!(r#"<?xml version="1.0" encoding="UTF-8"?><{ROOT} xmlns="{NS}" kind="{KIND}">{feed}{section}</{ROOT}>"#).into_bytes()))
}

/// Read the store from a custom XML part's bytes, if it is ours.
pub(crate) fn read_from_bytes(bytes: &[u8]) -> Option<Stored> {
    let root = craft_xml::parse(bytes).ok()?;
    if root.local() != ROOT || root.attr("kind") != Some(KIND) {
        return None;
    }
    let feed = root.child_text("feed").and_then(|f| serde_json::from_str(f.as_ref()).ok());
    let first_section = root.child_text("envelopeSection").is_some_and(|t| t.trim() == "first");
    Some(Stored { feed, first_section })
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

    /// The envelope section's mark survives a DOCX write and read, with or without a feed; a plain section stays plain.
    #[test]
    fn envelope_section_mark_round_trips_through_docx() {
        for feed in [None, Some(wordcraft_doc::EnvelopeFeed { method: FeedMethod::VerticalRight, face_down: false, clockwise: false })] {
            let mut doc = wordcraft_doc::Document::from_text("Envelope");
            doc.last_section.envelope = true;
            doc.settings.envelope_feed = feed;
            let back = crate::read(&crate::write(&doc).expect("write")).expect("read");
            assert!(back.last_section.envelope, "{feed:?}");
            assert_eq!(back.settings.envelope_feed, feed);
        }
        let plain = crate::read(&crate::write(&wordcraft_doc::Document::from_text("Letter")).expect("write")).expect("read");
        assert!(!plain.last_section.envelope);
    }
}
