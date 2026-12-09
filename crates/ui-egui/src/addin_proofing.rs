//! Proofing add-ins as you type: after typing pauses, the paragraphs changed since the last check go to the installed
//! proofing add-ins on a worker thread; their issues are underlined in the document (a dashed line in a colour of its
//! own, named in a tooltip) and listed in the Editor pane, each with Change and Ignore. An issue whose paragraph's
//! text has changed since is dropped, and so is an answer that comes back for text that is no longer there.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, TryRecvError};

use craft::behavior::kurbo::Point;
use craft::pages::ui::PageBody;
use egui::{Pos2, Rect, Sense, Stroke, Ui, pos2};
use wordcraft_doc::{Path, Pos, StoryRef};
use wordcraft_engine::cmd::addins::{AddinIssue, ProofPara, check_paragraphs, proof_paragraphs};
use wordcraft_layout::DocLayout;

use crate::WordApp;

/// How long typing must pause before a check starts, seconds.
pub const DEBOUNCE: f64 = 2.0;
/// Most issues underlined at once.
const MAX_SHOWN: usize = 500;

/// A check on its way: what was sent, and where the answer comes.
struct Pending {
    sent: Vec<(ProofPara, u64)>,
    answer: Receiver<(Vec<AddinIssue>, Vec<String>)>,
}

/// The as-you-type state of a window's document.
#[derive(Default)]
pub struct AddinProofing {
    /// The issues found, all for text still in the document.
    pub issues: Vec<AddinIssue>,
    /// Each paragraph checked, with its text's hash then: what a later check need not send again.
    checked: HashMap<(StoryRef, Path), u64>,
    /// The document and revision last seen, and when it was first seen (the pause starts then).
    seen: Option<(u64, u64)>,
    changed_at: f64,
    /// The document and revision last checked (or found to need nothing).
    done: Option<(u64, u64)>,
    pending: Option<Pending>,
    /// Ignored issues, by add-in, flagged text and message, until the document is closed.
    ignored: HashSet<(String, String, String)>,
    /// What the last check's failing add-ins said.
    pub errors: Vec<String>,
}

impl AddinProofing {
    /// The issues to show: current and not ignored.
    pub fn shown(&self) -> impl Iterator<Item = &AddinIssue> {
        self.issues.iter().filter(|i| !self.ignored.contains(&(i.addin.clone(), i.text.clone(), i.message.clone())))
    }

    /// Ignore issues like `issue` (same add-in, text and message) from now on.
    pub fn ignore(&mut self, issue: &AddinIssue) {
        self.ignored.insert((issue.addin.clone(), issue.text.clone(), issue.message.clone()));
    }

    /// Whether a check is running on the worker.
    pub fn checking(&self) -> bool {
        self.pending.is_some()
    }

    /// One frame at time `now` (seconds) for `session`: take a finished check's answer, drop issues whose text
    /// changed, and once typing has paused [`DEBOUNCE`] seconds send the changed paragraphs to the add-ins of the
    /// host in force on this (the UI) thread, on a worker. Returns how long until it wants to look again, if it does.
    pub fn tick(&mut self, session: &wordcraft_engine::Session, now: f64) -> Option<f64> {
        let key = (session.document_id(), session.rev());
        if self.seen.map(|(doc, _)| doc) != Some(key.0) && self.seen.is_some() {
            // Another document: nothing found or ignored in the last one holds.
            *self = AddinProofing::default();
        }
        if self.seen != Some(key) {
            self.seen = Some(key);
            self.changed_at = now;
            self.issues.retain(|i| i.current(&session.doc));
        }
        self.receive(session);
        if self.pending.is_some() {
            return Some(0.1);
        }
        if self.done == Some(key) {
            return None;
        }
        let wait = DEBOUNCE - (now - self.changed_at);
        if wait > 0.0 {
            return Some(wait);
        }
        self.done = Some(key);
        self.start(session);
        self.pending.as_ref().map(|_| 0.1)
    }

    /// Sends the paragraphs changed since they were last checked, if a host is in force.
    fn start(&mut self, session: &wordcraft_engine::Session) {
        let all = proof_paragraphs(&session.doc);
        let live: HashSet<(StoryRef, Path)> = all.iter().map(|p| (p.story, p.path.clone())).collect();
        self.checked.retain(|k, _| live.contains(k));
        let sent: Vec<(ProofPara, u64)> = all
            .into_iter()
            .map(|p| {
                let h = p.hash();
                (p, h)
            })
            .filter(|(p, h)| self.checked.get(&(p.story, p.path.clone())) != Some(h))
            .collect();
        if sent.is_empty() {
            return;
        }
        // The host is per thread in tests (a fake): take it here, on the UI thread, and hand it to the worker.
        let Some(host) = wordcraft_engine::addins::host() else { return };
        let language = session.editing_lang.clone().unwrap_or_else(|| "en-US".into());
        let paras: Vec<ProofPara> = sent.iter().map(|(p, _)| p.clone()).collect();
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new().name("wordcraft-addin-proofing".into()).spawn(move || {
            let _ = tx.send(check_paragraphs(host.as_ref(), &paras, &language));
        });
        if spawned.is_ok() {
            self.pending = Some(Pending { sent, answer: rx });
        }
    }

    /// Takes a finished check's answer: each paragraph sent whose text is still there is checked, its old issues
    /// replaced by the new; the rest is dropped and checked again after the next pause.
    fn receive(&mut self, session: &wordcraft_engine::Session) {
        let Some(pending) = &self.pending else { return };
        let (issues, errors) = match pending.answer.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => (Vec::new(), vec!["the proofing check stopped".to_string()]),
        };
        let Some(pending) = self.pending.take() else { return };
        let mut fresh = HashSet::new();
        for (p, h) in &pending.sent {
            let now = session.doc.para(p.story, &p.path).map(|q| wordcraft_engine::cmd::addins::text_hash(&q.text));
            if now == Some(*h) {
                self.checked.insert((p.story, p.path.clone()), *h);
                fresh.insert((p.story, p.path.clone()));
            } else {
                // Not checked as it is now: look again after the next pause.
                self.done = None;
            }
        }
        self.issues.retain(|i| !fresh.contains(&(i.story, i.path.clone())) && i.current(&session.doc));
        self.issues.extend(issues.into_iter().filter(|i| fresh.contains(&(i.story, i.path.clone())) && i.current(&session.doc)));
        self.errors = errors;
    }
}

/// Runs the frame's check for `app` (see [`AddinProofing::tick`]), asking for a frame when it next wants one.
pub fn tick(app: &mut WordApp, ctx: &egui::Context) {
    if !app.session.prefs.check_spelling {
        return;
    }
    let now = ctx.input(|i| i.time);
    if let Some(wait) = app.addin_proofing.tick(&app.session, now) {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait.clamp(0.05, DEBOUNCE)));
    }
}

/// The underline's colour: the theme's caution colour, apart from spelling's red and grammar's blue.
pub fn colour(ui: &Ui) -> egui::Color32 {
    craft::ui::style::rgba_color(craft::ui::runtime::env::Env::of(ui).tokens.color.status.warn.solid)
}

/// The tooltip on an underline: the add-in that found it and what it says.
pub fn tip(issue: &AddinIssue) -> String {
    let says = if issue.message.is_empty() { issue.kind.clone() } else { issue.message.clone() };
    tl!("{addin}: {message}").replace("{addin}", &issue.addin_name).replace("{message}", &says)
}

/// The issues under the shown pages: a dashed line under each flagged stretch, and a tooltip naming the add-in.
pub(crate) fn show(app: &WordApp, ui: &mut Ui, layout: &DocLayout, body: &PageBody<'_>) {
    let colour = colour(ui);
    let painter = ui.painter_at(body.rect);
    for (k, issue) in app.addin_proofing.shown().take(MAX_SHOWN).enumerate() {
        let from = Pos { story: issue.story, path: issue.path.clone(), off: issue.start };
        let to = Pos { story: issue.story, path: issue.path.clone(), off: issue.end.max(issue.start) };
        for (page, r) in layout.selection_rects(&app.session.doc, &from, &to, app.session.page_hint) {
            let Some(placed) = body.pages.iter().find(|p| p.page == page) else { continue };
            let a = placed.to_screen(Point::new(f64::from(r.x), f64::from(r.bottom())));
            let z = placed.to_screen(Point::new(f64::from(r.x + r.w), f64::from(r.bottom())));
            dashed(&painter, a, z, colour);
            let hit = Rect::from_min_max(placed.to_screen(Point::new(f64::from(r.x), f64::from(r.y))), z + egui::vec2(0.0, 2.0));
            let resp = ui.interact(hit, ui.scope_id().with(("addinIssue", k, page)), Sense::hover());
            let label = tip(issue);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, false, &label));
            resp.on_hover_text(label);
        }
    }
}

/// A dashed line from `a` to `z` (dashes, so the mark differs from the spelling and grammar lines by shape too).
fn dashed(painter: &egui::Painter, a: Pos2, z: Pos2, colour: egui::Color32) {
    let (dash, gap) = (3.0, 2.0);
    let mut x = a.x;
    while x < z.x {
        let end = (x + dash).min(z.x);
        painter.line_segment([pos2(x, a.y + 1.0), pos2(end, a.y + 1.0)], Stroke::new(1.5, colour));
        x = end + gap;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::{Value, json};
    use wordcraft_engine::addins::{AddinHost, AddinInfo, PROOFING, StoreEntry, with_host};

    use super::*;

    /// A proofing add-in that flags every "teh".
    struct Fake;

    impl AddinHost for Fake {
        fn list(&self) -> Vec<AddinInfo> {
            vec![AddinInfo { id: "g".into(), name: "Grammar Helper".into(), capabilities: vec![PROOFING.into()], ..Default::default() }]
        }
        fn call(&self, _: &str, _: &str, params: &Value) -> Result<Value, String> {
            let mut issues = Vec::new();
            for (i, p) in params["paragraphs"].as_array().into_iter().flatten().enumerate() {
                let t = p.as_str().unwrap_or("");
                if let Some(at) = t.find("teh") {
                    let c = t[..at].chars().count();
                    issues.push(json!({"paragraph": i, "start": c, "end": c + 3, "message": "Misspelt", "suggestions": ["the"]}));
                }
            }
            Ok(json!({"issues": issues}))
        }
        fn inspect(&self, _: &str) -> Result<AddinInfo, String> {
            Err("no".into())
        }
        fn install(&self, _: &str) -> Result<AddinInfo, String> {
            Err("no".into())
        }
        fn remove(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn store_index(&self, _: &str) -> Result<Vec<StoreEntry>, String> {
            Ok(Vec::new())
        }
        fn fetch(&self, _: &str, _: usize) -> Result<Vec<u8>, String> {
            Err("no".into())
        }
    }

    /// Ticks until the worker's answer is in.
    fn settle(p: &mut AddinProofing, s: &wordcraft_engine::Session, now: f64) {
        for _ in 0..200 {
            p.tick(s, now);
            if !p.checking() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the check never finished");
    }

    /// Nothing is sent while typing goes on; after the pause the add-in's issues come back from the worker, an edit
    /// drops the issue it touched, and only the changed paragraph is sent again.
    #[test]
    fn issues_arrive_after_a_pause_and_go_when_their_text_changes() {
        let mut s = wordcraft_engine::Session::new(wordcraft_doc::Document::from_text("One teh two\nAlso teh"));
        let mut p = AddinProofing::default();
        with_host(Arc::new(Fake), || {
            assert!(p.tick(&s, 0.0).is_some_and(|w| w > 1.0), "waits for the pause");
            assert!(!p.checking() && p.issues.is_empty());
            p.tick(&s, DEBOUNCE + 0.1);
            assert!(p.checking(), "the check runs on a worker");
            settle(&mut p, &s, DEBOUNCE + 0.2);
        });
        assert_eq!(p.issues.len(), 2, "{:?}", p.issues);
        assert!(p.issues.iter().all(|i| i.text == "teh" && i.addin_name == "Grammar Helper"));
        let first = p.issues.iter().find(|i| i.path == Path::top(0)).cloned().unwrap();
        s.run("review.addinFix", &first.fix_params("the")).unwrap();
        p.tick(&s, 10.0);
        assert_eq!(p.issues.len(), 1, "the fixed paragraph's issue is gone at once");
        p.ignore(&p.issues[0].clone());
        assert_eq!(p.shown().count(), 0, "Ignore hides it");
        let checked_before = p.checked.len();
        with_host(Arc::new(Fake), || {
            p.tick(&s, 10.0 + DEBOUNCE + 0.1);
            let sent = p.pending.as_ref().map_or(0, |q| q.sent.len());
            assert_eq!(sent, 1, "only the changed paragraph is sent again");
            settle(&mut p, &s, 20.0);
        });
        assert_eq!(p.checked.len(), checked_before);
    }

    /// An answer for text that changed while the check ran is dropped, and the paragraph is checked again.
    #[test]
    fn an_answer_for_changed_text_is_dropped() {
        let mut s = wordcraft_engine::Session::new(wordcraft_doc::Document::from_text("One teh two"));
        let mut p = AddinProofing::default();
        with_host(Arc::new(Fake), || {
            p.tick(&s, 0.0);
            p.tick(&s, DEBOUNCE + 0.1);
            assert!(p.checking());
            s.run("document.setText", &json!({"text": "Now teh three"})).unwrap();
            settle(&mut p, &s, DEBOUNCE + 0.2);
            assert!(p.issues.is_empty(), "the answer was for the old text");
            settle(&mut p, &s, 2.0 * DEBOUNCE + 1.0);
        });
        assert_eq!(p.issues.len(), 1, "the new text is checked after the next pause");
        assert_eq!(p.issues[0].start, "Now ".len());
    }
}
