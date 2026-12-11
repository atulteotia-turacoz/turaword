//! F6 through a window whose body docks a pane beside its document: the document and the docked pane are each a stop
//! of the cycle of their own, beside the shell's bars, forwards and backwards.

use craft_ui::buttons::Button;
use craft_ui::contract::{BodyCx, PaneEdge, Show as _};
use craft_ui::patterns::dock::{PaneArea, PaneContent, PaneSpec, PaneState};
use craft_ui::runtime::env::WindowKey;
use craft_ui::shell::AppShell;
use craft_ui::testing::focus::egui_focused;
use craft_ui::testing::input::key_press;
use craft_ui::testing::{Frames, trial};
use egui::{Id, Key, Modifiers, Ui, Vec2};
use std::cell::RefCell;
use std::rc::Rc;

/// The buttons the window showed, by what they stand for, with the ids of their last run.
type Seen = Rc<RefCell<Vec<(&'static str, Id)>>>;

fn note(seen: &Seen, key: &'static str, id: Id) {
    let mut seen = seen.borrow_mut();
    seen.retain(|(kept, _)| *kept != key);
    seen.push((key, id));
}

/// One pane, docked at the start edge, holding one button.
struct Outline(Seen);

impl PaneContent<u32> for Outline {
    fn spec(&self, _: &u32) -> PaneSpec {
        PaneSpec::new("Outline", PaneState::docked(PaneEdge::Start, 180.0), Vec2::new(200.0, 200.0))
    }

    fn state(&self, _: &u32) -> Option<PaneState> {
        None
    }

    fn body(&mut self, _: &u32, ui: &mut Ui, _: &mut BodyCx<'_>) {
        note(&self.0, "outline", Button::new("outline").show(ui).response.id);
    }
}

/// A shell with a status bar, and a body of a pane area: the Outline pane docked beside a document holding a button.
fn window(seen: &Seen) -> impl FnMut(&mut Ui) {
    let seen = Rc::clone(seen);
    move |ui: &mut Ui| {
        let status = Rc::clone(&seen);
        let body = Rc::clone(&seen);
        AppShell::new(WindowKey::main())
            .status(true, |_| None, move |ui, _, _: &mut ()| note(&status, "status", Button::new("status").show(ui).response.id))
            .body(move |ui, _, _| {
                let mut panes = Outline(Rc::clone(&body));
                let document = Rc::clone(&body);
                PaneArea::new("Panes", &[0_u32], &mut panes)
                    .show(ui, move |ui, _| note(&document, "document", Button::new("document").show(ui).response.id));
            })
            .show(ui, &mut ());
    }
}

/// Presses F6 with `mods` and returns what has the focus a frame later.
fn f6(frames: &mut Frames, show: &mut impl FnMut(&mut Ui), seen: &Seen, mods: Modifiers) -> Option<&'static str> {
    frames.frame(vec![key_press(Key::F6, mods)], &mut *show);
    frames.frame(Vec::new(), &mut *show);
    let focused = egui_focused(&frames.ctx)?;
    seen.borrow().iter().find(|(_, id)| *id == focused).map(|(key, _)| *key)
}

/// F6 reaches the docked pane and the document each in its own turn (the document is not skipped for the pane drawn
/// before it in the same body), and Shift+F6 walks the same cycle back without sticking in the pane.
#[trial]
fn f6_reaches_a_docked_pane_and_the_document_beside_it_in_turn() {
    let seen: Seen = Rc::default();
    let mut show = window(&seen);
    let mut frames = Frames::new();
    frames.idle(3, &mut show);

    let forward: Vec<Option<&'static str>> = (0..6).map(|_| f6(&mut frames, &mut show, &seen, Modifiers::NONE)).collect();
    for key in ["status", "outline", "document"] {
        assert_eq!(forward.iter().filter(|k| **k == Some(key)).count(), 2, "{key} once in each turn round: {forward:?}");
    }
    assert_eq!(forward[..3], forward[3..], "the cycle repeats: {forward:?}");

    let backward: Vec<Option<&'static str>> = (0..3).map(|_| f6(&mut frames, &mut show, &seen, Modifiers::SHIFT)).collect();
    let mut unique = backward.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), 3, "Shift+F6 visits all three, never stuck: {backward:?}");
}
