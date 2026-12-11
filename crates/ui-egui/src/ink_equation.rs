//! Insert › Equation › Ink Equation and Draw › Ink to Math: the Math Input box. The person writes the equation
//! with the mouse or a pen in the drawing area (Write, Erase and Clear), and types or corrects it in linear format
//! below; the preview shows the equation that will go in. Insert runs `insert.inkEquation` (or, for lasso-selected
//! ink, `draw.inkToMath`) with the text, so the result is a real equation. Reading the handwriting is a handwriting
//! add-in's job ([`wordcraft_engine::cmd::ink_math::recognize`]); without one the box says so and the text is typed.

use craft::ui::buttons::{Button, ToggleButton};
use craft::ui::contract::{Bind, Show as _, ShowContainer as _, clicked};
use craft::ui::display::{Picture, Text};
use craft::ui::layout_components::Row;
use craft::ui::list::ThumbAspect;
use craft::ui::patterns::form_dialogs::FormCx;
use craft::ui::runtime::env::Label;
use craft::ui::text::TextField;
use egui::{Pos2, Sense, Stroke, StrokeKind, Ui, Vec2};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use wordcraft_doc::math::parse_linear;
use wordcraft_engine::cmd::ink_math::{MAX_STROKE_POINTS, MAX_STROKES, Strokes, recognize, strokes_param};

use crate::WordApp;
use crate::dialogs::host::{Asks, WordForm, captioned, open_form};
use crate::previews::{MathSource, math_key, math_painter, math_thumbnails};

/// The drawing area's size, points.
const AREA: Vec2 = Vec2::new(560.0, 220.0);
/// How near a stroke the eraser must pass to take it, points.
const ERASE_REACH: f32 = 6.0;
/// The gap kept around ink brought in from the page, points.
const MARGIN: f32 = 16.0;

/// Opens the Math Input box for a `{"open": "inkEquation"}` request: empty, or with the lasso-selected strokes it
/// carries (Ink to Math), fitted into the drawing area.
pub(crate) fn open(app: &mut WordApp, req: &Value) {
    let strokes = strokes_param(req).ok().flatten().unwrap_or_default();
    let from_lasso = req.get("fromLasso").and_then(Value::as_bool).unwrap_or(false);
    let form = InkEquationForm { strokes: fit(strokes, AREA), from_lasso, ..Default::default() };
    open_form(app, None, form);
}

/// `strokes` moved and scaled to fit an `area`, keeping their shape.
fn fit(strokes: Strokes, area: Vec2) -> Strokes {
    let pts = strokes.iter().flatten();
    let (mut x0, mut y0, mut x1, mut y1) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for [x, y] in pts {
        (x0, y0, x1, y1) = (x0.min(*x), y0.min(*y), x1.max(*x), y1.max(*y));
    }
    if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
        return strokes;
    }
    let (w, h) = ((x1 - x0).max(1.0), (y1 - y0).max(1.0));
    let k = ((area.x - 2.0 * MARGIN) / w).min((area.y - 2.0 * MARGIN) / h).min(4.0);
    let (ox, oy) = ((area.x - w * k) / 2.0, (area.y - h * k) / 2.0);
    strokes.into_iter().map(|s| s.into_iter().map(|[x, y]| [ox + (x - x0) * k, oy + (y - y0) * k]).collect()).collect()
}

/// Distance from `p` to the segment `a`–`b`.
fn to_segment(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
    let (cx, cy) = (a[0] + t * dx - p[0], a[1] + t * dy - p[1]);
    (cx * cx + cy * cy).sqrt()
}

/// Does the stroke pass within `reach` of `p`?
fn touches(stroke: &[[f32; 2]], p: [f32; 2], reach: f32) -> bool {
    match stroke {
        [] => false,
        [only] => to_segment(p, *only, *only) <= reach,
        _ => stroke.windows(2).any(|w| to_segment(p, w[0], w[1]) <= reach),
    }
}

/// The Math Input box: the strokes written, the tool, and the equation in linear format.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct InkEquationForm {
    /// The strokes, in the drawing area's points.
    pub(crate) strokes: Strokes,
    /// Erase is the tool (else Write).
    pub(crate) erase: bool,
    /// The equation in linear format, as recognised or typed.
    pub(crate) text: String,
    /// The strokes are the lasso-selected ink on the page, which Insert replaces.
    pub(crate) from_lasso: bool,
    /// The stroke being written.
    #[serde(skip)]
    current: Option<Vec<[f32; 2]>>,
    /// The strokes the recogniser last read, and what it said when it read nothing.
    #[serde(skip)]
    read_for: Option<Strokes>,
    #[serde(skip)]
    note: Option<String>,
    /// The text the recogniser last gave, so a correction typed over it is kept.
    #[serde(skip)]
    recognised: Option<String>,
}

impl InkEquationForm {
    /// What the handwriting add-in reads in the strokes, when they changed: the text unless the person typed their
    /// own, or why nothing was read.
    pub(crate) fn read(&mut self, app: &WordApp) {
        if self.read_for.as_ref() == Some(&self.strokes) {
            return;
        }
        self.read_for = Some(self.strokes.clone());
        if self.strokes.is_empty() {
            self.note = None;
            return;
        }
        match recognize(&app.session, &self.strokes) {
            Some(Ok(t)) => {
                self.note = None;
                if self.text.trim().is_empty() || self.recognised.as_deref() == Some(self.text.as_str()) {
                    self.text = t.clone();
                }
                self.recognised = Some(t);
            }
            Some(Err(why)) => self.note = Some(why),
            None => {
                self.note = Some(
                    tl!("Handwriting recognition needs a handwriting add-in (Insert › Get Add-ins). Type the equation in the box below.").to_string(),
                )
            }
        }
    }

    /// The drawing area: a drag writes a stroke, or with Erase takes away the strokes it passes over.
    fn area(&mut self, ui: &mut Ui) {
        let (rect, resp) = ui.allocate_exact_size(AREA, Sense::drag());
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Canvas,
                true,
                if self.erase { tl!("Drag over strokes to erase them") } else { tl!("Write the equation here with the mouse or a pen") },
            )
        });
        let local = |p: Pos2| [(p.x - rect.min.x).clamp(0.0, AREA.x), (p.y - rect.min.y).clamp(0.0, AREA.y)];
        if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.drag_started()) {
            let at = local(p);
            if self.erase {
                self.strokes.retain(|s| !touches(s, at, ERASE_REACH));
            } else if self.strokes.len() < MAX_STROKES {
                let stroke = self.current.get_or_insert_with(Vec::new);
                if stroke.len() < MAX_STROKE_POINTS && stroke.last() != Some(&at) {
                    stroke.push(at);
                }
            }
        }
        if resp.drag_stopped()
            && let Some(stroke) = self.current.take().filter(|s| !s.is_empty())
        {
            self.strokes.push(stroke);
        }
        let v = ui.visuals();
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 2.0, v.extreme_bg_color);
        painter.rect_stroke(rect, 2.0, v.widgets.noninteractive.bg_stroke, StrokeKind::Inside);
        let pen = Stroke::new(2.0, v.text_color());
        for s in self.strokes.iter().chain(self.current.iter()) {
            let pts: Vec<Pos2> = s.iter().map(|[x, y]| rect.min + Vec2::new(*x, *y)).collect();
            match pts.as_slice() {
                [one] => {
                    painter.circle_filled(*one, 1.5, pen.color);
                }
                _ => {
                    painter.add(egui::Shape::line(pts, pen));
                }
            }
        }
    }
}

impl WordForm for InkEquationForm {
    fn key(&self) -> &'static str {
        "inkEquation"
    }

    fn title(&self) -> Label {
        tl!("Math Input").into()
    }

    fn ok_label(&self) -> Option<Label> {
        Some(tl!("Insert").into())
    }

    fn prepare(&mut self, app: &WordApp) {
        self.read(app);
    }

    fn body(&mut self, ui: &mut Ui, _cx: &mut FormCx<'_, '_>, _asks: &mut Vec<Asks>) -> bool {
        Row::new().show(ui, |ui, _| {
            if ToggleButton::new(tl!("Write").to_string(), Bind::given(!self.erase)).show(ui).response.clicked() {
                self.erase = false;
            }
            if ToggleButton::new(tl!("Erase").to_string(), Bind::given(self.erase)).show(ui).response.clicked() {
                self.erase = true;
            }
            if clicked(&Button::new(Label::from(tl!("Clear"))).show(ui)) {
                self.strokes.clear();
                self.current = None;
            }
        });
        self.area(ui);
        if let Some(note) = &self.note {
            Text::new(Label::from(note.clone())).show(ui);
        }
        captioned(ui, tl!("Equation (linear format):"), |name, ui| TextField::new(name, Bind::bound(&mut self.text)).show(ui));
        let linear = self.text.trim().to_string();
        let thumbs = math_thumbnails(ui.ctx());
        let source = MathSource::new(parse_linear(&linear), true, 18.0, [6, 1], ui.visuals().text_color());
        let key = math_key(&format!("inkEquation:{linear}"));
        captioned(ui, tl!("Preview"), |name, ui| Picture::painter(name, ThumbAspect::new(6, 1), math_painter(key, &thumbs, &source)).show(ui));
        !linear.is_empty()
    }

    fn commands(&self) -> Vec<(String, Value)> {
        let text = self.text.trim();
        if text.is_empty() {
            return Vec::new();
        }
        if self.from_lasso {
            vec![("draw.inkToMath".to_string(), json!({"text": text}))]
        } else {
            vec![("insert.inkEquation".to_string(), json!({"text": text, "strokes": self.strokes}))]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ink brought in from the page fits inside the drawing area, keeping its shape.
    #[test]
    fn page_ink_fits_the_drawing_area() {
        let strokes = vec![vec![[1000.0, 2000.0], [3000.0, 2500.0]], vec![[1500.0, 2200.0]]];
        let fitted = fit(strokes, AREA);
        for [x, y] in fitted.iter().flatten() {
            assert!((0.0..=AREA.x).contains(x) && (0.0..=AREA.y).contains(y), "inside: {x}, {y}");
        }
        let [a, b] = [fitted[0][0], fitted[0][1]];
        assert!((b[0] - a[0]) > 3.0 * (b[1] - a[1]), "still four times wider than it is high: {fitted:?}");
    }

    /// The eraser takes the strokes it passes near and leaves the rest.
    #[test]
    fn the_eraser_takes_only_strokes_it_touches() {
        let near = vec![[0.0, 0.0], [100.0, 0.0]];
        assert!(touches(&near, [50.0, 3.0], ERASE_REACH));
        assert!(!touches(&near, [50.0, 30.0], ERASE_REACH));
        assert!(touches(&[[10.0, 10.0]], [12.0, 11.0], ERASE_REACH), "a dot is erasable");
    }

    /// Without a handwriting add-in the box says so and keeps what was typed; Insert inserts the typed text as a
    /// real equation, through the engine command.
    #[test]
    fn typed_text_goes_in_and_the_missing_recogniser_is_said() {
        let mut app = WordApp::new(wordcraft_engine::Session::new(wordcraft_doc::Document::new()), crate::Services::default());
        let mut form = InkEquationForm { strokes: vec![vec![[10.0, 10.0], [40.0, 40.0]]], text: "a^2+b^2=c^2".into(), ..Default::default() };
        form.read(&app);
        assert!(form.note.as_deref().is_some_and(|n| n.contains("add-in")), "{:?}", form.note);
        assert_eq!(form.text, "a^2+b^2=c^2", "the typed text stays");
        for (id, params) in form.commands() {
            app.session.run(&id, &params).unwrap();
        }
        let eqs = app.session.doc.body.iter().filter_map(|b| b.as_para()).flat_map(|p| p.objects.iter());
        assert_eq!(eqs.filter(|o| matches!(o, wordcraft_doc::para::InlineObject::Equation { .. })).count(), 1);
        assert!(InkEquationForm::default().commands().is_empty(), "nothing typed: nothing to insert");
    }
}
