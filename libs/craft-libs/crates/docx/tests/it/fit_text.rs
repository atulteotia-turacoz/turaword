//! Fit Text (`w:fitText`, ISO/IEC 29500-1 §17.3.2.14): a run's fitted width and region id are read and saved again,
//! in the place CT_RPr's sequence gives them. Fixtures are hand-written from the spec.

use std::io::{Read, Write};

use craft_wordmodel::props::FitText;

fn docx(body: &str) -> Vec<u8> {
    let root = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
    let doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}</w:body></w:document>"#
    );
    let mut zw = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, xml) in [("_rels/.rels", root.to_string()), ("word/document.xml", doc)] {
        zw.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        zw.write_all(xml.as_bytes()).unwrap();
    }
    zw.finish().unwrap().into_inner()
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

/// The Fit Text of the run holding `text` in the first paragraph.
fn fit_of(d: &craft_wordmodel::Document, text: &str) -> Option<FitText> {
    let p = d.body.iter().find_map(|b| b.as_para()).unwrap();
    let at = p.text.find(text).unwrap();
    p.props_of_char(at).fit_text
}

#[test]
fn fit_text_survives_a_save_before_the_vertical_alignment() {
    // One inch, with a region id, and a superscript beside it so the order can be checked.
    let body = r#"<w:p><w:r><w:rPr><w:fitText w:val="1440" w:id="7"/><w:vertAlign w:val="superscript"/></w:rPr><w:t>名前</w:t></w:r><w:r><w:t>plain</w:t></w:r></w:p><w:sectPr/>"#;
    let doc = craft_docx::read(&docx(body)).unwrap();
    let fit = fit_of(&doc, "名前").expect("the run is fitted");
    let plain = fit_of(&doc, "plain");
    assert!(plain.is_none(), "the run beside it is not fitted");
    // An inch is wider than the two characters at the default size, and narrower than a page.
    assert!(fit.width > 20.0 && fit.width < 612.0, "{fit:?}");
    assert_eq!(fit.id, Some(7));

    let saved = craft_docx::write(&doc).unwrap();
    let xml = part(&saved, "word/document.xml");
    let fit_at = xml.find("<w:fitText").expect("Fit Text is written");
    let vert_at = xml.find("<w:vertAlign").expect("the superscript is written");
    assert!(fit_at < vert_at, "w:fitText comes before w:vertAlign in CT_RPr: {xml}");
    let back = craft_docx::read(&saved).unwrap();
    assert_eq!(fit_of(&back, "名前"), Some(fit), "the width and id read back as saved");
}

#[test]
fn a_fit_text_without_a_width_is_dropped_and_a_huge_one_is_capped() {
    let body = r#"<w:p><w:r><w:rPr><w:fitText w:val="0"/></w:rPr><w:t>zero</w:t></w:r><w:r><w:rPr><w:fitText w:val="-500"/></w:rPr><w:t>neg</w:t></w:r><w:r><w:rPr><w:fitText w:val="99999999"/></w:rPr><w:t>huge</w:t></w:r></w:p><w:sectPr/>"#;
    let doc = craft_docx::read(&docx(body)).unwrap();
    assert_eq!(fit_of(&doc, "zero"), None);
    assert_eq!(fit_of(&doc, "neg"), None);
    let huge = fit_of(&doc, "huge").expect("a huge width is kept, capped");
    assert!(huge.width <= FitText::MAX_WIDTH && huge.width > 0.0, "{huge:?}");
}
