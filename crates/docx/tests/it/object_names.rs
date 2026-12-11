//! The names the Selection Pane lists objects by ([`wordcraft_doc::para::Float::name`]), kept in each drawing's
//! `wp:docPr/@name` (ECMA-376 Part 1, §20.4.2.5): the shared reader and writer carry them now.
use std::sync::Arc;
use wordcraft_doc::para::{Float, InlineObject, ShapeKind, Wrap};
use wordcraft_doc::{Block, Document};

fn shape(name: &str) -> InlineObject {
    InlineObject::Shape {
        kind: ShapeKind::Rectangle,
        w: 40.0,
        h: 30.0,
        fill: None,
        stroke: None,
        stroke_width: 1.0,
        float: Float { wrap: Wrap::InFrontOfText, name: name.to_string(), ..Default::default() },
        story: None,
        freeform: None,
        effects: Default::default(),
        extra: Default::default(),
    }
}

fn doc_with(objects: Vec<InlineObject>) -> Document {
    let mut doc = Document::from_text("Objects");
    if let Some(Block::Para(p)) = doc.body.first_mut().map(Arc::make_mut) {
        for o in objects {
            p.insert_object(0, o, &Default::default()).expect("insert");
        }
    }
    doc
}

fn names(doc: &Document) -> Vec<String> {
    let mut out = Vec::new();
    doc.objects_in_reading_order(&mut |o| out.extend(o.frame().map(|(_, _, f)| f.name.clone())));
    out
}

/// A renamed object keeps its name through a save and an open, in .docx and Word XML; one never renamed comes back
/// without one.
#[test]
fn object_names_round_trip_through_docx() {
    let doc = doc_with(vec![shape("Logo"), shape(""), shape("Arrow to the left")]);
    let before = names(&doc);
    assert!(before.iter().any(String::is_empty) && before.iter().any(|n| !n.is_empty()));
    let back = wordcraft_docx::read(&wordcraft_docx::write(&doc).expect("write")).expect("read");
    assert_eq!(names(&back), before);
    let mut alts = Vec::new();
    back.objects_in_reading_order(&mut |o| alts.push(o.alt_text().to_string()));
    assert!(alts.iter().all(String::is_empty), "a name is not put in the description: {alts:?}");
    let flat = wordcraft_docx::read_xml(&wordcraft_docx::write_flat(&doc).expect("write")).expect("read");
    assert_eq!(names(&flat), before);
}

/// A named object in a header keeps its name too.
#[test]
fn header_object_names_round_trip_through_docx() {
    let mut doc = Document::from_text("Body");
    let mut header = doc_with(vec![shape("Watermark")]).body;
    header.truncate(1);
    let id = 7;
    doc.parts.insert(id, wordcraft_doc::Part { kind: wordcraft_doc::PartKind::Header, blocks: header, ..Default::default() });
    doc.last_section.headers.default = Some(id);
    let back = wordcraft_docx::read(&wordcraft_docx::write(&doc).expect("write")).expect("read");
    let got: Vec<String> = back
        .parts
        .values()
        .filter(|p| p.kind == wordcraft_doc::PartKind::Header)
        .flat_map(|p| p.blocks.iter())
        .flat_map(|b| match &**b {
            Block::Para(p) => p.objects.iter().filter_map(|o| o.frame().map(|(_, _, f)| f.name.clone())).collect(),
            _ => Vec::new(),
        })
        .collect();
    assert_eq!(got, vec!["Watermark".to_string()]);
}

/// Markup in a name is written as text, not markup, and comes back as typed; the description is left as it was.
#[test]
fn object_names_with_markup_characters_round_trip_safely() {
    let tricky = r#"a <b> & "c" 'd'"#;
    let mut o = shape(tricky);
    o.set_alt_text("A described shape");
    let doc = doc_with(vec![o]);
    let back = wordcraft_docx::read(&wordcraft_docx::write(&doc).expect("write")).expect("read");
    assert_eq!(names(&back), vec![tricky.to_string()]);
    let mut alts = Vec::new();
    back.objects_in_reading_order(&mut |o| alts.push(o.alt_text().to_string()));
    assert_eq!(alts, vec!["A described shape".to_string()]);
}
