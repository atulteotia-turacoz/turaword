//! Review › Protect › Block Authors on the page: beside each blocked paragraph a bar in the left margin, with a lock
//! and the name of the author who holds the block; resting the pointer on it says what the block means.

use craft::behavior::kurbo::Point;
use craft::pages::ui::PageBody;
use egui::{Align2, FontId, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use wordcraft_engine::cmd::block_authors::{AuthorBlock, blocks};

use super::{DocLayout, Pos, WordApp};

/// Most blocks marked at once (a hostile file can hold thousands).
const MAX_MARKED: usize = 200;
/// The bar's distance left of the text, points on the page.
const GAP: f64 = 10.0;

/// The tip on a block's marker.
pub(super) fn tip(b: &AuthorBlock) -> String {
    if b.mine {
        tl!("You have blocked this from other authors' edits. Review › Block Authors again unblocks it.").to_string()
    } else {
        tl!("{name} has blocked this: only {name} can change it until they unblock it.").replace("{name}", &b.author)
    }
}

/// The marker's accessible name, which starts with what it shows (the author's name).
fn name(b: &AuthorBlock) -> String {
    tl!("{name} (blocked)").replace("{name}", &b.author)
}

/// The blocks of the document as it is now, read once per document revision.
fn current(app: &WordApp, ui: &Ui) -> std::sync::Arc<Vec<AuthorBlock>> {
    let id = egui::Id::unique("wordcraft.authorBlocks");
    // The server's locks change without an edit: their stamp is part of the key.
    let key = (app.session.document_id(), app.session.rev(), app.session.author.clone(), app.session.coauthor_stamp());
    if let Some((k, v)) = ui.ctx().data(|d| d.get_temp::<((u64, u64, String, u64), std::sync::Arc<Vec<AuthorBlock>>)>(id))
        && k == key
    {
        return v;
    }
    let v = std::sync::Arc::new(blocks(&app.session).into_iter().take(MAX_MARKED).collect::<Vec<_>>());
    ui.ctx().data_mut(|d| d.insert_temp(id, (key, v.clone())));
    v
}

pub(super) fn show(app: &mut WordApp, ui: &mut Ui, layout: &DocLayout, body: &PageBody<'_>) {
    let list = current(app, ui);
    if list.is_empty() {
        return;
    }
    let doc = &app.session.doc;
    let v = ui.visuals().clone();
    for (i, b) in list.iter().enumerate() {
        let last_len = doc.para(b.story, &b.last).map_or(0, |p| p.text.len());
        let (from, to) = (Pos { story: b.story, path: b.first.clone(), off: 0 }, Pos { story: b.story, path: b.last.clone(), off: last_len });
        let rects = layout.selection_rects(doc, &from, &to, app.session.page_hint);
        for placed in body.pages {
            let on: Vec<_> = rects.iter().filter(|(p, _)| *p == placed.page).map(|(_, r)| *r).collect();
            let (Some(top), Some(bottom)) = (on.iter().map(|r| r.y).reduce(f32::min), on.iter().map(|r| r.bottom()).reduce(f32::max)) else {
                continue;
            };
            let left = layout.pages.get(placed.page).map_or(0.0, |p| p.body.x);
            let x = f64::from(left) - GAP;
            let a = placed.to_screen(Point::new(x, f64::from(top)));
            let z = placed.to_screen(Point::new(x, f64::from(bottom)));
            let colour = if b.mine { v.selection.stroke.color } else { v.warn_fg_color };
            let painter = ui.painter_at(body.rect);
            painter.line_segment([a, z], Stroke::new(3.0, colour));
            // The lock and the name, in a chip of their own so they read on any paper or theme.
            let font = FontId::proportional(11.0);
            let galley = painter.layout_no_wrap(b.author.clone(), font.clone(), v.text_color());
            let w = galley.size().x + 22.0;
            let chip = Rect::from_min_size(pos2(a.x - 6.0 - w, a.y), vec2(w, 16.0));
            painter.rect_filled(chip, 3.0, v.widgets.noninteractive.bg_fill);
            painter.rect_stroke(chip, 3.0, Stroke::new(1.0, colour), egui::StrokeKind::Inside);
            lock(&painter, pos2(chip.min.x + 9.0, chip.center().y), v.text_color());
            painter.text(pos2(chip.min.x + 18.0, chip.center().y), Align2::LEFT_CENTER, &b.author, font, v.text_color());
            let hit = chip.union(Rect::from_two_pos(a - vec2(3.0, 0.0), z + vec2(3.0, 0.0)));
            let resp = ui.interact(hit, ui.scope_id().with(("authorBlock", i, placed.page)), Sense::hover());
            let label = name(b);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, false, &label));
            resp.on_hover_text(tip(b));
        }
    }
}

/// A small padlock centred at `c`.
fn lock(painter: &egui::Painter, c: Pos2, colour: egui::Color32) {
    let body = Rect::from_center_size(c + vec2(0.0, 2.0), vec2(8.0, 6.0));
    painter.rect_filled(body, 1.0, colour);
    let r = 2.6;
    let top = body.min.y;
    let pts: Vec<Pos2> = (0..=8).map(|k| std::f32::consts::PI * k as f32 / 8.0).map(|t| pos2(c.x - r * t.cos(), top - r * t.sin())).collect();
    painter.add(egui::Shape::line(pts, Stroke::new(1.4, colour)));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The marker names whose block it is, and its tip tells another author who can change it.
    #[test]
    fn the_marker_says_whose_block_it_is() {
        let b = AuthorBlock {
            id: 0,
            author: "Ada".into(),
            mine: false,
            story: wordcraft_doc::StoryRef::Body,
            first: wordcraft_doc::Path::top(0),
            last: wordcraft_doc::Path::top(0),
        };
        assert!(name(&b).starts_with("Ada"), "the name starts with the label shown: {}", name(&b));
        assert!(tip(&b).contains("Ada"));
        let mine = AuthorBlock { mine: true, ..b };
        assert!(!tip(&mine).contains("Ada"), "your own block speaks to you");
    }
}
