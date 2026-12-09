//! Add-in commands: the installed add-ins and the store (Insert › Get Add-ins, My Add-ins), and the features other
//! people's add-ins do for WordCraft: Translate (Review › Language), Online Pictures (Insert › Illustrations) and
//! checking with a proofing add-in (Review › Proofing). The work is the add-in's; these commands only pass it text and
//! put its answer in. See [`crate::addins`] and `docs/addins.md`.

use serde_json::{Value, json};
use wordcraft_doc::{Path, Pos, StoryRef};

use super::insert::{base64_decode, base64_encode, picture};
use super::{parse_pos, pos_json, sel_result, type_text};
use crate::addins::{self, AddinHost, AddinInfo, PICTURES, PROOFING, TRANSLATE};
use crate::{CmdError, CmdResult, CommandSpec, Session, p};

/// Longest text sent to or taken from a translation, bytes.
pub const MAX_TEXT: usize = 1 << 20;
/// Most picture search results kept.
pub const MAX_RESULTS: usize = 60;
/// Largest picture an add-in hands over or points at, bytes.
pub const MAX_PICTURE: usize = 40 << 20;
/// Most issues kept from one check.
pub const MAX_ISSUES: usize = 1000;
/// Most suggestions kept for one issue.
const MAX_SUGGESTIONS: usize = 8;

/// What every refused install says: installing runs other people's code.
pub const RUNS_CODE: &str = "An add-in runs code on this computer with your permissions. Install add-ins only from publishers you trust.";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("addins.list", "My Add-ins", "Insert › Add-ins", list).pure(),
        CommandSpec::new("addins.get", "Get Add-ins", "Insert › Add-ins", get)
            .params(r#"{"store"?: url (default: the Store address preference), "open"?: bool (open the Add-ins dialog instead of reading the store)}"#)
            .pure(),
        CommandSpec::new("addins.storeUrl", "Add-in Store Address", "Insert › Add-ins", store_url)
            .params(r#"{"url": "https://…" (the folder holding index.json; empty clears it)}"#)
            .pure(),
        CommandSpec::new("addins.install", "Install Add-in", "Insert › Add-ins", install)
            .params(r#"{"path": folder | addin.json | .zip} | {"url": "https://…"} | {"id": store entry id}, "confirm"?: bool (without it, the add-in is described and nothing is installed)"#)
            .pure(),
        CommandSpec::new("addins.remove", "Remove Add-in", "Insert › Add-ins", remove).params(r#"{"id": string}"#).pure(),
        CommandSpec::new("addins.run", "Run Add-in Command", "Insert › Add-ins", run_command)
            .params(r#"{"addin": id, "command": id}  (sends the selected text; an answer with `text` replaces it)"#),
        CommandSpec::new("review.translate", "Translate", "Review › Language", translate).params(
            r#"{"to": language tag, "from"?: tag, "text"?: string (default: the selection), "insert"?: bool (replace the selection), "translation"?: string (insert this instead of asking again), "addin"?: id}  (without `to` the Translate dialog opens)"#,
        ),
        CommandSpec::new("insert.onlinePicture", "Online Pictures", "Insert › Illustrations", online_picture).params(
            r#"{"query": string, "max"?: n, "addin"?: id} (search) | {"result": a search result} (insert it)  (with neither, the Online Pictures dialog opens)"#,
        ),
        CommandSpec::new("review.addinCheck", "Check with Add-ins", "Review › Proofing", addin_check)
            .params(r#"{"addin"?: id}  (every proofing add-in when left out)"#)
            .pure(),
        CommandSpec::new("review.addinFix", "Change", "Review › Proofing", addin_fix)
            .params(r#"{"start": Pos, "end": Pos, "text": string (what is there now), "replacement": string}"#),
    ]
}

fn host() -> Result<std::sync::Arc<dyn AddinHost>, CmdError> {
    addins::host().ok_or_else(|| CmdError::Disabled(addins::unavailable()))
}

fn failed(e: String) -> CmdError {
    CmdError::Failed(e)
}

/// An agent confined to its folders (`wordcraft-cli mcp`) may use add-ins but not change which are installed: an
/// add-in runs code.
fn refuse_confined() -> Result<(), CmdError> {
    if crate::file_access::current().is_some() {
        return Err(CmdError::Disabled("add-ins can't be installed or removed by an agent limited to its folders: an add-in runs code".into()));
    }
    Ok(())
}

fn list(_: &mut Session, _: &Value) -> CmdResult {
    let Some(h) = addins::host() else { return Ok(json!({"available": false, "why": addins::unavailable(), "addins": []})) };
    Ok(json!({
        "available": true,
        "folder": h.folder().map(|f| f.display().to_string()),
        "addins": h.list(),
    }))
}

fn get(s: &mut Session, v: &Value) -> CmdResult {
    if p::bool(v, "open") == Some(true) {
        s.push_ui_request(json!({"open": "addins"}));
        return Ok(json!({"store": s.prefs.addin_store_url}));
    }
    let h = host()?;
    let store = match p::str(v, "store") {
        Some(url) => addins::store_url(url).map_err(CmdError::Params)?,
        None => s.prefs.addin_store_url.clone(),
    };
    if store.is_empty() {
        return Err(CmdError::Failed("no add-in store is set: give `store`, or set its address with addins.storeUrl".into()));
    }
    let entries = h.store_index(&store).map_err(failed)?;
    let installed = h.list();
    let entries: Vec<Value> = entries
        .into_iter()
        .map(|e| {
            let have = installed.iter().find(|a| a.id == e.id).map(|a| a.version.clone());
            let download = addins::download_url(&store, &e.download);
            json!({"id": e.id, "name": e.name, "publisher": e.publisher, "description": e.description, "version": e.version,
                   "download": download, "installed": have})
        })
        .collect();
    Ok(json!({"store": store, "entries": entries}))
}

fn store_url(s: &mut Session, v: &Value) -> CmdResult {
    let url = addins::store_url(p::req_str(v, "url")?).map_err(CmdError::Params)?;
    s.prefs.addin_store_url = url;
    Ok(json!({"store": s.prefs.addin_store_url}))
}

/// Where `addins.install` takes the add-in from.
fn source(s: &Session, h: &dyn AddinHost, v: &Value) -> Result<String, CmdError> {
    if let Some(path) = p::str(v, "path") {
        crate::file_access::check_read(path).map_err(CmdError::Failed)?;
        return Ok(path.to_string());
    }
    if let Some(url) = p::str(v, "url") {
        if !url.trim().to_ascii_lowercase().starts_with("https://") && addins::store_url(url).is_err() {
            return Err(CmdError::Params("`url`: an https:// address".into()));
        }
        return Ok(url.trim().to_string());
    }
    if let Some(id) = p::str(v, "id") {
        let store = s.prefs.addin_store_url.clone();
        if store.is_empty() {
            return Err(CmdError::Failed("no add-in store is set".into()));
        }
        let entry = h.store_index(&store).map_err(failed)?.into_iter().find(|e| e.id == id);
        let entry = entry.ok_or_else(|| CmdError::Failed(format!("the store lists no add-in `{id}`")))?;
        return Ok(addins::download_url(&store, &entry.download));
    }
    Err(CmdError::Params("`path`, `url` or `id` is required".into()))
}

fn install(s: &mut Session, v: &Value) -> CmdResult {
    refuse_confined()?;
    let h = host()?;
    let from = source(s, h.as_ref(), v)?;
    if p::bool(v, "confirm") != Some(true) {
        let addin = h.inspect(&from).map_err(failed)?;
        let replaces = h.list().into_iter().find(|a| a.id == addin.id).map(|a| a.version);
        return Ok(json!({
            "installed": false,
            "confirm": format!("Install “{}” from {}? {RUNS_CODE}", addin.name, publisher(&addin)),
            "addin": addin, "replaces": replaces, "source": from,
        }));
    }
    let addin = h.install(&from).map_err(failed)?;
    s.status = format!("Installed the add-in {}", addin.name);
    Ok(json!({"installed": true, "addin": addin}))
}

fn publisher(a: &AddinInfo) -> &str {
    if a.publisher.trim().is_empty() { "an unnamed publisher" } else { a.publisher.trim() }
}

fn remove(s: &mut Session, v: &Value) -> CmdResult {
    refuse_confined()?;
    let h = host()?;
    let id = p::req_str(v, "id")?;
    let name = h.list().into_iter().find(|a| a.id == id).map(|a| a.name).ok_or_else(|| CmdError::Failed(format!("no add-in `{id}` is installed")))?;
    h.remove(id).map_err(failed)?;
    s.status = format!("Removed the add-in {name}");
    Ok(json!({"removed": id}))
}

/// The text an answer gives back, refused when it is too long.
fn answer_text(v: &Value, key: &str) -> Result<Option<String>, CmdError> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(t)) if t.len() <= MAX_TEXT => Ok(Some(t.clone())),
        Some(Value::String(_)) => Err(CmdError::Failed("the add-in's answer is longer than 1 MB".into())),
        Some(_) => Err(CmdError::Failed(format!("the add-in's answer has no `{key}` text"))),
    }
}

fn run_command(s: &mut Session, v: &Value) -> CmdResult {
    let h = host()?;
    let id = p::req_str(v, "addin")?;
    let command = p::req_str(v, "command")?;
    let addin = h.list().into_iter().find(|a| a.id == id).ok_or_else(|| CmdError::Failed(format!("no add-in `{id}` is installed")))?;
    if !addin.commands.iter().any(|c| c.id == command) {
        return Err(CmdError::Params(format!("{} offers no command `{command}`", addin.name)));
    }
    let text = s.selected_text();
    let answer = h.call(&addin.id, "command", &json!({"command": command, "text": text})).map_err(|e| failed(format!("{}: {e}", addin.name)))?;
    let message = answer.get("message").and_then(Value::as_str).map(|m| m.chars().take(500).collect::<String>());
    let replaced = match answer_text(&answer, "text")? {
        Some(t) if !s.sel.is_collapsed() || !t.is_empty() => {
            type_text(s, &t)?;
            true
        }
        _ => false,
    };
    if let Some(m) = &message {
        s.status = m.clone();
    }
    Ok(json!({"addin": addin.id, "replaced": replaced, "message": message}))
}

/// A language tag as given: letters, digits and `-`, at most 35 characters.
pub(crate) fn tag(v: &Value, key: &str) -> Result<Option<String>, CmdError> {
    match p::str(v, key).map(str::trim).filter(|t| !t.is_empty() && *t != "auto") {
        None => Ok(None),
        Some(t) if t.len() <= 35 && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') => Ok(Some(t.to_string())),
        Some(_) => Err(CmdError::Params(format!("`{key}`: a language tag such as fr or pt-BR"))),
    }
}

fn translate(s: &mut Session, v: &Value) -> CmdResult {
    let Some(to) = tag(v, "to")? else {
        s.push_ui_request(json!({"open": "translate"}));
        return sel_result(s);
    };
    let from = tag(v, "from")?;
    let given = p::str(v, "text").map(str::to_string);
    let text = given.clone().unwrap_or_else(|| s.selected_text());
    if text.trim().is_empty() {
        return Err(CmdError::Params("select the text to translate, or give `text`".into()));
    }
    if text.len() > MAX_TEXT {
        return Err(CmdError::Params("the text to translate is longer than 1 MB".into()));
    }
    let (addin, translated, detected) = match answer_text(v, "translation")? {
        Some(t) => (None, t, None),
        None => {
            let h = host()?;
            let addin = addins::pick(h.as_ref(), TRANSLATE, p::str(v, "addin")).map_err(failed)?;
            let answer =
                h.call(&addin.id, "translate", &json!({"text": text, "to": to, "from": from})).map_err(|e| failed(format!("{}: {e}", addin.name)))?;
            let t = answer_text(&answer, "text")?.ok_or_else(|| failed(format!("{} gave no translation", addin.name)))?;
            let detected = answer.get("from").and_then(Value::as_str).map(|f| f.chars().take(35).collect::<String>());
            (Some(addin.id), t, detected)
        }
    };
    let inserted = p::bool(v, "insert") == Some(true) && given.is_none() && !s.sel.is_collapsed();
    if inserted {
        type_text(s, &translated)?;
    }
    Ok(json!({"text": translated, "to": to, "from": detected.or(from), "addin": addin, "inserted": inserted}))
}

/// A search result as WordCraft keeps it: the fields it knows, each bounded.
fn result_json(r: &Value) -> Option<Value> {
    let s = |k: &str, max: usize| r.get(k).and_then(Value::as_str).filter(|x| x.len() <= max).map(str::to_string);
    let url = s("url", 4096).filter(|u| u.starts_with("https://") || u.starts_with("http://"));
    let data = s("data", MAX_PICTURE * 4 / 3 + 4);
    if url.is_none() && data.is_none() {
        return None;
    }
    let thumbnail = s("thumbnail", 4096).filter(|u| u.starts_with("https://") || u.starts_with("http://"));
    Some(json!({
        "title": s("title", 500).unwrap_or_default(),
        "thumbnail": thumbnail,
        "thumbnailData": s("thumbnailData", 4 << 20),
        "url": url,
        "data": data,
        "width": r.get("width").and_then(Value::as_u64),
        "height": r.get("height").and_then(Value::as_u64),
        "credit": s("credit", 500),
    }))
}

/// Searches the pictures add-in: the results it gave that WordCraft can use.
pub fn picture_search(h: &dyn AddinHost, addin: &AddinInfo, query: &str, max: usize) -> Result<Vec<Value>, String> {
    let answer = h.call(&addin.id, "search", &json!({"query": query, "max": max})).map_err(|e| format!("{}: {e}", addin.name))?;
    let results = answer.get("results").and_then(Value::as_array).ok_or_else(|| format!("{} gave no results list", addin.name))?;
    Ok(results.iter().filter_map(result_json).take(max).collect())
}

/// A result's picture: its data, or what its address holds.
pub fn picture_bytes(h: Option<&dyn AddinHost>, result: &Value) -> Result<Vec<u8>, String> {
    if let Some(data) = result.get("data").and_then(Value::as_str) {
        let bytes = base64_decode(data).ok_or("the picture's data isn't base64")?;
        if bytes.len() > MAX_PICTURE {
            return Err("the picture is larger than 40 MB".into());
        }
        return Ok(bytes);
    }
    let url = result.get("url").and_then(Value::as_str).ok_or("the result has no picture")?;
    h.ok_or_else(addins::unavailable)?.fetch(url, MAX_PICTURE)
}

fn online_picture(s: &mut Session, v: &Value) -> CmdResult {
    if let Some(result) = v.get("result").filter(|r| r.is_object()) {
        let result = result_json(result).ok_or_else(|| CmdError::Params("`result`: a search result with `url` or `data`".into()))?;
        let h = addins::host();
        let bytes = picture_bytes(h.as_deref(), &result).map_err(failed)?;
        let title = result.get("title").and_then(Value::as_str).filter(|t| !t.is_empty()).unwrap_or("Online picture");
        let out = picture(s, &json!({"data": base64_encode(&bytes), "alt": title}))?;
        return Ok(json!({"inserted": true, "title": title, "credit": result.get("credit"), "selection": out}));
    }
    let Some(query) = p::str(v, "query").map(str::trim).filter(|q| !q.is_empty()) else {
        s.push_ui_request(json!({"open": "onlinePictures"}));
        return sel_result(s);
    };
    if query.len() > 500 {
        return Err(CmdError::Params("`query`: at most 500 characters".into()));
    }
    let h = host()?;
    let addin = addins::pick(h.as_ref(), PICTURES, p::str(v, "addin")).map_err(failed)?;
    let max = p::u64(v, "max").map_or(30, |m| m.clamp(1, MAX_RESULTS as u64) as usize);
    let results = picture_search(h.as_ref(), &addin, query, max).map_err(failed)?;
    Ok(json!({"addin": addin.id, "query": query, "results": results}))
}

/// What a proofing add-in is sent: the body's paragraphs, and where each is.
pub fn check_request(s: &Session) -> (Vec<Path>, Value) {
    let paths = s.doc.para_paths(StoryRef::Body);
    let texts: Vec<&str> = paths.iter().map(|path| s.doc.para(StoryRef::Body, path).map_or("", |p| p.text.as_str())).collect();
    let language = s.editing_lang.clone().unwrap_or_else(|| "en-US".into());
    let params = json!({"paragraphs": texts, "language": language});
    (paths, params)
}

/// The byte offset of character `n` in `text`, `None` past its end.
fn char_to_byte(text: &str, n: usize) -> Option<usize> {
    if n == text.chars().count() {
        return Some(text.len());
    }
    text.char_indices().nth(n).map(|(i, _)| i)
}

/// A proofing add-in's answer as issues in the document: positions, the text they cover, the message and the
/// suggestions. Issues that point outside their paragraph are dropped.
pub fn check_issues(s: &Session, paths: &[Path], addin: &AddinInfo, answer: &Value) -> Vec<Value> {
    let Some(issues) = answer.get("issues").and_then(Value::as_array) else { return Vec::new() };
    let mut out = Vec::new();
    for i in issues.iter().take(MAX_ISSUES) {
        let n = |k: &str| i.get(k).and_then(Value::as_u64).and_then(|x| usize::try_from(x).ok());
        let (Some(at), Some(start), Some(end)) = (n("paragraph"), n("start"), n("end")) else { continue };
        let Some(path) = paths.get(at) else { continue };
        let Some(para) = s.doc.para(StoryRef::Body, path) else { continue };
        let (Some(a), Some(b)) = (char_to_byte(&para.text, start), char_to_byte(&para.text, end)) else { continue };
        if a > b {
            continue;
        }
        let text = para.text.get(a..b).unwrap_or_default();
        let message: String = i.get("message").and_then(Value::as_str).unwrap_or_default().chars().take(500).collect();
        let suggestions: Vec<String> = i
            .get("suggestions")
            .and_then(Value::as_array)
            .map(|v| v.iter().filter_map(Value::as_str).filter(|x| x.len() <= 1000).take(MAX_SUGGESTIONS).map(str::to_string).collect())
            .unwrap_or_default();
        let kind: String = i.get("kind").and_then(Value::as_str).unwrap_or("grammar").chars().take(40).collect();
        out.push(json!({
            "addin": addin.id, "addinName": addin.name,
            "start": pos_json(&Pos::new(StoryRef::Body, path.clone(), a)), "end": pos_json(&Pos::new(StoryRef::Body, path.clone(), b)),
            "text": text, "message": message, "suggestions": suggestions, "kind": kind,
        }));
    }
    out
}

/// A paragraph a proofing add-in checks as you type: where it is and its text when it was sent.
#[derive(Clone, Debug, PartialEq)]
pub struct ProofPara {
    pub story: StoryRef,
    pub path: Path,
    pub text: String,
}

impl ProofPara {
    /// The paragraph's text as a number, to tell later whether it has changed since.
    pub fn hash(&self) -> u64 {
        text_hash(&self.text)
    }
}

/// A number for `text` (in this process), to tell a paragraph's text changed without keeping a copy.
pub fn text_hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// One issue a proofing add-in found while checking as you type: bytes `start..end` of the paragraph at `path` in
/// `story`, whose text hashed to `para` when it was checked ([`text_hash`]); it holds only while that text is there.
#[derive(Clone, Debug, PartialEq)]
pub struct AddinIssue {
    pub story: StoryRef,
    pub path: Path,
    pub start: usize,
    pub end: usize,
    pub para: u64,
    /// The flagged text.
    pub text: String,
    pub addin: String,
    pub addin_name: String,
    pub message: String,
    pub suggestions: Vec<String>,
    pub kind: String,
}

impl AddinIssue {
    /// Whether the paragraph still holds the text the issue was found in.
    pub fn current(&self, doc: &wordcraft_doc::Document) -> bool {
        doc.para(self.story, &self.path).is_some_and(|p| text_hash(&p.text) == self.para)
    }

    /// `review.addinFix`'s parameters to put `replacement` in place of the flagged text.
    pub fn fix_params(&self, replacement: &str) -> Value {
        json!({
            "start": pos_json(&Pos::new(self.story, self.path.clone(), self.start)),
            "end": pos_json(&Pos::new(self.story, self.path.clone(), self.end)),
            "text": self.text, "replacement": replacement,
        })
    }
}

/// Most paragraphs sent in one check as you type.
pub const MAX_PROOF_PARAS: usize = 2000;
/// Longest paragraph sent, bytes (the built-in proofing skips longer ones too).
const MAX_PROOF_PARA: usize = 100_000;

/// The stories checked as you type: the body, then the headers, footers, footnotes, endnotes and text boxes, as the
/// layout underlines spelling in all of them. Comments are left out.
pub fn proof_stories(doc: &wordcraft_doc::Document) -> Vec<StoryRef> {
    use wordcraft_doc::PartKind;
    let mut parts: Vec<u32> = doc
        .parts
        .iter()
        .filter(|(_, p)| matches!(p.kind, PartKind::Header | PartKind::Footer | PartKind::Footnote | PartKind::Endnote | PartKind::TextBox))
        .map(|(id, _)| *id)
        .collect();
    parts.sort_unstable();
    std::iter::once(StoryRef::Body).chain(parts.into_iter().map(StoryRef::Part)).collect()
}

/// The paragraphs with text in the stories checked as you type ([`proof_stories`]), in order, at most
/// [`MAX_PROOF_PARAS`].
pub fn proof_paragraphs(doc: &wordcraft_doc::Document) -> Vec<ProofPara> {
    let mut out = Vec::new();
    for story in proof_stories(doc) {
        for path in doc.para_paths(story) {
            let Some(p) = doc.para(story, &path) else { continue };
            if p.text.trim().is_empty() || p.text.len() > MAX_PROOF_PARA {
                continue;
            }
            out.push(ProofPara { story, path, text: p.text.clone() });
            if out.len() >= MAX_PROOF_PARAS {
                return out;
            }
        }
    }
    out
}

/// One issue of an answer against the paragraph `text`: its bytes, message, suggestions and kind. `None` when it
/// points outside the paragraph.
fn parse_issue(i: &Value, text: &str) -> Option<(usize, usize, String, Vec<String>, String)> {
    let n = |k: &str| i.get(k).and_then(Value::as_u64).and_then(|x| usize::try_from(x).ok());
    let (a, b) = (char_to_byte(text, n("start")?)?, char_to_byte(text, n("end")?)?);
    if a > b {
        return None;
    }
    let message: String = i.get("message").and_then(Value::as_str).unwrap_or_default().chars().take(500).collect();
    let suggestions: Vec<String> = i
        .get("suggestions")
        .and_then(Value::as_array)
        .map(|v| v.iter().filter_map(Value::as_str).filter(|x| x.len() <= 1000).take(MAX_SUGGESTIONS).map(str::to_string).collect())
        .unwrap_or_default();
    let kind: String = i.get("kind").and_then(Value::as_str).unwrap_or("grammar").chars().take(40).collect();
    Some((a, b, message, suggestions, kind))
}

/// Checks `paras` with every installed proofing add-in of `host`, in `language`: the issues they found, each on its
/// paragraph as sent, and the add-ins that failed with why. Touches no session, so it runs on a worker thread with the
/// host taken on the UI thread ([`addins::host`] is per thread in tests).
pub fn check_paragraphs(host: &dyn AddinHost, paras: &[ProofPara], language: &str) -> (Vec<AddinIssue>, Vec<String>) {
    let (mut issues, mut errors) = (Vec::new(), Vec::new());
    if paras.is_empty() {
        return (issues, errors);
    }
    let texts: Vec<&str> = paras.iter().map(|p| p.text.as_str()).collect();
    let params = json!({"paragraphs": texts, "language": language});
    for addin in addins::with_capability(host, PROOFING) {
        let answer = match host.call(&addin.id, "check", &params) {
            Ok(answer) => answer,
            Err(e) => {
                errors.push(format!("{}: {e}", addin.name));
                continue;
            }
        };
        let Some(found) = answer.get("issues").and_then(Value::as_array) else { continue };
        for i in found.iter().take(MAX_ISSUES) {
            let Some(para) = i.get("paragraph").and_then(Value::as_u64).and_then(|x| usize::try_from(x).ok()).and_then(|k| paras.get(k)) else {
                continue;
            };
            let Some((start, end, message, suggestions, kind)) = parse_issue(i, &para.text) else { continue };
            issues.push(AddinIssue {
                story: para.story,
                path: para.path.clone(),
                start,
                end,
                para: para.hash(),
                text: para.text.get(start..end).unwrap_or_default().to_string(),
                addin: addin.id.clone(),
                addin_name: addin.name.clone(),
                message,
                suggestions,
                kind,
            });
            if issues.len() >= MAX_ISSUES {
                return (issues, errors);
            }
        }
    }
    (issues, errors)
}

fn addin_check(s: &mut Session, v: &Value) -> CmdResult {
    let h = host()?;
    let checkers: Vec<AddinInfo> = match p::str(v, "addin") {
        Some(id) => vec![addins::pick(h.as_ref(), PROOFING, Some(id)).map_err(failed)?],
        None => addins::with_capability(h.as_ref(), PROOFING),
    };
    if checkers.is_empty() {
        return Err(failed(addins::none_installed(PROOFING)));
    }
    let (paths, params) = check_request(s);
    let mut issues = Vec::new();
    let mut errors = Vec::new();
    for addin in &checkers {
        match h.call(&addin.id, "check", &params) {
            Ok(answer) => issues.extend(check_issues(s, &paths, addin, &answer)),
            Err(e) => errors.push(json!({"addin": addin.id, "error": e})),
        }
    }
    issues.truncate(MAX_ISSUES);
    s.status = match issues.len() {
        0 => "The add-ins found nothing to change.".into(),
        n => format!("The add-ins found {n} things to look at."),
    };
    Ok(json!({"checked": checkers.iter().map(|a| &a.id).collect::<Vec<_>>(), "issues": issues, "errors": errors}))
}

fn addin_fix(s: &mut Session, v: &Value) -> CmdResult {
    let a = v.get("start").and_then(parse_pos).ok_or_else(|| CmdError::Params("bad `start`".into()))?;
    let b = v.get("end").and_then(parse_pos).ok_or_else(|| CmdError::Params("bad `end`".into()))?;
    let expect = p::req_str(v, "text")?;
    let replacement = p::req_str(v, "replacement")?;
    if a.story != b.story || a.path != b.path || a.off > b.off {
        return Err(CmdError::Params("`start` and `end` must be in one paragraph, in order".into()));
    }
    let now = s.doc.para_at(&a).and_then(|p| p.text.get(a.off..b.off)).map(str::to_string);
    if now.as_deref() != Some(expect) {
        return Err(CmdError::Failed("the text has changed since it was checked: check again".into()));
    }
    s.sel = crate::Selection { anchor: a, focus: b };
    type_text(s, replacement)?;
    sel_result(s)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::addins::{AddinInfo, StoreEntry, with_host};

    /// An add-in host that answers from fixed rules and records what it was asked.
    #[derive(Default)]
    struct Fake {
        addins: Vec<AddinInfo>,
        calls: Mutex<Vec<(String, String, Value)>>,
        installed: Mutex<Vec<String>>,
    }

    impl Fake {
        fn with(caps: &[(&str, &str)]) -> Arc<Fake> {
            let addins = caps
                .iter()
                .map(|(id, cap)| AddinInfo {
                    id: id.to_string(),
                    name: format!("{id} add-in"),
                    publisher: "Example Co".into(),
                    capabilities: vec![cap.to_string()],
                    ..Default::default()
                })
                .collect();
            Arc::new(Fake { addins, ..Default::default() })
        }
    }

    impl AddinHost for Fake {
        fn list(&self) -> Vec<AddinInfo> {
            self.addins.clone()
        }
        fn call(&self, id: &str, method: &str, params: &Value) -> Result<Value, String> {
            self.calls.lock().unwrap().push((id.into(), method.into(), params.clone()));
            match method {
                "recognize" => Ok(json!({"text": "x^2+1"})),
                "translate" => Ok(json!({"text": params["text"].as_str().unwrap_or("").chars().rev().collect::<String>(), "from": "en"})),
                "search" => Ok(json!({"results": [{"title": "Red", "data": base64_encode(&red_png())}, {"title": "nothing usable"}]})),
                // Flags every "teh", and one issue past its paragraph's end.
                "check" => {
                    let mut issues = Vec::new();
                    for (i, p) in params["paragraphs"].as_array().unwrap().iter().enumerate() {
                        let t = p.as_str().unwrap();
                        if let Some(at) = t.find("teh") {
                            let c = t[..at].chars().count();
                            issues.push(json!({"paragraph": i, "start": c, "end": c + 3, "message": "Misspelt", "suggestions": ["the"]}));
                        }
                        issues.push(json!({"paragraph": i, "start": 9999, "end": 10000, "message": "out of range"}));
                    }
                    Ok(json!({"issues": issues}))
                }
                _ => Err("unknown method".into()),
            }
        }
        fn inspect(&self, source: &str) -> Result<AddinInfo, String> {
            Ok(AddinInfo { id: "new".into(), name: "New".into(), publisher: format!("from {source}"), ..Default::default() })
        }
        fn install(&self, source: &str) -> Result<AddinInfo, String> {
            self.installed.lock().unwrap().push(source.into());
            self.inspect(source)
        }
        fn remove(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn store_index(&self, _: &str) -> Result<Vec<StoreEntry>, String> {
            Ok(vec![StoreEntry { id: "new".into(), name: "New".into(), download: "new.zip".into(), ..Default::default() }])
        }
        fn fetch(&self, _: &str, _: usize) -> Result<Vec<u8>, String> {
            Ok(red_png())
        }
    }

    /// Ink Equation reads handwriting through a handwriting add-in; without one it asks for the equation typed.
    #[test]
    fn ink_equation_reads_strokes_through_a_handwriting_addin() {
        let strokes = json!({"strokes": [[[0, 0], [10, 10]], [[10, 0], [0, 10]]]});
        let mut s = Session::new(wordcraft_doc::Document::new());
        assert!(with_host(Fake::with(&[("words", "translate")]), || s.run("insert.inkEquation", &strokes)).is_err(), "no handwriting add-in");
        let before = s.doc.plain_text(wordcraft_doc::StoryRef::Body);
        let out = with_host(Fake::with(&[("pen", "handwriting")]), || s.run("insert.inkEquation", &strokes)).unwrap();
        assert_eq!(out["recognized"], true);
        assert_ne!(s.doc.plain_text(wordcraft_doc::StoryRef::Body), before, "the equation is in");
    }

    fn red_png() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(4, 3, image::Rgba([255, 0, 0, 255]));
        wordcraft_geom::picture::encode_format(&image::DynamicImage::ImageRgba8(img), image::ImageFormat::Png).unwrap()
    }

    fn select_all(s: &mut Session) {
        s.run("select.all", &json!({})).unwrap();
    }

    /// Translate replaces the selection with the add-in's answer, and says what to do when no add-in translates.
    #[test]
    fn translate_replaces_the_selection_with_the_addins_answer() {
        let mut s = Session::new(wordcraft_doc::Document::from_text("hello"));
        select_all(&mut s);
        let none = with_host(Fake::with(&[("pics", PICTURES)]), || s.run("review.translate", &json!({"to": "fr", "insert": true})));
        assert!(none.is_err_and(|e| e.to_string().contains("Get Add-ins")), "points at Get Add-ins");
        assert_eq!(s.doc.plain_text(StoryRef::Body).trim(), "hello", "nothing changed without a translator");

        let fake = Fake::with(&[("rev", TRANSLATE)]);
        let r = with_host(fake.clone(), || s.run("review.translate", &json!({"to": "fr", "insert": true}))).unwrap();
        assert_eq!(r["inserted"], true);
        assert_eq!(s.doc.plain_text(StoryRef::Body).trim(), "olleh", "the selection became the translation");
        assert_eq!(fake.calls.lock().unwrap()[0].2["to"], "fr", "the target language went to the add-in");
        assert!(addins::host().is_none(), "the fake was in force only inside with_host");
    }

    /// A picture search keeps only results that have a picture, and inserting one puts its picture in the document.
    #[test]
    fn an_online_picture_is_searched_then_inserted() {
        let mut s = Session::new(wordcraft_doc::Document::new());
        with_host(Fake::with(&[("pics", PICTURES)]), || {
            let found = s.run("insert.onlinePicture", &json!({"query": "red"})).unwrap();
            let results = found["results"].as_array().unwrap().clone();
            assert_eq!(results.len(), 1, "the result without a picture is dropped");
            s.run("insert.onlinePicture", &json!({"result": results[0]})).unwrap();
        });
        assert!(s.doc.media.values().any(|b| image::load_from_memory(b).is_ok_and(|i| i.width() == 4)), "the picture is in");
    }

    /// A proofing add-in's issues land on the words it flagged, out-of-range ones are dropped, and a fix replaces the
    /// flagged text only while it is still there.
    #[test]
    fn proofing_addin_issues_point_at_their_words() {
        let mut s = Session::new(wordcraft_doc::Document::from_text("Ünïcode teh end\nfine"));
        let r = with_host(Fake::with(&[("g", PROOFING)]), || s.run("review.addinCheck", &json!({}))).unwrap();
        let issues = r["issues"].as_array().unwrap().clone();
        assert_eq!(issues.len(), 1, "one real issue, the out-of-range ones dropped: {issues:?}");
        assert_eq!(issues[0]["text"], "teh", "character offsets became the right bytes");
        let fix = json!({"start": issues[0]["start"], "end": issues[0]["end"], "text": "teh", "replacement": "the"});
        s.run("review.addinFix", &fix).unwrap();
        assert!(s.doc.plain_text(StoryRef::Body).contains("Ünïcode the end"));
        assert!(s.run("review.addinFix", &fix).is_err(), "the text there changed");
    }

    /// Checking as you type covers headers and footers too, and an issue holds only while its paragraph's text does.
    #[test]
    fn background_checks_cover_headers_and_go_stale_when_the_text_changes() {
        let mut doc = wordcraft_doc::Document::from_text("Body teh text");
        let id = doc.add_part(
            wordcraft_doc::PartKind::Header,
            vec![wordcraft_doc::para_block(wordcraft_doc::Paragraph::with_text("teh head", Default::default()))],
        );
        doc.last_section.headers.default = Some(id);
        let paras = proof_paragraphs(&doc);
        assert!(paras.iter().any(|p| p.story == StoryRef::Part(id)), "the header is sent");
        let fake = Fake::with(&[("g", PROOFING), ("t", TRANSLATE)]);
        let (issues, errors) = check_paragraphs(fake.as_ref(), &paras, "en-US");
        assert!(errors.is_empty());
        assert_eq!(issues.len(), 2, "one in the body, one in the header; out-of-range ones dropped: {issues:?}");
        assert!(issues.iter().all(|i| i.text == "teh" && i.addin_name == "g add-in" && i.current(&doc)));
        assert_eq!(fake.calls.lock().unwrap().len(), 1, "only the proofing add-in is asked");
        let mut s = Session::new(doc);
        let body = issues.iter().find(|i| i.story == StoryRef::Body).unwrap().clone();
        s.run("review.addinFix", &body.fix_params("the")).unwrap();
        assert!(!body.current(&s.doc), "the paragraph changed: the issue is stale");
        assert!(issues.iter().find(|i| i.story != StoryRef::Body).unwrap().current(&s.doc), "the header's still holds");
    }

    /// Installing describes the add-in first and installs only when confirmed; an agent limited to folders can't.
    #[test]
    fn installing_asks_first() {
        let mut s = Session::new(wordcraft_doc::Document::new());
        let fake = Fake::with(&[]);
        with_host(fake.clone(), || {
            let asked = s.run("addins.install", &json!({"url": "https://store.example.org/new.zip"})).unwrap();
            assert_eq!(asked["installed"], false);
            assert!(asked["confirm"].as_str().is_some_and(|c| c.contains("from https://store.example.org/new.zip") && c.contains("runs code")));
            assert!(fake.installed.lock().unwrap().is_empty(), "nothing installed before the confirmation");
            s.run("addins.install", &json!({"url": "https://store.example.org/new.zip", "confirm": true})).unwrap();
            assert_eq!(fake.installed.lock().unwrap().len(), 1);
            assert!(s.run("addins.install", &json!({"url": "http://store.example.org/new.zip", "confirm": true})).is_err(), "plain http");
            s.run("addins.storeUrl", &json!({"url": "https://store.example.org"})).unwrap();
            let listing = s.run("addins.get", &json!({})).unwrap();
            assert!(listing["entries"][0]["download"].as_str().is_some_and(|d| d.starts_with("https://store.example.org/")));
        });
    }
}
