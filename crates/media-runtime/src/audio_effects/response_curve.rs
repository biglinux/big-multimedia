//! The equalizer's response curve: the band gains drawn as a smooth curve over
//! a dB grid, over one invisible vertical slider per band that owns the focus,
//! the keys and the accessible name.

use std::cell::{Cell, OnceCell};

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};

use big_media_components::text::decimal_text;

use super::EQ_LABELS;
use big_media_data::i18n::{gettext_noop, i18n};

const BANDS: usize = EQ_LABELS.len();
const MAX_GAIN: f64 = 12.0;
const GAIN_STEP: f64 = 0.5;
const GRID: [(f64, &str); 5] = [
    (12.0, "+12"),
    (6.0, "+6"),
    (0.0, "0"),
    (-6.0, "−6"),
    (-12.0, "−12"),
];
/// Range name with the first and last band it spans.
const RANGES: [(&str, usize, usize); 3] = [
    (gettext_noop("Bass"), 0, 2),
    (gettext_noop("Mids"), 3, 6),
    (gettext_noop("Highs"), 7, 9),
];

const MIN_WIDTH: i32 = 360;
const NATURAL_WIDTH: i32 = 560;
const MIN_HEIGHT: i32 = 200;
const NATURAL_HEIGHT: i32 = 264;
const TOP: f64 = 16.0;
const RIGHT: f64 = 16.0;
const GUTTER_GAP: f64 = 8.0;
const LABEL_GAP: f64 = 8.0;
const ROW_GAP: f64 = 2.0;
/// How far above and below the plot a press still takes a band.
const HIT_SLOP: f64 = 10.0;
const NODE_RADIUS: f32 = 5.5;
const ACTIVE_RADIUS: f32 = 7.5;
const RING_WIDTH: f32 = 3.0;
/// Clear space between a point and the curve under it.
const NODE_GAP: f32 = 3.0;
const FOCUS_RADIUS: f32 = 14.0;
const BUBBLE_GAP: f64 = 6.0;

const CSS: &str = "
responsecurve { padding: 16px 16px 8px; font-size: smaller; }
responsecurve > scale { color: var(--accent-bg-color); padding: 0; min-width: 0; min-height: 0; }
responsecurve > scale > trough { opacity: 0; min-width: 0; min-height: 0; margin: 0; }
responsecurve > scale > trough > slider { min-width: 0; min-height: 0; margin: 0; }
responsecurve > label.bubble {
  padding: 2px 10px; border-radius: 9999px;
  background-color: var(--accent-bg-color); color: var(--accent-fg-color);
  font-variant-numeric: tabular-nums;
}
";

/// Where the grid sits inside the widget, in widget coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Plot {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

impl Plot {
    fn bottom(self) -> f64 {
        self.top + self.height
    }

    fn right(self) -> f64 {
        self.left + self.width
    }

    /// Center of the column of `band`; a fractional band falls between two.
    fn band_x(self, band: f64) -> f64 {
        self.left + self.width * (band + 0.5) / BANDS as f64
    }

    fn gain_y(self, gain: f64) -> f64 {
        self.top + self.height * (MAX_GAIN - gain) / (2.0 * MAX_GAIN)
    }

    /// The gain at height `y`, in whole steps and within range.
    fn gain_at(self, y: f64) -> f64 {
        let gain = MAX_GAIN - (y - self.top) / self.height * 2.0 * MAX_GAIN;
        ((gain / GAIN_STEP).round() * GAIN_STEP).clamp(-MAX_GAIN, MAX_GAIN)
    }

    /// The band whose column holds `(x, y)`.
    fn band_at(self, x: f64, y: f64) -> Option<usize> {
        let column = (x - self.left) / self.width * BANDS as f64;
        let level = (self.top - HIT_SLOP..=self.bottom() + HIT_SLOP).contains(&y);
        (level && (0.0..BANDS as f64).contains(&column)).then_some(column as usize)
    }

    fn points(self, gains: &[f64; BANDS]) -> [(f64, f64); BANDS] {
        std::array::from_fn(|band| (self.band_x(band as f64), self.gain_y(gains[band])))
    }

    /// Bézier control points `[c1, c2, end]` of each segment of the
    /// Catmull-Rom spline through `points`. They stay inside the plot, and the
    /// curve with them: it lies within their convex hull.
    fn segments(self, points: &[(f64, f64); BANDS]) -> [[(f64, f64); 3]; BANDS - 1] {
        let inside = |(x, y): (f64, f64)| (x, y.clamp(self.top, self.bottom()));
        std::array::from_fn(|at| {
            let before = points[at.saturating_sub(1)];
            let (start, end) = (points[at], points[at + 1]);
            let after = points[(at + 2).min(BANDS - 1)];
            let c1 = (
                start.0 + (end.0 - before.0) / 6.0,
                start.1 + (end.1 - before.1) / 6.0,
            );
            let c2 = (
                end.0 - (after.0 - start.0) / 6.0,
                end.1 - (after.1 - start.1) / 6.0,
            );
            [inside(c1), inside(c2), end]
        })
    }
}

/// `gain` as the bubble and a screen reader show it: "+5 dB", "−1,5 dB",
/// with the minus sign the sync ruler writes too.
fn gain_text(gain: f64) -> String {
    let places = usize::from(gain.fract() != 0.0);
    if gain > 0.0 {
        format!("+{} dB", decimal_text(gain, places))
    } else if gain < 0.0 {
        format!("−{} dB", decimal_text(-gain, places))
    } else {
        "0 dB".to_owned()
    }
}

/// "Equalizer, 1 kHz": the band's slider as a screen reader names it.
fn band_name(band: usize) -> String {
    let frequency = match EQ_LABELS[band].strip_suffix('k') {
        Some(khz) => format!("{khz} kHz"),
        None => format!("{} Hz", EQ_LABELS[band]),
    };
    i18n("Equalizer, {band}").replace("{band}", &frequency)
}

fn point(x: f64, y: f64) -> graphene::Point {
    graphene::Point::new(x as f32, y as f32)
}

fn faded(color: gdk::RGBA, factor: f32) -> gdk::RGBA {
    color.with_alpha(color.alpha() * factor)
}

/// Draw `layout` with its top left corner at `(x, y)`.
fn draw_text(
    snapshot: &gtk::Snapshot,
    layout: &gtk::pango::Layout,
    x: f64,
    y: f64,
    color: gdk::RGBA,
) {
    snapshot.save();
    snapshot.translate(&point(x, y));
    snapshot.append_layout(layout, &color);
    snapshot.restore();
}

/// The curve from the left edge, through every point, to the right edge.
fn curve_path(plot: Plot, points: &[(f64, f64); BANDS]) -> gsk::PathBuilder {
    let path = gsk::PathBuilder::new();
    let (first, last) = (points[0], points[BANDS - 1]);
    path.move_to(plot.left as f32, first.1 as f32);
    path.line_to(first.0 as f32, first.1 as f32);
    for [c1, c2, end] in plot.segments(points) {
        path.cubic_to(
            c1.0 as f32,
            c1.1 as f32,
            c2.0 as f32,
            c2.1 as f32,
            end.0 as f32,
            end.1 as f32,
        );
    }
    path.line_to(plot.right() as f32, last.1 as f32);
    path
}

/// The curve and its fill down to 0 dB, with a gap cut around each point.
fn draw_curve(
    snapshot: &gtk::Snapshot,
    plot: Plot,
    points: &[(f64, f64); BANDS],
    shown: Option<usize>,
    accent: gdk::RGBA,
) {
    snapshot.push_mask(gsk::MaskMode::InvertedAlpha);
    let gaps = gsk::PathBuilder::new();
    for (band, &(x, y)) in points.iter().enumerate() {
        let radius = if shown == Some(band) {
            ACTIVE_RADIUS + RING_WIDTH
        } else {
            NODE_RADIUS + NODE_GAP
        };
        gaps.add_circle(&point(x, y), radius);
    }
    // Only the mask's alpha counts.
    snapshot.append_fill(&gaps.to_path(), gsk::FillRule::Winding, &gdk::RGBA::BLACK);
    snapshot.pop();
    let zero = plot.gain_y(0.0) as f32;
    let area = curve_path(plot, points);
    area.line_to(plot.right() as f32, zero);
    area.line_to(plot.left as f32, zero);
    area.close();
    snapshot.append_fill(
        &area.to_path(),
        gsk::FillRule::Winding,
        &faded(accent, 0.18),
    );
    let line = gsk::Stroke::new(3.0);
    line.set_line_join(gsk::LineJoin::Round);
    snapshot.append_stroke(&curve_path(plot, points).to_path(), &line, &accent);
    snapshot.pop();
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct ResponseCurve {
        pub(super) scales: OnceCell<[gtk::Scale; BANDS]>,
        pub(super) bubble: OnceCell<gtk::Label>,
        /// The plot of the last allocation.
        pub(super) plot: Cell<Plot>,
        pub(super) dragged: Cell<Option<usize>>,
        /// Whether a key was pressed since the focus came into the curve. GTK hides
        /// the focus a few seconds after a key, and the value the keys move stays shown.
        pub(super) keyed: Cell<bool>,
        ranges: OnceCell<[String; 3]>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ResponseCurve {
        const NAME: &'static str = "BigMediaResponseCurve";
        type Type = super::ResponseCurve;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("responsecurve");
            klass.set_accessible_role(gtk::AccessibleRole::Group);
        }
    }

    impl ObjectImpl for ResponseCurve {
        fn dispose(&self) {
            for scale in self.scales.get().into_iter().flatten() {
                scale.unparent();
            }
            if let Some(bubble) = self.bubble.get() {
                bubble.unparent();
            }
        }
    }

    impl WidgetImpl for ResponseCurve {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            match orientation {
                gtk::Orientation::Horizontal => (MIN_WIDTH, NATURAL_WIDTH, -1, -1),
                _ => (MIN_HEIGHT, NATURAL_HEIGHT, -1, -1),
            }
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let curve = self.obj();
            let line = f64::from(curve.create_pango_layout(Some("16k")).pixel_size().1);
            let gutter = f64::from(curve.create_pango_layout(Some("−12")).pixel_size().0);
            let left = gutter + GUTTER_GAP;
            let plot = Plot {
                left,
                top: TOP,
                width: (f64::from(width) - left - RIGHT).max(0.0),
                height: (f64::from(height) - TOP - LABEL_GAP - 2.0 * line - ROW_GAP).max(0.0),
            };
            self.plot.set(plot);
            let column = plot.width / BANDS as f64;
            for (band, scale) in self.scales().iter().enumerate() {
                let x = plot.left + column * band as f64;
                scale.size_allocate(
                    &gtk::Allocation::new(
                        x as i32,
                        plot.top as i32,
                        column as i32,
                        plot.height as i32,
                    ),
                    -1,
                );
            }
            let bubble = self.bubble();
            if let Some(band) = self.shown_band() {
                let (_, size) = bubble.preferred_size();
                let (bubble_width, bubble_height) =
                    (f64::from(size.width()), f64::from(size.height()));
                let (x, y) = (
                    plot.band_x(band as f64),
                    plot.gain_y(self.scales()[band].value()),
                );
                let reach = f64::from(ACTIVE_RADIUS + RING_WIDTH / 2.0) + BUBBLE_GAP;
                let above = y - reach - bubble_height;
                let top = if above < 0.0 { y + reach } else { above };
                let left = (x - bubble_width / 2.0)
                    .min(f64::from(width) - bubble_width)
                    .max(0.0);
                bubble.size_allocate(
                    &gtk::Allocation::new(left as i32, top as i32, size.width(), size.height()),
                    -1,
                );
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let plot = self.plot.get();
            let scales = self.scales();
            let foreground = self.obj().color();
            let accent = scales[0].color();
            let gains: [f64; BANDS] = std::array::from_fn(|band| scales[band].value());
            let points = plot.points(&gains);
            let shown = self.shown_band();
            self.draw_grid(snapshot, plot, foreground);
            self.draw_columns(snapshot, plot, foreground);
            draw_curve(snapshot, plot, &points, shown, accent);
            self.draw_points(snapshot, &points, shown, accent);
            self.parent_snapshot(snapshot);
        }
    }

    impl ResponseCurve {
        /// The dB rows, the 0 dB one stronger, with their labels on the left.
        fn draw_grid(&self, snapshot: &gtk::Snapshot, plot: Plot, foreground: gdk::RGBA) {
            let curve = self.obj();
            for (gain, text) in GRID {
                let y = plot.gain_y(gain).floor();
                let strength = if gain == 0.0 { 0.3 } else { 0.1 };
                snapshot.append_color(
                    &faded(foreground, strength),
                    &graphene::Rect::new(plot.left as f32, y as f32, plot.width as f32, 1.0),
                );
                let layout = curve.create_pango_layout(Some(text));
                let (text_width, text_height) = layout.pixel_size();
                draw_text(
                    snapshot,
                    &layout,
                    plot.left - GUTTER_GAP - f64::from(text_width),
                    y - f64::from(text_height) / 2.0,
                    faded(foreground, 0.8),
                );
            }
        }

        /// A dashed line up each band, its frequency under it and the range
        /// names under those.
        fn draw_columns(&self, snapshot: &gtk::Snapshot, plot: Plot, foreground: gdk::RGBA) {
            let curve = self.obj();
            let columns = gsk::PathBuilder::new();
            for (band, text) in EQ_LABELS.iter().enumerate() {
                let x = plot.band_x(band as f64).floor() + 0.5;
                columns.move_to(x as f32, plot.top as f32);
                columns.line_to(x as f32, plot.bottom() as f32);
                let layout = curve.create_pango_layout(Some(text));
                let text_width = f64::from(layout.pixel_size().0);
                draw_text(
                    snapshot,
                    &layout,
                    x - text_width / 2.0,
                    plot.bottom() + LABEL_GAP,
                    faded(foreground, 0.8),
                );
            }
            let dashes = gsk::Stroke::new(1.0);
            dashes.set_dash(&[2.0, 4.0]);
            snapshot.append_stroke(&columns.to_path(), &dashes, &faded(foreground, 0.1));

            for ((_, first, last), name) in RANGES.iter().zip(
                self.ranges
                    .get_or_init(|| RANGES.map(|(name, _, _)| i18n(name))),
            ) {
                let layout = curve.create_pango_layout(Some(name));
                let (text_width, text_height) = layout.pixel_size();
                draw_text(
                    snapshot,
                    &layout,
                    plot.band_x((first + last) as f64 / 2.0) - f64::from(text_width) / 2.0,
                    f64::from(curve.height() - text_height),
                    faded(foreground, 0.55),
                );
            }
        }

        fn draw_points(
            &self,
            snapshot: &gtk::Snapshot,
            points: &[(f64, f64); BANDS],
            shown: Option<usize>,
            accent: gdk::RGBA,
        ) {
            let scales = self.scales();
            let nodes = gsk::PathBuilder::new();
            for (band, &(x, y)) in points.iter().enumerate() {
                if shown == Some(band) {
                    let center = point(x, y);
                    let ring = gsk::PathBuilder::new();
                    ring.add_circle(&center, ACTIVE_RADIUS + RING_WIDTH / 2.0);
                    snapshot.append_stroke(
                        &ring.to_path(),
                        &gsk::Stroke::new(RING_WIDTH),
                        &self.bubble().color(),
                    );
                    nodes.add_circle(&center, ACTIVE_RADIUS);
                    if focus_shown(&scales[band]) {
                        let focus = gsk::PathBuilder::new();
                        focus.add_circle(&center, FOCUS_RADIUS);
                        snapshot.append_stroke(
                            &focus.to_path(),
                            &gsk::Stroke::new(2.0),
                            &faded(accent, 0.5),
                        );
                    }
                } else {
                    nodes.add_circle(&point(x, y), NODE_RADIUS);
                }
            }
            snapshot.append_fill(&nodes.to_path(), gsk::FillRule::Winding, &accent);
        }

        pub(super) fn scales(&self) -> &[gtk::Scale; BANDS] {
            self.scales.get().expect("scales are made with the curve")
        }

        pub(super) fn bubble(&self) -> &gtk::Label {
            self.bubble
                .get()
                .expect("the bubble is made with the curve")
        }

        /// The band being dragged, else the focused one once the keys reach it.
        pub(super) fn shown_band(&self) -> Option<usize> {
            self.dragged.get().or_else(|| {
                self.scales()
                    .iter()
                    .position(|scale| scale.has_focus() && (self.keyed.get() || focus_shown(scale)))
            })
        }
    }
}

glib::wrapper! {
    /// The equalizer's bands as a response curve with draggable points.
    pub struct ResponseCurve(ObjectSubclass<imp::ResponseCurve>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ResponseCurve {
    /// A curve whose points follow `adjustments`, one a band, from -12 to
    /// +12 dB.
    pub(super) fn new(adjustments: &[gtk::Adjustment; BANDS]) -> Self {
        let curve: Self = glib::Object::new();
        curve.add_css_class("card");
        big_gtk_kit::css::install_for_display(
            &curve.display(),
            CSS,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        curve.update_property(&[gtk::accessible::Property::Label(&i18n("Equalizer"))]);
        let scales = std::array::from_fn(|band| {
            let scale = band_slider(band, &adjustments[band]);
            scale.set_parent(&curve);
            scale
        });
        let imp = curve.imp();
        let _ = imp.scales.set(scales);
        let bubble = gtk::Label::builder()
            .accessible_role(gtk::AccessibleRole::Presentation)
            .css_classes(["bubble"])
            .visible(false)
            .build();
        bubble.set_parent(&curve);
        let _ = imp.bubble.set(bubble);

        curve.follow_pointer();
        curve.follow_keys();
        curve.refresh();
        curve
    }

    /// Press in a band's column and drag up or down to set it.
    fn follow_pointer(&self) {
        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin(|gesture, x, y| {
            let Some(curve) = gesture.widget().and_downcast::<Self>() else {
                return;
            };
            let imp = curve.imp();
            let plot = imp.plot.get();
            let Some(band) = plot.band_at(x, y) else {
                gesture.set_state(gtk::EventSequenceState::Denied);
                return;
            };
            imp.dragged.set(Some(band));
            imp.keyed.set(false);
            let scale = &imp.scales()[band];
            scale.grab_focus();
            scale.set_value(plot.gain_at(y));
            curve.refresh();
        });
        drag.connect_drag_update(|gesture, _, offset_y| {
            let Some(curve) = gesture.widget().and_downcast::<Self>() else {
                return;
            };
            let imp = curve.imp();
            if let (Some(band), Some((_, start_y))) = (imp.dragged.get(), gesture.start_point()) {
                imp.scales()[band].set_value(imp.plot.get().gain_at(start_y + offset_y));
            }
        });
        drag.connect_drag_end(|gesture, _, _| {
            if let Some(curve) = gesture.widget().and_downcast::<Self>() {
                curve.imp().dragged.set(None);
                curve.refresh();
            }
        });
        self.add_controller(drag);
    }

    /// Keep the bubble shown once a key moves the focused band.
    fn follow_keys(&self) {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(|keys, _, _, _| {
            if let Some(curve) = keys.widget().and_downcast::<Self>() {
                curve.imp().keyed.set(true);
                curve.refresh();
            }
            glib::Propagation::Proceed
        });
        self.add_controller(keys);
        let focus = gtk::EventControllerFocus::new();
        focus.connect_leave(|focus| {
            if let Some(curve) = focus.widget().and_downcast::<Self>() {
                curve.imp().keyed.set(false);
                curve.refresh();
            }
        });
        self.add_controller(focus);
    }

    /// Show the bubble over the band in view, and draw again.
    fn refresh(&self) {
        let imp = self.imp();
        let bubble = imp.bubble();
        match imp.shown_band() {
            Some(band) => {
                bubble.set_label(&gain_text(imp.scales()[band].value()));
                bubble.set_visible(true);
            }
            None => bubble.set_visible(false),
        }
        self.queue_allocate();
        self.queue_draw();
    }
}

/// The invisible slider of `band`: it takes the focus, the keys and the
/// accessible name, and draws the curve again as it moves.
fn band_slider(band: usize, adjustment: &gtk::Adjustment) -> gtk::Scale {
    let scale = big_gtk_kit::slider::build(
        gtk::Scale::builder()
            .orientation(gtk::Orientation::Vertical)
            .adjustment(adjustment)
            .inverted(true)
            .draw_value(false)
            .can_target(false),
    );
    scale.update_property(&[
        gtk::accessible::Property::Label(&band_name(band)),
        gtk::accessible::Property::ValueText(&gain_text(adjustment.value())),
    ]);
    scale.connect_value_changed(|scale| {
        scale.update_property(&[gtk::accessible::Property::ValueText(&gain_text(
            scale.value(),
        ))]);
        refresh_parent(scale);
    });
    scale.connect_state_flags_changed(|scale, _| refresh_parent(scale));
    scale
}

/// Read from the state flags, which `state-flags-changed` reports as they change.
fn focus_shown(scale: &gtk::Scale) -> bool {
    scale.state_flags().contains(gtk::StateFlags::FOCUS_VISIBLE)
}

fn refresh_parent(scale: &gtk::Scale) {
    if let Some(curve) = scale.parent().and_downcast::<ResponseCurve>() {
        curve.refresh();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLOT: Plot = Plot {
        left: 40.0,
        top: 16.0,
        width: 500.0,
        height: 240.0,
    };

    /// +12 dB at the top edge, 0 dB halfway, -12 dB at the bottom edge, and
    /// every half-dB step reads back as itself.
    #[test]
    fn gain_and_height_round_trip() {
        assert_eq!(PLOT.gain_y(12.0), 16.0);
        assert_eq!(PLOT.gain_y(0.0), 136.0);
        assert_eq!(PLOT.gain_y(-12.0), 256.0);
        for step in -24..=24 {
            let gain = f64::from(step) * GAIN_STEP;
            assert_eq!(PLOT.gain_at(PLOT.gain_y(gain)), gain, "gain {gain}");
        }
    }

    #[test]
    fn height_snaps_to_half_steps() {
        // 10 px is 1 dB on a 240 px plot.
        assert_eq!(PLOT.gain_at(136.0 - 4.0), 0.5);
        assert_eq!(PLOT.gain_at(136.0 - 2.0), 0.0);
        assert_eq!(PLOT.gain_at(136.0 + 7.6), -1.0);
        assert_eq!(PLOT.gain_at(-50.0), 12.0);
        assert_eq!(PLOT.gain_at(400.0), -12.0);
    }

    /// Columns are 50 px wide from x = 40.
    #[test]
    fn pointer_picks_band_column() {
        assert_eq!(PLOT.band_at(40.0, 100.0), Some(0));
        assert_eq!(PLOT.band_at(89.9, 100.0), Some(0));
        assert_eq!(PLOT.band_at(90.0, 100.0), Some(1));
        assert_eq!(PLOT.band_at(539.9, 100.0), Some(9));
        assert_eq!(PLOT.band_at(540.0, 100.0), None);
        assert_eq!(PLOT.band_at(39.0, 100.0), None);
        assert_eq!(PLOT.band_at(300.0, 16.0 - HIT_SLOP), Some(5));
        assert_eq!(PLOT.band_at(300.0, 256.0 + HIT_SLOP + 1.0), None);
        assert_eq!(Plot::default().band_at(0.0, 0.0), None);
    }

    #[test]
    fn curve_stays_inside_plot() {
        let shapes: [[f64; BANDS]; 5] = [
            [
                -12.0, 12.0, 12.0, -12.0, -12.0, 12.0, 12.0, -12.0, -12.0, 12.0,
            ],
            [
                12.0, -12.0, 12.0, -12.0, 12.0, -12.0, 12.0, -12.0, 12.0, -12.0,
            ],
            [
                -12.0, -12.0, -12.0, -12.0, -12.0, 12.0, 12.0, 12.0, 12.0, 12.0,
            ],
            [12.0; BANDS],
            [-12.0; BANDS],
        ];
        for gains in shapes {
            let points = PLOT.points(&gains);
            for (at, segment) in PLOT.segments(&points).iter().enumerate() {
                for &(x, y) in segment {
                    assert!(
                        (PLOT.top..=PLOT.bottom()).contains(&y),
                        "{gains:?}, segment {at}: y {y}"
                    );
                    assert!((points[at].0..=points[at + 1].0).contains(&x));
                }
            }
        }
    }

    #[test]
    fn gain_text_signs_and_halves() {
        assert_eq!(gain_text(5.0), "+5 dB");
        assert_eq!(gain_text(-1.5), "−1.5 dB");
        assert_eq!(gain_text(0.0), "0 dB");
        assert_eq!(gain_text(-0.0), "0 dB");
    }
}
