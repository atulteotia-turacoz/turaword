//! A picture that stands for an online video ([MS-ODRAWXML] §2.19, Word's `wp15:webVideoPr` in the extension list
//! of the drawing's `wp:docPr`), and a drawing's own name (`wp:docPr/@name`, ECMA-376 Part 1 §20.4.2.5): both are
//! written and read back. Original synthetic documents; the 2×2 picture is generated in code.
use craft_wordmodel::para::{Float, WebVideo};
use craft_wordmodel::{CharProps, Document, InlineObject, Pos};
use std::io::Read;
use std::sync::Arc;

fn png() -> Vec<u8> {
    let mut out = Vec::new();
    image::RgbaImage::from_pixel(2, 2, image::Rgba([20, 20, 30, 255]))
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

const EMBED: &str = r#"<iframe width="560" height="315" src="https://video.example/embed/abc?x=1&y=2" allowfullscreen></iframe>"#;

/// A document with one picture, `float` its placement, linked to `link`.
fn doc_with(float: Float, link: Option<&str>) -> Document {
    let mut doc = Document::new();
    doc.media.insert("poster.png".into(), Arc::new(png()));
    let picture = InlineObject::Image {
        media: "poster.png".into(),
        w: 160.0,
        h: 90.0,
        alt: "Online video".into(),
        float,
        crop: [0.0; 4],
        ole: None,
        fx: Default::default(),
    };
    let props = CharProps { link: link.map(str::to_string), ..Default::default() };
    doc.insert_object(&Pos::body(0, 0), picture, &props).unwrap();
    doc
}

fn first_float(doc: &Document) -> Float {
    let p = doc.body[0].as_para().unwrap();
    p.objects.iter().find_map(|o| o.frame().map(|(_, _, f)| f.clone())).expect("a drawing")
}

#[test]
fn an_online_video_is_written_in_the_drawings_properties_and_read_back() {
    let mut float = Float::default();
    float.alt.title = "A talk".into();
    float.web_video = Some(Box::new(WebVideo { embedded_html: EMBED.into(), w: 560, h: 315 }));
    let doc = doc_with(float, Some("https://video.example/watch?v=abc"));
    let bytes = craft_docx::write(&doc).unwrap();
    let xml = part(&bytes, "word/document.xml");

    // Inside the drawing's own properties, after its link.
    let (docpr, end) = (xml.find("<wp:docPr ").unwrap(), xml.find("</wp:docPr>").expect("docPr has children"));
    let video = xml.find("<wp15:webVideoPr ").expect("the video is written");
    let click = xml.find("<a:hlinkClick ").expect("the link is written");
    assert!(docpr < click && click < video && video < end, "{xml}");
    assert!(xml[video..end].contains("embeddedHtml=\"&lt;iframe"), "the embed code is escaped: {xml}");

    let back = craft_docx::read(&bytes).unwrap();
    let f = first_float(&back);
    assert_eq!(f.web_video.as_deref(), Some(&WebVideo { embedded_html: EMBED.into(), w: 560, h: 315 }));
    assert_eq!(f.alt.title, "A talk");
    let p = back.body[0].as_para().unwrap();
    assert_eq!(p.props_of_char(p.object_offsets()[0]).link.as_deref(), Some("https://video.example/watch?v=abc"));
}

#[test]
fn a_picture_without_a_video_writes_no_video_and_a_huge_embed_code_is_capped() {
    let xml = part(&craft_docx::write(&doc_with(Float::default(), None)).unwrap(), "word/document.xml");
    assert!(!xml.contains("webVideoPr"), "{xml}");

    let float =
        Float { web_video: Some(Box::new(WebVideo { embedded_html: "é".repeat(WebVideo::MAX_HTML), w: u32::MAX, h: 1 })), ..Default::default() };
    let back = craft_docx::read(&craft_docx::write(&doc_with(float, None)).unwrap()).unwrap();
    let v = first_float(&back).web_video.expect("the video is kept");
    assert!(v.embedded_html.len() <= WebVideo::MAX_HTML && !v.embedded_html.is_empty());
    assert!(v.w <= WebVideo::MAX_PIXELS && v.h == 1);
}

#[test]
fn a_drawings_own_name_round_trips_and_a_made_up_one_reads_as_none() {
    let float = Float { name: "Company logo".into(), ..Default::default() };
    let bytes = craft_docx::write(&doc_with(float, None)).unwrap();
    let xml = part(&bytes, "word/document.xml");
    assert!(xml.contains(r#"name="Company logo""#), "{xml}");
    assert_eq!(first_float(&craft_docx::read(&bytes).unwrap()).name, "Company logo");

    // Without a name of its own the writer makes one up from the kind and id, and reading it gives none back.
    let bytes = craft_docx::write(&doc_with(Float::default(), None)).unwrap();
    assert!(part(&bytes, "word/document.xml").contains("name=\"Picture "));
    assert_eq!(first_float(&craft_docx::read(&bytes).unwrap()).name, "");
}
