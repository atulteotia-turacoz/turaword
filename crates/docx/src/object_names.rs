//! The names the Selection Pane lists objects by ([`wordcraft_doc::para::Float::name`]), kept in each drawing's
//! `wp:docPr/@name` (ECMA-376 Part 1, §20.4.2.5 `CT_NonVisualDrawingProps`). The shared reader and writer have no
//! place for them: the reader leaves the attribute unread and the writer makes up a name of its own. So:
//!
//! - **Writing**: each named object's description goes to the shared writer with a marker in front of it that
//!   carries the object's number. The writer puts the description on the object's `wp:docPr` (and on any picture or
//!   VML fallback it writes for the same object), so the marker finds that exact element wherever and however often
//!   the object is written. Afterwards every marker is taken out again, and each `wp:docPr` that had one gets its
//!   object's name.
//! - **Reading**: the names are read from the parts in document order and matched to the objects the reader made,
//!   story by story, only when the two lists line up (same count, and the same drawing id where a shape keeps one).
//!   Otherwise the objects keep the names made from their kind and place.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use craft_docx::DocxError;
use craft_xml::{El, Local};
use wordcraft_doc::para::{InlineObject, MAX_OBJECT_NAME};
use wordcraft_doc::{Block, Blocks, Document};

/// Opens a marker (a private-use character: no file text holds it, see [`clean`]).
const OPEN: char = '\u{E000}';
/// Closes a marker.
const CLOSE: char = '\u{E001}';
/// Most markers written: a hostile document can't make the patching quadratic without bound.
const MAX_MARKS: usize = 100_000;
/// Largest part looked at when reading, bytes.
const MAX_PART: u64 = 256 << 20;
/// Deepest element nesting walked.
const MAX_DEPTH: usize = 256;
/// Prefixes of the names the shared writer makes up (`Picture 3`): read back, they mean "no name of its own".
const MADE_UP: &[&str] = &["Picture", "Shape", "Chart", "Diagram", "Ink", "Group", "Canvas"];

/// A name as kept: trimmed, without control characters, at most [`MAX_OBJECT_NAME`] characters (as
/// `arrange.renameObject` keeps it).
fn clean(name: &str) -> String {
    name.trim().chars().filter(|c| !c.is_control() && *c != OPEN && *c != CLOSE).take(MAX_OBJECT_NAME).collect()
}

/// The marker for object `n`.
fn marker(n: usize) -> String {
    format!("{OPEN}{n}{CLOSE}")
}

/// A drawing's description, to put a marker in front of (not [`InlineObject::set_alt_text`]: its cap could cut the
/// description's end).
fn descr_mut(o: &mut InlineObject) -> Option<&mut String> {
    match o {
        InlineObject::Image { alt, .. } | InlineObject::Graphic { alt, .. } => Some(alt),
        InlineObject::Shape { float, .. } | InlineObject::Group { float, .. } => Some(&mut float.alt.text),
        _ => None,
    }
}

fn named(o: &InlineObject) -> bool {
    o.frame().is_some_and(|(_, _, f)| !f.name.is_empty())
}

/// Every paragraph of `b` (table cells too), in document order.
fn each_para_mut(b: &mut Block, depth: usize, f: &mut dyn FnMut(&mut wordcraft_doc::Paragraph)) {
    match b {
        Block::Para(p) => f(p),
        Block::Table(t) if depth < MAX_DEPTH => {
            for cell in t.rows.iter_mut().flat_map(|r| r.cells.iter_mut()) {
                for cb in cell.blocks.iter_mut() {
                    each_para_mut(Arc::make_mut(cb), depth + 1, f);
                }
            }
        }
        Block::Table(_) => {}
    }
}

fn each_para<'a>(b: &'a Block, depth: usize, f: &mut dyn FnMut(&'a wordcraft_doc::Paragraph)) {
    match b {
        Block::Para(p) => f(p),
        Block::Table(t) if depth < MAX_DEPTH => {
            for cell in t.rows.iter().flat_map(|r| r.cells.iter()) {
                for cb in &cell.blocks {
                    each_para(cb, depth + 1, f);
                }
            }
        }
        Block::Table(_) => {}
    }
}

fn holds(b: &Block, wants: &dyn Fn(&InlineObject) -> bool) -> bool {
    let mut any = false;
    each_para(b, 0, &mut |p| any |= p.objects.iter().any(wants));
    any
}

/// Change the objects `wants` picks in `blocks`, copying only the blocks that hold one.
fn objects_mut(blocks: &mut Blocks, wants: &dyn Fn(&InlineObject) -> bool, f: &mut dyn FnMut(&mut InlineObject)) {
    for b in blocks.iter_mut().filter(|b| holds(b, wants)) {
        each_para_mut(Arc::make_mut(b), 0, &mut |p| p.objects.iter_mut().filter(|o| wants(o)).for_each(&mut *f));
    }
}

/// `doc` with a marker in front of each named object's description, and the names in marker order; `None` when no
/// object has a name (nothing to do).
pub(crate) fn mark(doc: &Document) -> Option<(Document, Vec<String>)> {
    let any = std::iter::once(&doc.body).chain(doc.parts.values().map(|p| &p.blocks)).flatten().any(|b| holds(b, &named));
    if !any {
        return None;
    }
    let mut doc = doc.clone();
    let mut names = Vec::new();
    let mut put = |o: &mut InlineObject| {
        if names.len() >= MAX_MARKS {
            return;
        }
        let name = o.frame().map(|(_, _, f)| clean(&f.name)).unwrap_or_default();
        if let (false, Some(d)) = (name.is_empty(), descr_mut(o)) {
            d.insert_str(0, &marker(names.len()));
            names.push(name);
        }
    };
    objects_mut(&mut doc.body, &named, &mut put);
    for part in doc.parts.values_mut() {
        objects_mut(&mut part.blocks, &named, &mut put);
    }
    Some((doc, names))
}

/// The marker starting at `s[0]`: its number and length in bytes.
fn read_marker(s: &str) -> Option<(usize, usize)> {
    let rest = s.strip_prefix(OPEN)?;
    let digits = rest.find(CLOSE)?;
    let n = rest.get(..digits).filter(|d| !d.is_empty() && d.len() <= 9 && d.bytes().all(|b| b.is_ascii_digit()))?.parse().ok()?;
    Some((n, OPEN.len_utf8() + digits + CLOSE.len_utf8()))
}

/// The start tag around byte `at` of `xml`: its byte range, if `at` is inside one.
fn tag_around(xml: &str, at: usize) -> Option<(usize, usize)> {
    let before = xml.get(..at)?;
    let lt = before.rfind('<')?;
    // Written attribute values have `<` and `>` escaped, so the nearest of either tells.
    if before.get(lt..)?.contains('>') {
        return None;
    }
    let gt = at + xml.get(at..)?.find('>')?;
    Some((lt, gt + 1))
}

/// The value range of attribute `name` (unprefixed) in start tag `tag`, relative to the tag.
fn attr_value(tag: &str, name: &str) -> Option<(usize, usize)> {
    let mut from = 0;
    while let Some(i) = tag.get(from..)?.find(name) {
        let at = from + i;
        from = at + name.len();
        let lead = tag.get(..at)?.chars().next_back();
        if !lead.is_some_and(char::is_whitespace) {
            continue;
        }
        let tail = tag.get(at + name.len()..)?.trim_start();
        let Some(tail) = tail.strip_prefix('=') else { continue };
        let tail = tail.trim_start();
        let quote = tail.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let start = tag.len() - tail.len() + 1;
        let end = start + tag.get(start..)?.find(quote)?;
        return Some((start, end));
    }
    None
}

/// A tag's local name (`wp:docPr` → `docPr`).
fn tag_local(tag: &str) -> &str {
    let name = tag.get(1..).unwrap_or("").split(|c: char| c.is_whitespace() || c == '/' || c == '>').next().unwrap_or("");
    name.rsplit(':').next().unwrap_or(name)
}

/// `xml` with every marker taken out and each `docPr` that had one named; `None` when it has none.
pub(crate) fn patch_xml(xml: &str, names: &[String]) -> Option<String> {
    if !xml.contains(OPEN) {
        return None;
    }
    // (range, replacement), in order and not overlapping: a marker, or a name's value.
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut named_tags = BTreeSet::new();
    let mut from = 0;
    while let Some(i) = xml.get(from..).and_then(|s| s.find(OPEN)) {
        let at = from + i;
        let Some((n, len)) = xml.get(at..).and_then(read_marker) else {
            from = at + OPEN.len_utf8();
            continue;
        };
        from = at + len;
        edits.push((at, at + len, String::new()));
        if let (Some(name), Some((lt, gt))) = (names.get(n), tag_around(xml, at))
            && let Some(tag) = xml.get(lt..gt)
            && tag_local(tag) == "docPr"
            && named_tags.insert(lt)
            && let Some((vs, ve)) = attr_value(tag, "name")
        {
            edits.push((lt + vs, lt + ve, craft_xml::esc_attr(name)));
        }
    }
    edits.sort_by_key(|e| e.0);
    let mut out = String::with_capacity(xml.len());
    let mut at = 0;
    for (s, e, with) in edits {
        if s < at {
            continue;
        }
        out.push_str(xml.get(at..s)?);
        out.push_str(&with);
        at = e;
    }
    out.push_str(xml.get(at..)?);
    Some(out)
}

/// A written package with every marker taken out and the names put in (see [`patch_xml`]).
pub(crate) fn patch_package(bytes: Vec<u8>, names: &[String]) -> Result<Vec<u8>, DocxError> {
    let err = |e: craft_zip::Error| DocxError::Xml(format!("object names: {e}"));
    let mut ar = craft_zip::Archive::open(&bytes, craft_zip::Limits { max_entries: 1 << 20, max_total_bytes: u64::MAX }).map_err(err)?;
    let mut out = craft_zip::Writer::new();
    for i in 0..ar.len() {
        let Some(name) = ar.entry_name(i).map_err(err)? else { continue };
        if ar.entry_is_dir(i).map_err(err)? == Some(true) {
            out.add_directory(&name).map_err(err)?;
            continue;
        }
        let Some(data) = ar.read_index(i, u64::MAX).map_err(err)? else { continue };
        let stored = ar.is_stored(&name) == Some(true);
        let data = match std::str::from_utf8(&data).ok().filter(|_| name.ends_with(".xml")).and_then(|x| patch_xml(x, names)) {
            Some(x) => x.into_bytes(),
            None => data,
        };
        out.add(&name, &data, if stored { craft_zip::Compression::Stored } else { craft_zip::Compression::Deflated }).map_err(err)?;
    }
    out.finish().map_err(err)
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

/// A drawing as a part has it, in document order: its `wp:docPr` id and name; `None` for VML (no `docPr`).
type Slot = Option<(Option<u32>, String)>;

/// The `mc:AlternateContent` branch the shared reader reads (a Choice it understands, else the Fallback).
fn branch(ac: &El) -> Option<&El> {
    const KNOWN: &[&str] = &["wps", "wpg", "wpc", "wpi", "w14", "w15", "wp14", "a14", "w16se", "w16cid", "w16", "w16cex", "w16sdtdh", "v", "m"];
    let ok = |c: &El| c.attr_local("Requires").unwrap_or("").split_whitespace().all(|r| KNOWN.contains(&r));
    ac.children(Local("Choice")).find(|c| ok(c)).or_else(|| ac.child(Local("Fallback"))).or_else(|| ac.child(Local("Choice")))
}

/// The drawings under `e`, in document order, nested ones (in text boxes) after their own.
fn slots(e: &El, depth: usize, out: &mut Vec<Slot>) {
    if depth > MAX_DEPTH {
        return;
    }
    for k in e.elements() {
        match k.local() {
            "AlternateContent" => {
                if let Some(b) = branch(k) {
                    slots(b, depth + 1, out);
                }
                continue;
            }
            "drawing" => {
                let frame = k.elements().find(|f| matches!(f.local(), "inline" | "anchor"));
                let pr = frame.and_then(|f| f.child(Local("docPr")));
                let id = pr.and_then(|p| p.attr_local("id")).and_then(|v| v.trim().parse().ok());
                out.push(Some((id, pr.and_then(|p| p.attr_local("name")).unwrap_or_default().to_string())));
            }
            "pict" | "object" | "contentPart" => out.push(None),
            _ => {}
        }
        slots(k, depth + 1, out);
    }
}

/// Where a story's drawings are: the body or a part.
type Story = Option<u32>;

/// The drawings of `blocks` (story `story`) in document order, each with its story, its index there and the drawing
/// id a shape keeps; a text box's drawings follow the box's.
fn model_slots(doc: &Document, story: Story, blocks: &Blocks, seen: &mut BTreeSet<u32>, out: &mut Vec<(Story, usize, u32)>) {
    let mut n = 0usize;
    for b in blocks {
        let mut paras = Vec::new();
        each_para(b, 0, &mut |p| paras.push(p));
        for p in paras {
            for o in p.objects.iter().filter(|o| o.frame().is_some()) {
                let id = match o {
                    InlineObject::Shape { extra, .. } => extra.id,
                    _ => 0,
                };
                out.push((story, n, id));
                n += 1;
                for id in o.text_boxes() {
                    if let Some(part) = doc.parts.get(&id)
                        && seen.len() < 10_000
                        && seen.insert(id)
                    {
                        model_slots(doc, Some(id), &part.blocks, seen, out);
                    }
                }
            }
        }
    }
}

/// Whether `name` is what the shared writer makes up for an object with `docPr` id `id` (or ink's name).
fn made_up(name: &str, id: Option<u32>, ink: bool) -> bool {
    if ink && name.starts_with("Ink ") {
        return true;
    }
    let Some(id) = id else { return false };
    MADE_UP.iter().any(|p| name.strip_prefix(p).and_then(|r| r.strip_prefix(' ')) == Some(id.to_string().as_str()))
}

/// Match a part's drawings (`root`) to the objects of `blocks` and its text boxes; names go into `out` by story and
/// index. Nothing when the lists don't line up.
fn match_story(doc: &Document, story: Story, blocks: &Blocks, root: &El, out: &mut BTreeMap<Story, BTreeMap<usize, (Option<u32>, String)>>) {
    let mut xs = Vec::new();
    slots(root, 0, &mut xs);
    let mut ms = Vec::new();
    model_slots(doc, story, blocks, &mut BTreeSet::new(), &mut ms);
    if xs.len() != ms.len() {
        return;
    }
    // A shape keeps its drawing id: one that differs means the lists don't line up.
    let lined_up = xs.iter().zip(&ms).all(|(x, (_, _, id))| *id == 0 || x.as_ref().is_none_or(|(xid, _)| xid.is_none_or(|x| x == *id)));
    if !lined_up {
        return;
    }
    for (x, (s, i, _)) in xs.into_iter().zip(ms) {
        if let Some((id, name)) = x {
            let name = clean(&name);
            if !name.is_empty() {
                out.entry(s).or_default().insert(i, (id, name));
            }
        }
    }
}

/// Put the matched names on the objects of `blocks`.
fn assign(blocks: &mut Blocks, names: &BTreeMap<usize, (Option<u32>, String)>) {
    let mut n = 0usize;
    for b in blocks.iter_mut() {
        let mut count = 0usize;
        each_para(b, 0, &mut |p| count += p.objects.iter().filter(|o| o.frame().is_some()).count());
        if names.range(n..n + count).next().is_none() {
            n += count;
            continue;
        }
        each_para_mut(Arc::make_mut(b), 0, &mut |p| {
            for o in p.objects.iter_mut().filter(|o| o.frame().is_some()) {
                if let Some((id, name)) = names.get(&n)
                    && !made_up(name, *id, o.ink().is_some())
                    && let Some(f) = o.float_mut()
                {
                    f.name = name.clone();
                }
                n += 1;
            }
        });
    }
}

/// Where a package's parts are: a zip, or a Flat OPC file's `pkg:part`s.
enum Source<'a> {
    Zip(craft_zip::Archive<'a>),
    Flat(BTreeMap<String, &'a El>),
}

impl Source<'_> {
    /// Part `name` (no leading `/`), parsed.
    fn part(&mut self, name: &str) -> Option<El> {
        match self {
            Source::Zip(ar) => {
                let bytes = ar.read(name, MAX_PART).ok()??;
                craft_xml::parse(&bytes).ok()
            }
            Source::Flat(parts) => {
                let part = parts.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| *v)?;
                part.child(Local("xmlData"))?.elements().next().cloned()
            }
        }
    }
}

/// `target` of a relationship of part `from`, as a part name.
fn resolve(from: &str, target: &str) -> String {
    if let Some(abs) = target.strip_prefix('/') {
        return abs.to_string();
    }
    let mut parts: Vec<&str> = from.rsplit_once('/').map(|(d, _)| d.split('/').collect()).unwrap_or_default();
    for seg in target.split('/') {
        match seg {
            ".." => {
                parts.pop();
            }
            "." | "" => {}
            s => parts.push(s),
        }
    }
    parts.join("/")
}

/// The relationships of part `name` (id → target part).
fn rels(src: &mut Source, name: &str) -> BTreeMap<String, String> {
    let (dir, file) = name.rsplit_once('/').unwrap_or(("", name));
    let rels = if dir.is_empty() { format!("_rels/{file}.rels") } else { format!("{dir}/_rels/{file}.rels") };
    let Some(root) = src.part(&rels) else { return BTreeMap::new() };
    root.children(Local("Relationship"))
        .filter(|r| r.attr_local("TargetMode") != Some("External"))
        .filter_map(|r| Some((r.attr_local("Id")?.to_string(), resolve(name, r.attr_local("Target")?))))
        .collect()
}

/// The `w:sectPr`s under `e` in document order (not the old ones of a tracked change).
fn sect_prs<'a>(e: &'a El, depth: usize, out: &mut Vec<&'a El>) {
    if depth > MAX_DEPTH {
        return;
    }
    for k in e.elements() {
        match k.local() {
            "sectPr" => out.push(k),
            "sectPrChange" | "drawing" | "pict" | "object" | "txbxContent" => {}
            "AlternateContent" => {
                if let Some(b) = branch(k) {
                    sect_prs(b, depth + 1, out);
                }
            }
            _ => sect_prs(k, depth + 1, out),
        }
    }
}

fn read_from(src: &mut Source, doc: &mut Document) {
    let main = src
        .part("_rels/.rels")
        .and_then(|r| {
            r.children(Local("Relationship"))
                .find(|r| r.attr_local("Type").is_some_and(|t| t.ends_with("/officeDocument")))
                .and_then(|r| r.attr_local("Target").map(|t| resolve("", t)))
        })
        .unwrap_or_else(|| "word/document.xml".to_string());
    let Some(root) = src.part(&main) else { return };
    let Some(body) = root.child(Local("body")) else { return };
    let mut found = BTreeMap::new();
    match_story(doc, None, &doc.body, body, &mut found);
    // Headers and footers: each section's references, matched to the model's sections in order.
    let mut xml_sects = Vec::new();
    sect_prs(body, 0, &mut xml_sects);
    let mut model_sects: Vec<&wordcraft_doc::SectionProps> = Vec::new();
    for b in &doc.body {
        if let Block::Para(p) = &**b
            && let Some(s) = p.section.as_deref()
        {
            model_sects.push(s);
        }
    }
    model_sects.push(&doc.last_section);
    if xml_sects.len() == model_sects.len() {
        let rels = rels(src, &main);
        let mut done = BTreeSet::new();
        for (x, m) in xml_sects.iter().zip(&model_sects) {
            for r in x.elements().filter(|r| matches!(r.local(), "headerReference" | "footerReference")) {
                let set = if r.local() == "headerReference" { &m.headers } else { &m.footers };
                let id = match r.attr_local("type").unwrap_or("default") {
                    "first" => set.first,
                    "even" => set.even,
                    _ => set.default,
                };
                let (Some(id), Some(target)) = (id, r.attr_local("id").and_then(|rid| rels.get(rid))) else { continue };
                let Some(part) = doc.parts.get(&id) else { continue };
                if !done.insert(id) {
                    continue;
                }
                if let Some(hf) = src.part(target) {
                    match_story(doc, Some(id), &part.blocks, &hf, &mut found);
                }
            }
        }
    }
    for (story, names) in found {
        match story {
            None => assign(&mut doc.body, &names),
            Some(id) => {
                if let Some(p) = doc.parts.get_mut(&id) {
                    assign(&mut p.blocks, &names);
                }
            }
        }
    }
}

/// Read the objects' names from package `bytes` (a plain, unencrypted zip) into `doc`, as read from it.
pub(crate) fn read_package(bytes: &[u8], doc: &mut Document) {
    if let Ok(ar) = craft_zip::Archive::open(bytes, craft_zip::Limits { max_entries: 1 << 16, max_total_bytes: 1 << 31 }) {
        read_from(&mut Source::Zip(ar), doc);
    }
}

/// Read the objects' names from a Flat OPC file (`pkg:package`) into `doc`; other XML files are left alone.
pub(crate) fn read_flat(bytes: &[u8], doc: &mut Document) {
    let Ok(root) = craft_xml::parse(bytes) else { return };
    if root.local() != "package" {
        return;
    }
    let parts =
        root.children(Local("part")).filter_map(|p| Some((p.attr_local("name")?.trim_start_matches('/').to_string(), p))).collect::<BTreeMap<_, _>>();
    read_from(&mut Source::Flat(parts), doc);
}

#[cfg(test)]
mod tests {
    use wordcraft_doc::para::{Float, Wrap};

    use super::*;

    fn shape(name: &str) -> InlineObject {
        InlineObject::Shape {
            kind: wordcraft_doc::para::ShapeKind::Rectangle,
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

    /// A renamed object keeps its name through a save and an open; one never renamed comes back without one.
    #[test]
    fn object_names_round_trip_through_docx() {
        let doc = doc_with(vec![shape("Logo"), shape(""), shape("Arrow to the left")]);
        let before = names(&doc);
        assert!(before.iter().any(String::is_empty) && before.iter().any(|n| !n.is_empty()));
        let bytes = crate::write(&doc).expect("write");
        let back = crate::read(&bytes).expect("read");
        assert_eq!(names(&back), before);
        let mut alts = Vec::new();
        back.objects_in_reading_order(&mut |o| alts.push(o.alt_text().to_string()));
        assert!(alts.iter().all(|a| !a.contains(OPEN)), "no marker is left in a description: {alts:?}");
        let flat = crate::read_xml(&crate::write_flat(&doc).expect("write")).expect("read");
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
        let back = crate::read(&crate::write(&doc).expect("write")).expect("read");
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
        let back = crate::read(&crate::write(&doc).expect("write")).expect("read");
        assert_eq!(names(&back), vec![tricky.to_string()]);
        let mut alts = Vec::new();
        back.objects_in_reading_order(&mut |o| alts.push(o.alt_text().to_string()));
        assert_eq!(alts, vec!["A described shape".to_string()]);
    }

    /// Patching takes every marker out, also those outside a `docPr`, and names only the `docPr`.
    #[test]
    fn patch_names_only_doc_pr_and_strips_every_marker() {
        let xml = format!(
            r#"<r xmlns:wp="urn:wp" xmlns:v="urn:v"><wp:docPr id="1" name="Shape 1" descr="{m}x"/><v:shape alt="{m}x"/><t>{m}</t></r>"#,
            m = marker(0)
        );
        let out = patch_xml(&xml, &["N&<".to_string()]).expect("patched");
        assert!(!out.contains(OPEN));
        assert!(out.contains(r#"name="N&amp;&lt;""#), "{out}");
        assert!(craft_xml::parse(out.as_bytes()).is_ok());
    }
}
