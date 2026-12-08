use craft::ui::choice::{Checkbox, Radio, RadioGroup};
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::dialog::DialogId;
use craft::ui::display::Text;
use craft::ui::patterns::form_dialogs::FormCx;
use craft::ui::pickers::Select;
use craft::ui::runtime::env::Label;
use craft::ui::sections::{DialogRole, FooterButton, Section};
use craft::ui::text::{NumberField, TextField};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use wordcraft_engine::cmd::mailings::{ENVELOPE_SIZES, LABEL_PRODUCTS};
use wordcraft_geom::Region;

use crate::WordApp;
use crate::dialogs::host::{Asks, WordForm, labelled, open_form};

/// A length field in the interface unit for a length kept in points; `None` while it is left empty (the default).
fn length_field(ui: &mut egui::Ui, label: &'static str, pt: &mut Option<f32>, unit: wordcraft_geom::Unit, max_pt: f32, enabled: bool) {
    let per = unit.pt_per_unit();
    let shown = pt.map(|v| f64::from(v / per));
    let out = labelled(ui, label, |name, ui| {
        NumberField::new(name, Bind::given(shown))
            .unit_kind(crate::options::unit_kind(unit))
            .range(0.0..=f64::from(max_pt / per))
            .enabled(enabled)
            .show(ui)
    });
    if let Some(Some(v)) = out.and_then(|o| o.value().copied()) {
        *pt = Some((v as f32 * per).clamp(0.0, max_pt));
    }
}

/// Envelope Options for one address: its font, size and place from the envelope's left and top edges (points).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddressOptions {
    pub font: String,
    pub size: Option<f32>,
    pub left: Option<f32>,
    pub top: Option<f32>,
}

impl AddressOptions {
    fn params(&self) -> Value {
        let mut v = json!({});
        if !self.font.trim().is_empty() {
            v["font"] = json!(self.font.trim());
        }
        for (k, x) in [("size", self.size), ("left", self.left), ("top", self.top)] {
            if let Some(x) = x {
                v[k] = json!(x);
            }
        }
        v
    }

    fn show(&mut self, ui: &mut egui::Ui, unit: wordcraft_geom::Unit, enabled: bool) {
        labelled(ui, tl!("Font:"), |name, ui| TextField::new(name, Bind::bound(&mut self.font)).enabled(enabled).show(ui));
        let mut size = self.size.map(f64::from);
        if let Some(Some(v)) = labelled(ui, tl!("Size:"), |name, ui| {
            NumberField::new(name, Bind::given(size)).unit_kind(craft::ui::runtime::env::UnitKind::Points).range(4.0..=72.0).enabled(enabled).show(ui)
        })
        .and_then(|o| o.value().copied())
        {
            size = Some(v);
        }
        self.size = size.map(|s| s as f32);
        length_field(ui, tl!("From left:"), &mut self.left, unit, 1584.0, enabled);
        length_field(ui, tl!("From top:"), &mut self.top, unit, 1584.0, enabled);
    }
}

// ---------------------------------------------------------------------------------------------
// Envelopes

/// The Envelopes dialog's fields. `size` indexes [`ENVELOPE_SIZES`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvelopeForm {
    pub delivery: String,
    pub ret: String,
    pub omit_return: bool,
    pub size: usize,
    /// Envelope Options: where each address goes and in what font; left empty, the usual places.
    pub delivery_options: AddressOptions,
    pub return_options: AddressOptions,
    /// Printing Options: how the envelope goes into the printer, as the document last kept it (or the first method).
    pub feed: wordcraft_doc::EnvelopeFeed,
    /// The document kept a feed when the dialog opened: it is sent back even unchanged.
    #[serde(skip)]
    pub had_feed: bool,
    /// The document's region, whose decimal separator words the size labels.
    #[serde(skip)]
    pub region: Region,
    /// The interface's length unit, for the options' places.
    #[serde(skip)]
    pub unit: wordcraft_geom::Unit,
}

impl EnvelopeForm {
    /// The delivery address starts as the selected text (an address in the letter).
    pub fn read(app: &WordApp) -> EnvelopeForm {
        let sel = if app.session.sel.is_collapsed() { String::new() } else { app.session.selected_text() };
        EnvelopeForm {
            delivery: sel.trim().replace("\r\n", "\n").replace('\r', "\n"),
            ret: String::new(),
            omit_return: false,
            size: 0,
            delivery_options: AddressOptions::default(),
            return_options: AddressOptions::default(),
            feed: app.session.doc.settings.envelope_feed.unwrap_or_default(),
            had_feed: app.session.doc.settings.envelope_feed.is_some(),
            // PLAN: assumed `Session::region()` (`engine/src/session/query.rs:164`) gives a `Region` that is `Clone`.
            region: app.session.region().clone(),
            unit: app.session.units(),
        }
    }

    /// `mailings.envelopes` parameters; `add` puts the envelope at the start of this document.
    pub fn params(&self, add: bool) -> Value {
        let size = ENVELOPE_SIZES.get(self.size).map_or("Envelope #10", |s| s.0);
        let ret = if self.omit_return { "" } else { self.ret.as_str() };
        let mut v = json!({
            "delivery": self.delivery,
            "return": ret,
            "size": size,
            "add": add,
            "deliveryFormat": self.delivery_options.params(),
            "returnFormat": self.return_options.params(),
        });
        // A feed the document never had and nobody chose stays unset.
        if self.had_feed || self.feed != wordcraft_doc::EnvelopeFeed::default() {
            v["feed"] = json!({"method": self.feed.method.name(), "faceDown": self.feed.face_down, "clockwise": self.feed.clockwise});
        }
        v
    }
}

impl EnvelopeForm {
    /// Both buttons need a delivery address.
    fn ready(&self) -> bool {
        !self.delivery.trim().is_empty()
    }
}

impl WordForm for EnvelopeForm {
    fn key(&self) -> &'static str {
        "envelopes"
    }
    fn title(&self) -> Label {
        tl!("Envelopes").into()
    }
    fn ok_label(&self) -> Option<Label> {
        Some(tl!("Add to Document").into())
    }
    fn body(&mut self, ui: &mut egui::Ui, _cx: &mut FormCx<'_, '_>, _asks: &mut Vec<Asks>) -> bool {
        let sizes: Vec<Entry<usize>> =
            ENVELOPE_SIZES.iter().enumerate().map(|(i, (n, w, h))| Entry::new(i, envelope_label(n, *w, *h, &self.region))).collect();
        labelled(ui, tl!("Delivery address:"), |name, ui| TextField::new(name, Bind::bound(&mut self.delivery)).lines(4).show(ui));
        Checkbox::new(Bind::bound(&mut self.omit_return)).label(tl!("Omit")).show(ui);
        labelled(ui, tl!("Return address:"), |name, ui| {
            TextField::new(name, Bind::bound(&mut self.ret)).lines(3).enabled(!self.omit_return).show(ui)
        });
        labelled(ui, tl!("Envelope size:"), |name, ui| Select::new(name, Bind::bound(&mut self.size), &sizes).show(ui));
        // Envelope Options: each address's font and place; empty fields keep the usual ones.
        let unit = self.unit;
        Section::fixed(tl!("Delivery address options")).show(ui, |ui, _| self.delivery_options.show(ui, unit, true));
        let omit = self.omit_return;
        Section::fixed(tl!("Return address options")).show(ui, |ui, _| self.return_options.show(ui, unit, !omit));
        Section::fixed(tl!("Printing options")).show(ui, |ui, _| feed_options(ui, &mut self.feed));
        self.ready()
    }
    fn commands(&self) -> Vec<(String, Value)> {
        vec![("mailings.envelopes".into(), self.params(true))]
    }
    fn extra_buttons(&self) -> Vec<FooterButton> {
        vec![FooterButton::new(tl!("New Document"), DialogRole::Other).enabled(self.ready())]
    }
    fn extra(&mut self, _at: usize) -> Vec<(String, Value)> {
        vec![("mailings.envelopes".into(), self.params(false))]
    }
}

/// Envelope Options › Printing Options: where the envelope goes into the tray, which side up, and which way it is
/// turned. Kept with the document; printing applies the turn and the place on the paper but not the side up, which the
/// section says.
fn feed_options(ui: &mut egui::Ui, feed: &mut wordcraft_doc::EnvelopeFeed) {
    use wordcraft_doc::FeedMethod;
    let mut method = FeedMethod::ALL.iter().position(|m| *m == feed.method).unwrap_or(0);
    RadioGroup::new(tl!("Feed method"), Bind::bound(&mut method)).show(ui, |ui, _| {
        for (i, label) in [
            tl!("Lying across, at the left of the tray"),
            tl!("Lying across, in the middle of the tray"),
            tl!("Lying across, at the right of the tray"),
            tl!("Standing, at the left of the tray"),
            tl!("Standing, in the middle of the tray"),
            tl!("Standing, at the right of the tray"),
        ]
        .into_iter()
        .enumerate()
        {
            Radio::new(i).label(label).show(ui);
        }
    });
    feed.method = FeedMethod::ALL.get(method).copied().unwrap_or_default();
    let mut down = u8::from(feed.face_down);
    RadioGroup::new(tl!("Side up"), Bind::bound(&mut down)).show(ui, |ui, _| {
        Radio::new(0u8).label(tl!("Face up")).show(ui);
        Radio::new(1u8).label(tl!("Face down")).show(ui);
    });
    feed.face_down = down == 1;
    Checkbox::new(Bind::bound(&mut feed.clockwise)).label(tl!("Clockwise rotation")).show(ui);
    Text::new(
        tl!("Kept with the document. Printing turns a standing envelope and moves it to the left, middle or right of the paper. Face up or face down is not sent: set it in the printer's own settings.")
            .to_owned(),
    )
    .show(ui);
}

/// Opens Envelopes on the selected address.
pub(crate) fn open_envelopes(app: &mut WordApp, parent: Option<DialogId>) -> DialogId {
    let form = EnvelopeForm::read(app);
    open_form(app, parent, form)
}

/// `DL   110 × 220 mm` / `#10   4.13 × 9.5 in`: metric sizes in millimetres, the others in
/// inches. The pattern is translated (the unit's name, the order) and the numbers use the
/// region's decimal separator.
pub(crate) fn envelope_label(name: &str, w: f32, h: f32, region: &Region) -> String {
    let short = name.strip_prefix("Envelope ").unwrap_or(name);
    let (template, w, h) = if short.starts_with('#') || short == "Monarch" {
        let i = |pt: f32| ((pt / 72.0) * 100.0).round() / 100.0;
        (tl!("{name}   {height} × {width} in"), i(w), i(h))
    } else {
        let mm = |pt: f32| (pt * 25.4 / 72.0).round();
        (tl!("{name}   {height} × {width} mm"), mm(w), mm(h))
    };
    crate::i18n::fmt(template, &[("name", short), ("height", &with_decimal(h.to_string(), region)), ("width", &with_decimal(w.to_string(), region))])
}

/// A number written with `.` rewritten with the region's decimal separator (`2,625`).
fn with_decimal(n: String, region: &Region) -> String {
    let sep = region.decimal();
    if sep == '.' { n } else { n.replace('.', sep.encode_utf8(&mut [0; 4])) }
}

// ---------------------------------------------------------------------------------------------
// Labels

/// The Labels dialog's fields. `product` indexes [`LABEL_PRODUCTS`]; `row`/`col` count from 1.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabelsForm {
    pub text: String,
    pub product: usize,
    pub single: bool,
    pub row: usize,
    pub col: usize,
    /// One label per recipient (when a recipient list is loaded).
    pub recipients: bool,
    /// Label Options › Details: the measurements of a label of your own, used when `product` is past the list.
    pub custom: CustomLabel,
    /// The interface's length unit, for the custom measurements.
    #[serde(skip)]
    pub unit: wordcraft_geom::Unit,
    /// The document's region, whose decimal separator words the product labels.
    #[serde(skip)]
    pub region: Region,
    /// Whether a recipient list is loaded, so the per-recipient box shows.
    #[serde(skip)]
    pub has_recipients: bool,
}

impl LabelsForm {
    pub fn read(app: &WordApp) -> LabelsForm {
        let sel = if app.session.sel.is_collapsed() { String::new() } else { app.session.selected_text() };
        LabelsForm {
            text: sel.trim().replace("\r\n", "\n").replace('\r', "\n"),
            product: 0,
            single: false,
            row: 1,
            col: 1,
            recipients: !app.session.merge.rows.is_empty(),
            custom: CustomLabel::default(),
            unit: app.session.units(),
            region: app.session.region().clone(),
            has_recipients: !app.session.merge.rows.is_empty(),
        }
    }

    /// `mailings.labels` parameters.
    pub fn params(&self) -> Value {
        let mut v = match LABEL_PRODUCTS.get(self.product) {
            Some(p) => json!({"text": self.text, "product": p.id, "fromRecipients": self.recipients && !self.single}),
            None => json!({"text": self.text, "custom": self.custom.params(), "fromRecipients": self.recipients && !self.single}),
        };
        if self.single {
            v["single"] = json!({"row": self.row, "col": self.col});
        }
        v
    }
}

/// Label Options › Details: a label of your own, lengths in points.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomLabel {
    pub a4: bool,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub cols: usize,
    pub rows: usize,
    pub top: Option<f32>,
    pub side: Option<f32>,
    pub h_pitch: Option<f32>,
    pub v_pitch: Option<f32>,
}

impl Default for CustomLabel {
    /// 2 across and 5 down of 4" × 2" labels on Letter, half an inch from the top and side.
    fn default() -> Self {
        CustomLabel {
            a4: false,
            width: Some(288.0),
            height: Some(144.0),
            cols: 2,
            rows: 5,
            top: Some(36.0),
            side: Some(13.5),
            h_pitch: Some(297.0),
            v_pitch: Some(144.0),
        }
    }
}

impl CustomLabel {
    fn params(&self) -> Value {
        let n = |x: Option<f32>| x.unwrap_or(0.0);
        json!({
            "paper": if self.a4 { "A4" } else { "Letter" },
            "width": n(self.width),
            "height": n(self.height),
            "cols": self.cols,
            "rows": self.rows,
            "top": n(self.top),
            "side": n(self.side),
            "hPitch": self.h_pitch.unwrap_or(n(self.width)),
            "vPitch": self.v_pitch.unwrap_or(n(self.height)),
        })
    }

    /// Whether the labels fit their sheet, as `mailings.labels` checks it.
    fn fits(&self) -> bool {
        let (pw, ph) = if self.a4 { (595.3, 841.9) } else { (612.0, 792.0) };
        let (w, h) = (self.width.unwrap_or(0.0), self.height.unwrap_or(0.0));
        let (hp, vp) = (self.h_pitch.unwrap_or(w).max(w), self.v_pitch.unwrap_or(h).max(h));
        w >= 9.0
            && h >= 9.0
            && self.side.unwrap_or(0.0) + hp * (self.cols.max(1) - 1) as f32 + w <= pw + 0.5
            && self.top.unwrap_or(0.0) + vp * (self.rows.max(1) - 1) as f32 + h <= ph + 0.5
    }

    fn show(&mut self, ui: &mut egui::Ui, unit: wordcraft_geom::Unit) {
        let mut paper = u8::from(self.a4);
        RadioGroup::new(tl!("Page size"), Bind::bound(&mut paper)).show(ui, |ui, _| {
            Radio::new(0u8).label(tl!("Letter")).show(ui);
            Radio::new(1u8).label(tl!("A4")).show(ui);
        });
        self.a4 = paper == 1;
        for (label, slot) in [
            (tl!("Label width:"), &mut self.width),
            (tl!("Label height:"), &mut self.height),
            (tl!("Top margin:"), &mut self.top),
            (tl!("Side margin:"), &mut self.side),
            (tl!("Horizontal pitch:"), &mut self.h_pitch),
            (tl!("Vertical pitch:"), &mut self.v_pitch),
        ] {
            length_field(ui, label, slot, unit, 842.0, true);
        }
        for (label, slot, max) in [(tl!("Number across:"), &mut self.cols, 10.0), (tl!("Number down:"), &mut self.rows, 40.0)] {
            if let Some(Some(v)) = labelled(ui, label, |name, ui| NumberField::new(name, Bind::given(Some(*slot as f64))).range(1.0..=max).show(ui))
                .and_then(|o| o.value().copied())
            {
                *slot = (v as usize).clamp(1, max as usize);
            }
        }
        if !self.fits() {
            Text::new(tl!("These labels don't fit on the page.").to_string()).show(ui);
        }
    }
}

/// `Address labels, 3 × 10, 2.625" × 1" (Letter)`.
pub(super) fn product_label(i: usize, region: &Region) -> String {
    let Some(p) = LABEL_PRODUCTS.get(i) else { return String::new() };
    let kind = match p.kind {
        "shipping" => tl!("Shipping labels"),
        "return" => tl!("Return address labels"),
        _ => tl!("Address labels"),
    };
    // Inches on Letter, millimetres on A4, as the sheets are sold.
    let size = if p.paper == "A4" {
        let mm = |pt: f32| with_decimal(format!("{:.1}", pt * 25.4 / 72.0), region);
        crate::i18n::fmt(tl!("{width} × {height} mm"), &[("width", &mm(p.width)), ("height", &mm(p.height))])
    } else {
        let i = |pt: f32| with_decimal((((pt / 72.0) * 1000.0).round() / 1000.0).to_string(), region);
        format!("{}\" × {}\"", i(p.width), i(p.height))
    };
    let (columns, rows) = (p.cols.to_string(), p.rows.to_string());
    crate::i18n::fmt(
        tl!("{kind}, {columns} × {rows}, {size} ({paper})"),
        &[("kind", kind), ("columns", &columns), ("rows", &rows), ("size", &size), ("paper", tl!(p.paper))],
    )
}

impl WordForm for LabelsForm {
    fn key(&self) -> &'static str {
        "labels"
    }
    fn title(&self) -> Label {
        tl!("Labels").into()
    }
    fn ok_label(&self) -> Option<Label> {
        Some(tl!("New Document").into())
    }
    fn body(&mut self, ui: &mut egui::Ui, _cx: &mut FormCx<'_, '_>, _asks: &mut Vec<Asks>) -> bool {
        if self.has_recipients {
            Checkbox::new(Bind::bound(&mut self.recipients)).label(tl!("One label per recipient")).show(ui);
        }
        let per_recipient = self.has_recipients && self.recipients && !self.single;
        labelled(ui, tl!("Address:"), |name, ui| TextField::new(name, Bind::bound(&mut self.text)).lines(4).enabled(!per_recipient).show(ui));
        let mut products: Vec<Entry<usize>> = (0..LABEL_PRODUCTS.len()).map(|i| Entry::new(i, product_label(i, &self.region))).collect();
        products.push(Entry::new(LABEL_PRODUCTS.len(), tl!("Custom label…").to_string()));
        labelled(ui, tl!("Label:"), |name, ui| Select::new(name, Bind::bound(&mut self.product), &products).show(ui));
        let custom = self.product >= LABEL_PRODUCTS.len();
        if custom {
            let unit = self.unit;
            Section::fixed(tl!("Label details")).show(ui, |ui, _| self.custom.show(ui, unit));
        }
        let (rows, cols) = LABEL_PRODUCTS.get(self.product).map_or((self.custom.rows, self.custom.cols), |p| (p.rows, p.cols));
        let mut single = self.single;
        let (mut row, mut col) = (self.row, self.col);
        let single_on = self.single;
        Section::fixed(tl!("Print")).show(ui, |ui, _| {
            let mut mode = u8::from(single);
            RadioGroup::new(tl!("Print"), Bind::bound(&mut mode)).show(ui, |ui, _| {
                Radio::new(0u8).label(tl!("Full page of the same label")).show(ui);
                Radio::new(1u8).label(tl!("Single label")).show(ui);
            });
            single = mode == 1;
            if let Some(Some(v)) = labelled(ui, tl!("Row:"), |name, ui| {
                NumberField::new(name, Bind::given(Some(row as f64))).range(1.0..=rows.max(1) as f64).enabled(single_on).show(ui)
            })
            .and_then(|out| out.value().copied())
            {
                row = v as usize;
            }
            if let Some(Some(v)) = labelled(ui, tl!("Column:"), |name, ui| {
                NumberField::new(name, Bind::given(Some(col as f64))).range(1.0..=cols.max(1) as f64).enabled(single_on).show(ui)
            })
            .and_then(|out| out.value().copied())
            {
                col = v as usize;
            }
        });
        self.single = single;
        self.row = row.clamp(1, rows.max(1));
        self.col = col.clamp(1, cols.max(1));
        let ready = (self.has_recipients && self.recipients && !self.single) || !self.text.trim().is_empty();
        ready && (!custom || self.custom.fits())
    }
    fn commands(&self) -> Vec<(String, Value)> {
        vec![("mailings.labels".into(), self.params())]
    }
}

/// Opens the Envelopes or Labels dialog by `name`; `None` for any other name.
pub(crate) fn open(app: &mut WordApp, name: &str, _params: &Value, parent: Option<DialogId>) -> Option<DialogId> {
    match name {
        "envelopes" => Some(open_envelopes(app, parent)),
        "labels" => Some(open_labels(app, parent)),
        _ => None,
    }
}

/// Opens Labels on the selected address.
pub(crate) fn open_labels(app: &mut WordApp, parent: Option<DialogId>) -> DialogId {
    let form = LabelsForm::read(app);
    open_form(app, parent, form)
}
