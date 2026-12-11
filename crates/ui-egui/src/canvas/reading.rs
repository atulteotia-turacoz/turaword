use super::{DocLayout, PX_PER_PT, Placed, Pos, StoryRef};

/// How long a window size must hold still before a layout size follows it (seconds).
pub(super) const RESIZE_SETTLE: f64 = 0.16;

/// A layout size that follows the window: the last viewport seen and when it last changed, so a window drag reflows
/// once it settles, not per frame.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Settle {
    viewport: Option<egui::Vec2>,
    resized_at: f64,
}

impl Settle {
    /// Notes this frame's viewport `size` at time `now`. Returns whether a layout size that `changed` should be
    /// applied now: at once when entering or `forced`, otherwise only after the viewport has held still.
    pub(super) fn apply(&mut self, size: egui::Vec2, now: f64, changed: bool, forced: bool) -> bool {
        let entering = self.viewport.is_none();
        if self.viewport.is_none_or(|v| (v - size).length_sq() > 0.5) {
            self.viewport = Some(size);
            self.resized_at = now;
        }
        changed && (entering || forced || now - self.resized_at >= RESIZE_SETTLE)
    }

    /// The view was left: the next visit applies at once.
    pub(super) fn leave(&mut self) {
        self.viewport = None;
    }
}

/// Web Layout's text width in points for a work area `avail_px` wide at `scale`: the whole width,
/// clamped to what the layout accepts so a tiny or huge window never gives zero or a giant page.
pub(super) fn web_layout_width(avail_px: f32, scale: f32) -> f32 {
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { PX_PER_PT };
    let w = avail_px / scale;
    if w.is_finite() { w.clamp(144.0, 20_000.0) } else { 800.0 }
}

/// Text at the start of a reading page. Unlike the editing caret, this records what the reader
/// can currently see, even when the caret is elsewhere in the document.
pub(super) fn reading_page_start(layout: &DocLayout, page: usize) -> Option<Pos> {
    let p = layout.pages.get(page)?;
    p.items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { story: StoryRef::Body, path, para, l0, .. } => Some(Pos::new(StoryRef::Body, path.clone(), para.lines.get(*l0)?.start)),
            _ => None,
        })
        .or_else(|| Some(Pos::body(p.first_block, 0)))
}

/// Resolve a reading anchor after page breaks change. Preserves the first visible text instead
/// of jumping to the editing caret (which may be thousands of columns away).
pub(super) fn reading_anchor_page(layout: &DocLayout, anchor: &Pos) -> Option<usize> {
    layout.caret_on(anchor, 0).map(|c| c.page)
}

/// Read Mode's Paper Layout: the zoom that fits a `page` (width and height in points) into `room` with a `gap` around
/// it, at `base` screen points per point at zoom 1, and the part of `room` to show the pages in, so the reading view
/// shows one page or, when two fit side by side, two (never more: a wider window gets wider margins).
pub(super) fn paper_fit(room: egui::Rect, page: (f32, f32), gap: f32, base: f32) -> (f32, egui::Rect) {
    let (w, h) = page;
    let gap = if gap.is_finite() { gap.max(0.0) } else { 0.0 };
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 && base.is_finite() && base > 0.0) || !room.is_finite() {
        return (1.0, room);
    }
    let tall = (room.height() - 2.0 * gap).max(1.0) / (h * base);
    let wide = (room.width() - 2.0 * gap).max(1.0) / (w * base);
    let zoom = tall.min(wide).clamp(0.05, 4.0);
    // Three whole pages fit in a room `3 · step + gap` wide, less the view's few points of tolerance: keep the room
    // short of that.
    let step = w * base * zoom + gap;
    let most = 3.0 * (step - 4.0) + gap - 1.0;
    let width = room.width().min(most).max(0.0);
    let shown = egui::Rect::from_center_size(room.center(), egui::vec2(width, room.height()));
    (zoom, shown)
}

/// How many printed pages Paper Layout shows side by side in `shown` (from [`paper_fit`]) for pages `page_w` screen
/// points wide with `gap` between them: the whole pages the reading view fits, one or two.
pub(super) fn paper_spread(shown: egui::Rect, page_w: f32, gap: f32, scale: f32) -> usize {
    if !(page_w.is_finite() && page_w > 0.0) {
        return 1;
    }
    let viewport = craft::pages::ui::reading::reading_viewport(shown, page_w, gap, scale);
    let across = ((viewport.width() - gap) / (page_w + gap)).round();
    if across.is_finite() { (across as usize).clamp(1, 2) } else { 1 }
}

/// Paper Layout with `spread` pages side by side turns a whole spread, as Word does: the reading view and its page
/// row turn one page at a time, from `before` to `after`, and this scales that turn to `spread` pages and starts the
/// result on a spread's first page, within `count` pages. Home and End, which jump to an end, land on the first or
/// last spread.
pub(super) fn spread_turn(before: usize, after: usize, spread: usize, count: usize) -> usize {
    let spread = spread.max(1);
    let last = count.saturating_sub(1);
    let by = after as i64 - before as i64;
    let to = (before as i64 + by * spread as i64).clamp(0, last as i64) as usize;
    to - to % spread
}
