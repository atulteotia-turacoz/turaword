//! Insert › Screenshot: a short countdown (time to bring the window to capture to the front), a capture of the main
//! screen, then the Screen Clipping dialog: the capture, where a drag (or the X, Y, Width and Height fields) marks the
//! part to keep. Insert puts that part in through `insert.screenshot`; Insert Whole Screen keeps all of it.

use std::sync::Arc;

use craft::ui::contract::{Bind, Show as _};
use craft::ui::patterns::form_dialogs::FormCx;
use craft::ui::runtime::env::Label;
use craft::ui::sections::{DialogRole, FooterButton};
use craft::ui::text::NumberField;
use egui::{Color32, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::WordApp;
use crate::dialogs::host::{Asks, WordForm, labelled, open_form};

/// Seconds between Screenshot and the capture.
pub(crate) const COUNTDOWN: f64 = 3.0;
/// The capture's largest size in the dialog, points.
const VIEW: Vec2 = Vec2::new(880.0, 520.0);

/// A screenshot on its way: counting down, then capturing on the framework's worker.
pub(crate) enum Job {
    Counting {
        since: Option<f64>,
    },
    #[cfg(not(target_arch = "wasm32"))]
    Capturing(craft::platform::screen::CaptureHandle),
}

impl WordApp {
    /// Insert › Screenshot without a capture given: start the countdown.
    pub(crate) fn start_screenshot(&mut self) {
        #[cfg(target_arch = "wasm32")]
        self.status(tl!("Screenshots aren't available in the browser: insert a saved screenshot with Insert › Pictures."));
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.screenshot = Some(Job::Counting { since: None });
        }
    }
}

/// One frame of a screenshot on its way: the countdown in the status bar, the capture, and the Screen Clipping dialog
/// when it is in.
pub(crate) fn tick(app: &mut WordApp, ctx: &egui::Context) {
    let Some(job) = app.screenshot.take() else { return };
    let now = ctx.input(|i| i.time);
    match job {
        Job::Counting { since } => {
            let since = since.unwrap_or(now);
            let left = COUNTDOWN - (now - since);
            if left > 0.0 {
                app.status(tl!("Capturing the screen in {n}…").replace("{n}", &format!("{}", left.ceil() as u32)));
                app.screenshot = Some(Job::Counting { since: Some(since) });
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                return;
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                let repaint = ctx.clone();
                let wake = craft::host::Wake::new(move || repaint.request_repaint());
                app.screenshot = Some(Job::Capturing(craft::platform::screen::capture(ctx.pixels_per_point(), wake)));
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        Job::Capturing(handle) => {
            use craft::platform::screen::{Capture, ScreenError};
            let Some(result) = handle.try_take() else {
                app.screenshot = Some(Job::Capturing(handle));
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
                return;
            };
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            match result {
                Ok(Capture::Images(images)) => match images.into_iter().next() {
                    Some(img) => {
                        open_clipping(app, Shot::new(img.size[0], img.size[1], img.rgba));
                    }
                    None => app.status(tl!("No screen to capture.")),
                },
                Ok(Capture::Color(_)) => app.status(tl!("This desktop lets apps read only one colour from the screen, not a picture of it.")),
                Err(ScreenError::Denied) => {
                    app.status_long(tl!("TuraWord needs permission to record the screen: allow it in the system's privacy settings, then try again."))
                }
                Err(ScreenError::Unsupported) => app.status(tl!("Screenshots aren't available on this desktop.")),
                Err(ScreenError::Cancelled) => {}
                Err(ScreenError::Failed(why)) => app.status_long(tl!("The screen couldn't be captured: {why}").replace("{why}", &why)),
            }
        }
    }
}

/// Opens Screen Clipping on a capture.
pub(crate) fn open_clipping(app: &mut WordApp, shot: Shot) -> craft::ui::dialog::DialogId {
    let (w, h) = (shot.w, shot.h);
    open_form(app, None, ClipForm { shot: Some(shot), part: [0, 0, w, h], dragged: None })
}

/// A capture: straight RGBA, row-major.
#[derive(Clone)]
pub(crate) struct Shot {
    w: u32,
    h: u32,
    rgba: Arc<Vec<u8>>,
    texture: Option<egui::TextureHandle>,
}

impl Shot {
    pub(crate) fn new(w: u32, h: u32, rgba: Arc<Vec<u8>>) -> Shot {
        Shot { w, h, rgba, texture: None }
    }

    fn png(&self, part: [u32; 4]) -> Option<Value> {
        let img = image::RgbaImage::from_raw(self.w, self.h, self.rgba.to_vec())?;
        let png = wordcraft_geom::picture::encode_format(&image::DynamicImage::ImageRgba8(img), image::ImageFormat::Png).ok()?;
        let data = wordcraft_engine::cmd::insert::base64_encode(&png);
        let [x, y, w, h] = part;
        Some(if part == [0, 0, self.w, self.h] {
            json!({"data": data})
        } else {
            json!({"data": data, "crop": {"x": x, "y": y, "width": w, "height": h}})
        })
    }
}

impl PartialEq for Shot {
    fn eq(&self, other: &Shot) -> bool {
        Arc::ptr_eq(&self.rgba, &other.rgba)
    }
}

impl std::fmt::Debug for Shot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Shot({} × {})", self.w, self.h)
    }
}

/// The Screen Clipping dialog: the capture and the part of it to keep, in the capture's pixels.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct ClipForm {
    #[serde(skip)]
    pub(crate) shot: Option<Shot>,
    /// x, y, width, height.
    pub(crate) part: [u32; 4],
    /// Where a drag started, in capture pixels.
    #[serde(skip)]
    dragged: Option<[f32; 2]>,
}

impl ClipForm {
    fn size(&self) -> (u32, u32) {
        self.shot.as_ref().map_or((1, 1), |s| (s.w, s.h))
    }

    /// The part, kept inside the capture and at least a pixel.
    fn clamp(&mut self) {
        let (w, h) = self.size();
        let [x, y, pw, ph] = self.part;
        let x = x.min(w - 1);
        let y = y.min(h - 1);
        self.part = [x, y, pw.clamp(1, w - x), ph.clamp(1, h - y)];
    }

    fn picture(&mut self, ui: &mut Ui) {
        let Some(shot) = self.shot.as_mut() else { return };
        let (w, h) = (shot.w, shot.h);
        let k = (VIEW.x / w as f32).min(VIEW.y / h as f32).min(1.0);
        let size = Vec2::new(w as f32 * k, h as f32 * k);
        let tex = shot
            .texture
            .get_or_insert_with(|| {
                // The preview is drawn at most VIEW across, and a screen can be larger than the
                // GPU's biggest texture: upload a copy scaled down to fit both.
                let limit = ui.ctx().input(|i| i.max_texture_side).max(1) as f32;
                let img = preview_image(w, h, &shot.rgba, limit.min(VIEW.x.max(VIEW.y) * 2.0) as u32);
                ui.ctx().load_texture("wordcraft.screenClipping", img, egui::TextureOptions::LINEAR)
            })
            .clone();
        let (rect, resp) = ui.allocate_exact_size(size, Sense::drag());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Canvas, true, tl!("Drag to choose the part of the screen to keep")));
        let to_px = |p: Pos2| [((p.x - rect.min.x) / k).clamp(0.0, w as f32), ((p.y - rect.min.y) / k).clamp(0.0, h as f32)];
        if resp.drag_started()
            && let Some(p) = resp.interact_pointer_pos()
        {
            self.dragged = Some(to_px(p));
        }
        if let (Some(a), Some(p)) = (self.dragged, resp.interact_pointer_pos())
            && resp.dragged()
        {
            let b = to_px(p);
            let (x0, y0) = (a[0].min(b[0]), a[1].min(b[1]));
            self.part = [x0 as u32, y0 as u32, ((a[0] - b[0]).abs() as u32).max(1), ((a[1] - b[1]).abs() as u32).max(1)];
        }
        if resp.drag_stopped() {
            self.dragged = None;
        }
        self.clamp();
        let painter = ui.painter_at(rect);
        painter.image(tex.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        let [x, y, pw, ph] = self.part;
        let keep = Rect::from_min_size(rect.min + Vec2::new(x as f32 * k, y as f32 * k), Vec2::new(pw as f32 * k, ph as f32 * k));
        // The rest dimmed, as the screen is while clipping; the part kept outlined.
        let dim = ui.visuals().extreme_bg_color.gamma_multiply(0.6);
        for r in [
            Rect::from_min_max(rect.min, Pos2::new(rect.max.x, keep.min.y)),
            Rect::from_min_max(Pos2::new(rect.min.x, keep.max.y), rect.max),
            Rect::from_min_max(Pos2::new(rect.min.x, keep.min.y), Pos2::new(keep.min.x, keep.max.y)),
            Rect::from_min_max(Pos2::new(keep.max.x, keep.min.y), Pos2::new(rect.max.x, keep.max.y)),
        ] {
            painter.rect_filled(r, 0.0, dim);
        }
        painter.rect_stroke(keep, 0.0, Stroke::new(2.0, ui.visuals().selection.stroke.color), StrokeKind::Inside);
    }
}

impl WordForm for ClipForm {
    fn key(&self) -> &'static str {
        "screenClipping"
    }

    fn title(&self) -> Label {
        tl!("Screen Clipping").into()
    }

    fn ok_label(&self) -> Option<Label> {
        Some(tl!("Insert").into())
    }

    fn body(&mut self, ui: &mut Ui, _cx: &mut FormCx<'_, '_>, _asks: &mut Vec<Asks>) -> bool {
        if self.shot.is_none() {
            return false;
        }
        self.picture(ui);
        let (w, h) = self.size();
        ui.horizontal(|ui| {
            for (i, label, max) in [(0, tl!("X:"), w - 1), (1, tl!("Y:"), h - 1), (2, tl!("Width:"), w), (3, tl!("Height:"), h)] {
                let shown = Some(f64::from(self.part[i]));
                if let Some(Some(v)) = labelled(ui, label, |name, ui| NumberField::new(name, Bind::given(shown)).range(0.0..=f64::from(max)).show(ui))
                    .and_then(|o| o.value().copied())
                {
                    self.part[i] = v.max(0.0) as u32;
                }
            }
        });
        self.clamp();
        true
    }

    fn commands(&self) -> Vec<(String, Value)> {
        self.shot.as_ref().and_then(|s| s.png(self.part)).map(|v| vec![("insert.screenshot".to_string(), v)]).unwrap_or_default()
    }

    fn extra_buttons(&self) -> Vec<FooterButton> {
        vec![FooterButton::new(Label::from(tl!("Insert Whole Screen").to_string()), DialogRole::Other)]
    }

    fn extra(&mut self, _at: usize) -> Vec<(String, Value)> {
        let (w, h) = self.size();
        self.shot.as_ref().and_then(|s| s.png([0, 0, w, h])).map(|v| vec![("insert.screenshot".to_string(), v)]).unwrap_or_default()
    }
}

/// `rgba` (`w`×`h`) as an image no side of which is longer than `max`: every `step`-th pixel when
/// it is larger, which is enough for a preview the user drags over.
fn preview_image(w: u32, h: u32, rgba: &[u8], max: u32) -> egui::ColorImage {
    let step = w.max(h).div_ceil(max.max(1)).max(1);
    if step == 1 {
        return egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba);
    }
    let (pw, ph) = (w.div_ceil(step), h.div_ceil(step));
    let mut out = Vec::with_capacity((pw * ph * 4) as usize);
    for y in (0..h).step_by(step as usize) {
        for x in (0..w).step_by(step as usize) {
            let i = ((y * w + x) * 4) as usize;
            out.extend_from_slice(rgba.get(i..i + 4).unwrap_or(&[0, 0, 0, 0]));
        }
    }
    egui::ColorImage::from_rgba_unmultiplied([pw as usize, ph as usize], &out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A screen larger than the GPU's biggest texture still previews: the copy uploaded fits.
    #[test]
    fn a_large_screen_previews_within_the_texture_limit() {
        let (w, h) = (2880, 1800);
        let img = preview_image(w, h, &vec![9; (w * h * 4) as usize], 2048);
        assert!(img.size[0] <= 2048 && img.size[1] <= 2048, "{:?}", img.size);
        assert!(img.size[0] > img.size[1], "keeps the shape: {:?}", img.size);
        let small = preview_image(40, 30, &[9; 40 * 30 * 4], 2048);
        assert_eq!(small.size, [40, 30]);
    }

    /// Screen Clipping keeps the part marked, kept inside the capture; Insert Whole Screen keeps all of it.
    #[test]
    fn screen_clipping_inserts_the_part_marked() {
        let shot = Shot::new(40, 30, Arc::new(vec![128; 40 * 30 * 4]));
        let mut form = ClipForm { shot: Some(shot), part: [30, 20, 50, 50], dragged: None };
        form.clamp();
        assert!(form.part[0] + form.part[2] <= 40 && form.part[1] + form.part[3] <= 30, "inside the capture: {:?}", form.part);
        let mut app = WordApp::new(wordcraft_engine::Session::new(wordcraft_doc::Document::new()), crate::Services::default());
        for (id, params) in form.commands().into_iter().chain(form.extra(0)) {
            app.session.run(&id, &params).unwrap();
        }
        let mut sizes: Vec<(u32, u32)> =
            app.session.doc.media.values().filter_map(|b| image::load_from_memory(b).ok()).map(|i| (i.width(), i.height())).collect();
        sizes.sort();
        assert_eq!(sizes, vec![(10, 10), (40, 30)], "the clipping, then the whole screen");
    }
}
