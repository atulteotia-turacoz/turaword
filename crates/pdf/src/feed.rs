//! Envelope feed for printing: how an envelope page goes onto the paper a printer feeds
//! (Envelope Options › Printing Options).
//!
//! A horizontal feed keeps the envelope lying across, as laid out; a vertical one stands it up, a
//! quarter turn clockwise or anticlockwise. Left, centre and right put it at that side of the
//! feed path: the printed page is as wide as the path (the short edge of the print job's paper,
//! or the envelope itself without one) and as tall as the envelope, so the envelope sits where
//! it goes into the tray. Face up or face down is the printer's business: a PDF can't say which
//! side of the sheet a page goes on, so it is not applied here.

use wordcraft_doc::{EnvelopeFeed, FeedMethod};

/// A quarter turn of a page's content on its paper.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Turn {
    #[default]
    None,
    Clockwise,
    Anticlockwise,
}

/// Where one page's content goes on its printed page: the PDF page is `paper_w` × `paper_h`
/// points, and the content, turned by `turn`, has its top-left corner at (`x`, `y`) on it.
/// Printing only; the page is laid out and shown on screen as it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub paper_w: f32,
    pub paper_h: f32,
    pub turn: Turn,
    pub x: f32,
    pub y: f32,
}

impl Placement {
    /// The placement of a `w` × `h` envelope page fed as `feed`, on a feed path as wide as the
    /// short edge of `paper` (width, height in points) or, without one, as the envelope.
    /// `None` for sizes that aren't positive and finite.
    pub fn envelope(feed: &EnvelopeFeed, w: f32, h: f32, paper: Option<(f32, f32)>) -> Option<Placement> {
        let good = |v: f32| v.is_finite() && v > 0.0;
        if !good(w) || !good(h) || paper.is_some_and(|(pw, ph)| !good(pw) || !good(ph)) {
            return None;
        }
        let turn = match (feed.method.vertical(), feed.clockwise) {
            (false, _) => Turn::None,
            (true, true) => Turn::Clockwise,
            (true, false) => Turn::Anticlockwise,
        };
        let (box_w, box_h) = if turn == Turn::None { (w, h) } else { (h, w) };
        let path = paper.map_or(box_w, |(pw, ph)| pw.min(ph));
        let paper_w = path.max(box_w);
        let x = match feed.method {
            FeedMethod::HorizontalLeft | FeedMethod::VerticalLeft => 0.0,
            FeedMethod::HorizontalCenter | FeedMethod::VerticalCenter => (paper_w - box_w) / 2.0,
            FeedMethod::HorizontalRight | FeedMethod::VerticalRight => paper_w - box_w,
        };
        Some(Placement { paper_w, paper_h: box_h, turn, x, y: 0.0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(method: FeedMethod, clockwise: bool) -> EnvelopeFeed {
        EnvelopeFeed { method, face_down: false, clockwise }
    }

    /// Standing feeds turn the envelope the way the flag says; lying ones don't; hostile sizes place nothing.
    #[test]
    fn standing_feeds_turn_and_lying_ones_do_not() {
        let at = |m, c| Placement::envelope(&feed(m, c), 684.0, 297.0, Some((612.0, 792.0)));
        assert_eq!(at(FeedMethod::HorizontalCenter, true).map(|p| p.turn), Some(Turn::None));
        assert_eq!(at(FeedMethod::VerticalCenter, true).map(|p| p.turn), Some(Turn::Clockwise));
        assert_eq!(at(FeedMethod::VerticalCenter, false).map(|p| p.turn), Some(Turn::Anticlockwise));
        for (w, h) in [(f32::NAN, 297.0), (684.0, 0.0), (-1.0, 297.0), (f32::INFINITY, 297.0)] {
            assert!(Placement::envelope(&feed(FeedMethod::VerticalLeft, false), w, h, None).is_none());
        }
        assert!(Placement::envelope(&feed(FeedMethod::VerticalLeft, false), 684.0, 297.0, Some((f32::NAN, 792.0))).is_none());
    }

    /// Left, centre and right move the envelope across a wider feed path, and it stays on the paper.
    #[test]
    fn the_side_of_the_tray_moves_the_envelope_along_the_path() {
        let x = |m| Placement::envelope(&feed(m, false), 684.0, 297.0, Some((612.0, 792.0))).map(|p| (p.x, p.paper_w));
        let (Some((left, w)), Some((centre, _)), Some((right, _))) =
            (x(FeedMethod::VerticalLeft), x(FeedMethod::VerticalCenter), x(FeedMethod::VerticalRight))
        else {
            panic!("placed")
        };
        assert!(left < centre && centre < right);
        assert!(right + 297.0 <= w + 0.01, "the right edge of the envelope is on the paper");
        // Without a paper the path is the envelope: every side is the same place.
        let own = |m| Placement::envelope(&feed(m, false), 684.0, 297.0, None).map(|p| p.x);
        assert_eq!(own(FeedMethod::HorizontalLeft), own(FeedMethod::HorizontalRight));
    }
}
