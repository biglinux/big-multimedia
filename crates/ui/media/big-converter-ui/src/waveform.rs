//! The waveform of a sound, or of the sound of a video: a click on its upper
//! band marks where a part starts or ends, and one below it goes there.

use std::sync::Arc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use big_media_components::text::precise_time;
use big_media_convert::{Cut, Peaks};
use big_media_data::i18n::i18n;
use big_media_widgets::time::playback_time;
use big_media_widgets::time::view::View;
use gtk::{gdk, glib, graphene, gsk, pango};

use crate::parts_marking::{Marking, Place, between_clicks, second_at};

/// Share of the height, from the top, where parts are marked; below it a click
/// only goes there.
const BAND_SHARE: f64 = 0.5;
/// Pixels a press moves before it is a drag: a finger that taps a touchpad
/// moves a few.
const DRAG_THRESHOLD: f64 = 8.0;
/// A wheel's notch, or a key.
const ZOOM_STEP: f64 = 1.2;
/// The share of what shows that a key or a notch moves over.
const PAN_STEP: f64 = 0.05;
/// Height of the bar that shows where a zoomed view is.
const BAR_HEIGHT: f64 = 10.0;
const LEAST_THUMB: f64 = 30.0;
/// Pixels a part needs for its times and number to be read.
const LEAST_LABELED: f64 = 24.0;
/// Pixels between two marks of the ruler.
const RULER_SPACING: f64 = 80.0;
/// Seconds between two marks of the ruler.
const RULER_STEPS: [f64; 15] = [
    0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0, 3600.0,
];
/// Side of the button that removes a part.
const REMOVE_SIZE: f64 = 22.0;

const WHITE: gdk::RGBA = gdk::RGBA::WHITE;
const KEPT: gdk::RGBA = gdk::RGBA::new(0.25, 0.82, 0.41, 1.0);
const REMOVED: gdk::RGBA = gdk::RGBA::new(0.9, 0.27, 0.27, 1.0);
const START_LINE: gdk::RGBA = gdk::RGBA::new(0.8, 0.2, 0.2, 0.8);
const STOP_LINE: gdk::RGBA = gdk::RGBA::new(0.2, 0.7, 0.3, 0.8);
const BACKDROP: gdk::RGBA = gdk::RGBA::new(0.0, 0.0, 0.0, 0.7);
const BAND: gdk::RGBA = gdk::RGBA::new(0.15, 0.2, 0.35, 0.45);
const BAND_LINE: gdk::RGBA = gdk::RGBA::new(0.4, 0.5, 0.8, 0.9);

/// What a person asks for on the waveform.
#[derive(Debug, Clone, PartialEq)]
pub enum Asked {
    /// Go to this second.
    Seek(f64),
    /// A part starts at this second, its end still to come; `None` gives it up.
    Start(Option<f64>),
    /// What is dragged of a part, not yet let go, is at this second.
    Drag(f64),
    /// These are the parts, in the order they were marked.
    Mark(Vec<Cut>),
    /// Take the part with this index away.
    Remove(usize),
    /// The view shows this much closer.
    Zoomed(f64),
}

/// Where the pointer is on the waveform.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pointer {
    /// Pixels from the left.
    pub x: f64,
    /// The second there.
    pub second: f64,
}

/// What there is of the waveform.
#[derive(Debug, Clone, Default)]
pub enum Levels {
    /// Nothing of it was read yet.
    #[default]
    Reading,
    /// Up to where it was read.
    Read(Arc<Peaks>),
    /// It could not be read.
    Failed,
    /// There is no sound: only the parts are drawn.
    Silent,
}

/// What the held button does.
#[derive(Debug, Clone, Copy)]
enum Held {
    /// The position goes with the pointer, below the band.
    Seek,
    /// A click on the band, until it moves.
    Press(Place),
    Mark(Marking),
    /// The view moves with the pointer; it began at this second.
    Pan(f64),
    /// The same, by the bar below.
    Bar(f64),
}

mod imp {
    use std::cell::{Cell, OnceCell, RefCell};

    use adw::subclass::prelude::*;
    use big_media_convert::Cut;
    use gtk::{gdk, glib};

    use super::{Asked, Held, Levels, Pointer, View};
    use crate::parts_marking::Place;

    /// What the drawn levels were made for.
    pub type DrawnFor = (View, i32, i32);

    pub struct Waveform {
        pub(super) view: Cell<View>,
        /// The length is known, whatever the sound has.
        pub(super) has_length: Cell<bool>,
        pub(super) levels: RefCell<Levels>,
        pub(super) cuts: RefCell<Vec<Cut>>,
        /// The part chosen elsewhere, drawn as the one under the pointer.
        pub(super) chosen: Cell<Option<usize>>,
        pub(super) removes: Cell<bool>,
        /// Where the first of the two clicks that mark a part was.
        pub(super) started: Cell<Option<f64>>,
        /// Nothing can be marked.
        pub(super) is_locked: Cell<bool>,
        pub(super) position: Cell<f64>,
        pub(super) held: Cell<Option<Held>>,
        /// Where the pointer is.
        pub(super) pointer: Cell<Option<(f64, f64)>>,
        pub(super) place: Cell<Place>,
        pub(super) drawn: RefCell<Option<(DrawnFor, gdk::MemoryTexture)>>,
        pub(super) cursor: OnceCell<super::CursorLayer>,
        pub(super) asked: OnceCell<Box<dyn Fn(Asked)>>,
        pub(super) pointed: OnceCell<Box<dyn Fn(Option<Pointer>)>>,
        pub(super) followed: OnceCell<Box<dyn Fn(View, f64)>>,
    }

    impl Default for Waveform {
        fn default() -> Self {
            Self {
                view: Cell::new(View::of(0.0)),
                has_length: Cell::default(),
                levels: RefCell::default(),
                cuts: RefCell::default(),
                chosen: Cell::default(),
                removes: Cell::default(),
                started: Cell::default(),
                is_locked: Cell::default(),
                position: Cell::default(),
                held: Cell::default(),
                pointer: Cell::default(),
                place: Cell::new(Place::Free),
                drawn: RefCell::default(),
                cursor: OnceCell::new(),
                asked: OnceCell::new(),
                pointed: OnceCell::new(),
                followed: OnceCell::new(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Waveform {
        const NAME: &'static str = "BigConverterWaveform";
        type Type = super::Waveform;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("waveform");
            class.set_accessible_role(gtk::AccessibleRole::Img);
        }
    }

    impl ObjectImpl for Waveform {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().listen();
        }
    }

    impl WidgetImpl for Waveform {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.obj().draw(snapshot);
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            self.obj().show_cursor();
        }
    }

    /// Where the sound is and where the pointer is: a layer of its own, so that
    /// what is under it is not drawn again as it plays.
    #[derive(Default)]
    pub struct CursorLayer {
        pub(super) playhead: Cell<Option<f64>>,
        /// Where a part starts whose end was not yet clicked.
        pub(super) started: Cell<Option<f64>>,
        pub(super) pointer: RefCell<Option<(f64, String)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for CursorLayer {
        const NAME: &'static str = "BigConverterWaveformCursor";
        type Type = super::CursorLayer;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for CursorLayer {}

    impl WidgetImpl for CursorLayer {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.obj().draw(snapshot);
        }
    }
}

glib::wrapper! {
    /// The levels of a sound and the parts marked in it.
    pub struct Waveform(ObjectSubclass<imp::Waveform>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

glib::wrapper! {
    /// Drawn over the levels.
    pub struct CursorLayer(ObjectSubclass<imp::CursorLayer>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

fn area(x: f64, y: f64, width: f64, height: f64) -> graphene::Rect {
    graphene::Rect::new(x as f32, y as f32, width as f32, height as f32)
}

/// `words` at `scale` of the font of `widget`, and their size in pixels.
fn words_at(widget: &impl IsA<gtk::Widget>, words: &str, scale: f64) -> (pango::Layout, f64, f64) {
    let layout = widget.create_pango_layout(Some(words));
    let attributes = pango::AttrList::new();
    attributes.insert(pango::AttrFloat::new_scale(scale));
    layout.set_attributes(Some(&attributes));
    let (width, height) = layout.pixel_size();
    (layout, f64::from(width), f64::from(height))
}

fn put_words(snapshot: &gtk::Snapshot, layout: &pango::Layout, x: f64, y: f64, alpha: f32) {
    snapshot.save();
    snapshot.translate(&graphene::Point::new(x as f32, y as f32));
    snapshot.append_layout(layout, &WHITE.with_alpha(alpha));
    snapshot.restore();
}

/// Words on a dark label whose left end is at `x`, kept within `width`.
fn put_label(snapshot: &gtk::Snapshot, words: &(pango::Layout, f64, f64), x: f64, y: f64) {
    let (layout, width, height) = words;
    let back = gsk::RoundedRect::from_rect(area(x, y, width + 8.0, *height), 4.0);
    snapshot.push_rounded_clip(&back);
    snapshot.append_color(&BACKDROP, back.bounds());
    snapshot.pop();
    put_words(snapshot, layout, x + 4.0, y, 0.9);
}

/// Set the band where parts are marked apart from what is below it.
fn draw_band(snapshot: &gtk::Snapshot, width: f64, height: f64) {
    let foot = (height * BAND_SHARE).round();
    snapshot.append_color(&BAND, &area(0.0, 0.0, width, foot));
    snapshot.append_color(&BAND_LINE, &area(0.0, foot - 1.0, width, 1.0));
}

/// `levels` from 0 to 1 as an image of `height` rows with a column for each:
/// mirrored bars, at least a hairline, their ends smoothed.
fn bars(levels: &[f32], height: usize) -> Vec<u8> {
    let center = height as f32 / 2.0;
    let halves: Vec<f32> = levels
        .iter()
        .map(|level| (level * height as f32 * 0.4).max(0.5))
        .collect();
    let mut image = vec![0_u8; levels.len() * height];
    let half = height.div_ceil(2);
    for (y, row) in image.chunks_exact_mut(levels.len()).take(half).enumerate() {
        let away = center - (y as f32 + 0.5);
        for (pixel, bar) in row.iter_mut().zip(&halves) {
            *pixel = ((bar - away + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
        }
    }
    let (top, bottom) = image.split_at_mut(half * levels.len());
    for (row, mirrored) in bottom
        .chunks_exact_mut(levels.len())
        .rev()
        .zip(top.chunks_exact(levels.len()))
    {
        row.copy_from_slice(mirrored);
    }
    image
}

impl Waveform {
    /// A waveform that tells `asked` what a person does, and the widget to put
    /// it in place with.
    pub fn new(asked: impl Fn(Asked) + 'static) -> (Self, gtk::Overlay) {
        big_gtk_kit::css::install(
            include_str!("waveform.css"),
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        let waveform: Self = glib::Object::builder()
            .property("focusable", true)
            .property("focus-on-click", true)
            .build();
        waveform.update_property(&[
            gtk::accessible::Property::Label(&i18n("Waveform")),
            gtk::accessible::Property::Description(&i18n(
                "On the upper half, click where a segment starts and where it ends, or drag across it; drag its edges or body to adjust it. Click the lower half to move the playback position. Edit Segments provides numeric and keyboard controls.",
            )),
        ]);
        let cursor: CursorLayer = glib::Object::builder()
            .property("can-target", false)
            .property("accessible-role", gtk::AccessibleRole::Presentation)
            .build();
        let overlay = gtk::Overlay::builder()
            .child(&waveform)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["waveform-frame"])
            .build();
        overlay.add_overlay(&cursor);
        let _ = waveform.imp().cursor.set(cursor);
        let _ = waveform.imp().asked.set(Box::new(asked));
        (waveform, overlay)
    }

    /// Have `tell` hear where the pointer is, and when it leaves. Only the first
    /// one hears.
    pub fn connect_pointer(&self, tell: impl Fn(Option<Pointer>) + 'static) {
        let _ = self.imp().pointed.set(Box::new(tell));
    }

    /// Have `follow` hear which stretch shows and the second the playhead is at,
    /// also where neither changed. Only the first one hears.
    pub fn connect_view(&self, follow: impl Fn(View, f64) + 'static) {
        let _ = self.imp().followed.set(Box::new(follow));
    }

    fn tell_pointer(&self) {
        let imp = self.imp();
        if let Some(tell) = imp.pointed.get() {
            let (view, width) = (imp.view.get(), f64::from(self.width()));
            let pointer = imp.pointer.get().filter(|_| view.seconds > 0.0);
            tell(pointer.map(|(x, _)| Pointer {
                x: x.clamp(0.0, width),
                second: view.time_at(x, width),
            }));
        }
    }

    fn ask(&self, asked: Asked) {
        if matches!(asked, Asked::Remove(_)) && self.imp().is_locked.get() {
            return;
        }
        if let Some(tell) = self.imp().asked.get() {
            tell(asked);
        }
    }

    /// Show all of a sound of `seconds` with `cuts`, its levels still to come.
    pub fn open(&self, seconds: f64, cuts: &[Cut]) {
        let imp = self.imp();
        imp.view.set(View::of(seconds));
        imp.levels.replace(Levels::Reading);
        imp.held.set(None);
        imp.started.set(None);
        imp.position.set(0.0);
        self.set_cuts(cuts);
        self.view_changed();
        self.ask(Asked::Zoomed(1.0));
    }

    /// All there is lasts `seconds`, whatever its sound has.
    pub fn set_seconds(&self, seconds: f64) {
        let imp = self.imp();
        imp.has_length.set(true);
        let mut view = imp.view.get();
        if view.seconds != seconds {
            view.resize(seconds);
            imp.view.set(view);
            self.view_changed();
        }
    }

    /// Show `levels` of the sound. A sound of no known length has theirs.
    pub fn set_levels(&self, levels: Levels) {
        let imp = self.imp();
        if let Levels::Read(peaks) = &levels
            && !imp.has_length.get()
        {
            let mut view = imp.view.get();
            if view.seconds <= 0.0 || view.zoom() <= 1.0 && peaks.seconds() > view.seconds {
                view = View::of(peaks.seconds());
                imp.view.set(view);
            }
        }
        imp.levels.replace(levels);
        imp.drawn.take();
        self.queue_draw();
    }

    /// Length of the sound as far as it is known.
    #[must_use]
    pub fn seconds(&self) -> f64 {
        self.imp().view.get().seconds
    }

    /// Show `cuts`, unless one is being dragged.
    pub fn set_cuts(&self, cuts: &[Cut]) {
        let imp = self.imp();
        if matches!(imp.held.get(), Some(Held::Mark(_))) || *imp.cuts.borrow() == cuts {
            return;
        }
        imp.cuts.replace(cuts.to_vec());
        self.point();
        self.queue_draw();
    }

    /// Have the part at this place stand out, with its button.
    pub fn set_chosen(&self, chosen: Option<usize>) {
        if self.imp().chosen.replace(chosen) != chosen {
            self.queue_draw();
        }
    }

    /// Show a part begun at this second, whose end is still to come.
    pub fn set_started(&self, started: Option<f64>) {
        if self.imp().started.replace(started) != started {
            self.point();
            self.queue_draw();
            self.show_cursor();
        }
    }

    /// Whether the parts are taken out rather than kept.
    pub fn set_removes(&self, removes: bool) {
        if self.imp().removes.replace(removes) != removes {
            self.queue_draw();
        }
    }

    /// Whether parts can be marked and removed.
    pub fn set_editable(&self, is_editable: bool) {
        self.imp().is_locked.set(!is_editable);
        if !is_editable {
            self.start_at(None);
        }
    }

    /// Put the playhead at the second `position`, and the view around it.
    pub fn set_position(&self, position: f64, is_playing: bool) {
        let imp = self.imp();
        imp.position.set(position);
        // The person holds the view.
        if imp.held.get().is_none() {
            let mut view = imp.view.get();
            view.follow(position, f64::from(self.width()), is_playing);
            if view != imp.view.replace(view) {
                self.view_changed();
                return;
            }
        }
        self.show_cursor();
    }

    /// Zoom around the playhead.
    pub fn zoom_to(&self, zoom: f64) {
        let view = self.imp().view.get();
        self.zoom_around(zoom, view.anchor_of(self.imp().position.get()));
    }

    /// Zoom around the playhead, to `times` what shows.
    pub fn zoom_by(&self, times: f64) {
        self.zoom_to(self.imp().view.get().zoom() * times);
    }

    fn zoom_around(&self, zoom: f64, anchor: f64) {
        self.change_view(|view| view.zoom_to(zoom, anchor));
    }

    fn change_view(&self, change: impl FnOnce(&mut View)) {
        let imp = self.imp();
        let before = imp.view.get();
        if before.seconds <= 0.0 {
            return;
        }
        let mut view = before;
        change(&mut view);
        if view == before {
            return;
        }
        imp.view.set(view);
        self.view_changed();
        if view.zoom() != before.zoom() {
            self.ask(Asked::Zoomed(view.zoom()));
        }
    }

    fn view_changed(&self) {
        self.queue_draw();
        self.show_cursor();
    }

    /// Give the layer above the places of the playhead and the pointer.
    fn show_cursor(&self) {
        let imp = self.imp();
        let Some(cursor) = imp.cursor.get() else {
            return;
        };
        let (view, width) = (imp.view.get(), f64::from(self.width()));
        if let Some(follow) = imp.followed.get() {
            follow(view, imp.position.get());
        }
        let has_sound = view.seconds > 0.0;
        let x = view.x_of(imp.position.get(), width);
        cursor.set_playhead((has_sound && (0.0..=width).contains(&x)).then_some(x));
        let started = imp.started.get().filter(|_| has_sound);
        cursor.set_started(started.map(|time| view.x_of(time, width)));
        let pointer = imp.pointer.get().filter(|_| has_sound);
        cursor.set_pointer(pointer.map(|(x, _)| x), |x| {
            precise_time(second_at(x, width, &view))
        });
    }

    fn is_on_bar(&self, y: f64) -> bool {
        self.imp().view.get().zoom() > 1.0 && y >= f64::from(self.height()) - BAR_HEIGHT
    }

    /// Whether `y` is where parts are marked.
    fn is_on_band(&self, y: f64) -> bool {
        !self.imp().is_locked.get() && y < f64::from(self.height()) * BAND_SHARE
    }

    /// Wait for the end of a part that starts at `started`, or for nothing.
    fn start_at(&self, started: Option<f64>) {
        if self.imp().started.get() != started {
            self.set_started(started);
            self.ask(Asked::Start(started));
        }
    }

    /// A click on the band at the second `time`: the start of a part, or the
    /// end of the one started.
    fn mark_at(&self, time: f64) {
        let imp = self.imp();
        if let Some(started) = imp.started.get() {
            let view = imp.view.get();
            let Some(cut) = between_clicks(started, time, f64::from(self.width()), &view) else {
                return;
            };
            imp.cuts.borrow_mut().push(cut);
            // The new parts tell of the end too.
            self.set_started(None);
            let cuts = imp.cuts.borrow().clone();
            self.ask(Asked::Mark(cuts));
        } else {
            self.start_at(Some(time));
        }
        self.ask(Asked::Seek(time));
    }

    /// Left end and width of the bar's thumb.
    fn thumb(&self) -> (f64, f64) {
        let view = self.imp().view.get();
        let width = f64::from(self.width());
        let thumb = (width / view.zoom()).max(LEAST_THUMB);
        let rest = view.seconds - view.shown();
        let share = if rest > 0.0 { view.start() / rest } else { 0.0 };
        (share * (width - thumb), thumb)
    }

    /// Left end and top of the button that removes the part `cut`.
    fn remove_button(&self, cut: Cut) -> (f64, f64) {
        let view = self.imp().view.get();
        let width = f64::from(self.width());
        let start = view.x_of(cut.start, width).clamp(0.0, width);
        let stop = view.x_of(cut.stop, width).clamp(0.0, width);
        let x = if stop - start < REMOVE_SIZE + 12.0 {
            f64::midpoint(start, stop) - REMOVE_SIZE / 2.0
        } else {
            stop - REMOVE_SIZE - 6.0
        };
        (x, f64::from(self.height()) * BAND_SHARE - REMOVE_SIZE - 4.0)
    }

    /// The parts that stand out: the one under the pointer and the chosen one.
    fn outstanding(&self) -> [Option<usize>; 2] {
        let pointed = self.imp().place.get().part();
        let chosen = self.imp().chosen.get();
        [pointed, chosen.filter(|_| chosen != pointed)]
    }

    /// The part whose removal the pointer at `x`, `y` is on.
    fn removal_at(&self, x: f64, y: f64) -> Option<usize> {
        let is_on = |index: &usize| {
            let cut = self.imp().cuts.borrow().get(*index).copied();
            cut.is_some_and(|cut| {
                let (left, top) = self.remove_button(cut);
                (left..=left + REMOVE_SIZE).contains(&x) && (top..=top + REMOVE_SIZE).contains(&y)
            })
        };
        self.outstanding().into_iter().flatten().find(is_on)
    }

    /// Follow the pointer: what it is on, and its shape.
    fn point(&self) {
        let imp = self.imp();
        let view = imp.view.get();
        let mut place = Place::Free;
        let mut shape = None;
        if let Some((x, y)) = imp.pointer.get()
            && view.seconds > 0.0
        {
            let is_on_band = self.is_on_band(y);
            // The end of a started part may be anywhere, on another one too.
            if is_on_band && imp.started.get().is_none() {
                place = Place::at(x, f64::from(self.width()), &view, &imp.cuts.borrow());
            }
            shape = Some(match place {
                _ if self.is_on_bar(y) || !is_on_band => "default",
                _ if self.removal_at(x, y).is_some() => "pointer",
                Place::Start(_) => "w-resize",
                Place::Stop(_) => "e-resize",
                Place::Inside(_) => "move",
                Place::Free => "crosshair",
            });
        }
        let before = imp.place.replace(place);
        if before.part() != place.part() {
            self.queue_draw();
        }
        self.set_cursor_from_name(shape);
    }

    fn listen(&self) {
        let of = |waveform: Option<gtk::Widget>| waveform.and_downcast::<Self>();
        let motion = gtk::EventControllerMotion::new();
        let moved = move |controller: &gtk::EventControllerMotion, x, y| {
            if let Some(waveform) = of(controller.widget()) {
                waveform.imp().pointer.set(Some((x, y)));
                if waveform.imp().held.get().is_none() {
                    waveform.point();
                }
                waveform.show_cursor();
                waveform.tell_pointer();
            }
        };
        motion.connect_enter(moved);
        motion.connect_motion(moved);
        motion.connect_leave(move |controller| {
            if let Some(waveform) = of(controller.widget()) {
                waveform.imp().pointer.set(None);
                waveform.point();
                waveform.show_cursor();
                waveform.tell_pointer();
            }
        });
        self.add_controller(motion);

        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin(move |drag, x, y| {
            if let Some(waveform) = of(drag.widget()) {
                // A window that moves by any drag on it leaves this one alone.
                drag.set_state(gtk::EventSequenceState::Claimed);
                let state = drag.current_event_state();
                waveform.press(x, y, state.contains(gdk::ModifierType::CONTROL_MASK));
            }
        });
        drag.connect_drag_update(move |drag, by, _| {
            if let (Some(waveform), Some((x, _))) = (of(drag.widget()), drag.start_point()) {
                waveform.drag(x, by);
            }
        });
        drag.connect_drag_end(move |drag, _, _| {
            if let (Some(waveform), Some((x, _))) = (of(drag.widget()), drag.start_point()) {
                waveform.release(x);
            }
        });
        self.add_controller(drag);

        let secondary = gtk::GestureClick::builder().button(3).build();
        secondary.connect_pressed(move |click, _, x, _| {
            if let Some(waveform) = of(click.widget()) {
                let imp = waveform.imp();
                if imp.started.get().is_some() {
                    waveform.start_at(None);
                    return;
                }
                let (view, width) = (imp.view.get(), f64::from(waveform.width()));
                let place = Place::at(x, width, &view, &imp.cuts.borrow());
                if let Some(index) = place.part() {
                    waveform.ask(Asked::Remove(index));
                }
            }
        });
        self.add_controller(secondary);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        scroll.connect_scroll(move |scroll, dx, dy| {
            let Some(waveform) = of(scroll.widget()) else {
                return glib::Propagation::Proceed;
            };
            let is_shifted = scroll
                .current_event_state()
                .contains(gdk::ModifierType::SHIFT_MASK);
            let view = waveform.imp().view.get();
            if is_shifted || dx.abs() > dy.abs() {
                let by = if dx.abs() > dy.abs() { dx } else { dy };
                let start = view.start() + by * PAN_STEP * view.shown();
                waveform.change_view(|view| view.show_from(start));
            } else {
                let x = waveform.imp().pointer.get().map(|(x, _)| x);
                let anchor = x.map_or(0.5, |x| x / f64::from(waveform.width()));
                waveform.zoom_around(view.zoom() * ZOOM_STEP.powf(-dy), anchor);
            }
            glib::Propagation::Stop
        });
        self.add_controller(scroll);

        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |keys, key, _, modifiers| {
            let is_control = modifiers.contains(gdk::ModifierType::CONTROL_MASK);
            match of(keys.widget()) {
                Some(waveform) if waveform.act_on_key(key, is_control) => glib::Propagation::Stop,
                _ => glib::Propagation::Proceed,
            }
        });
        self.add_controller(keys);
    }

    fn act_on_key(&self, key: gdk::Key, is_control: bool) -> bool {
        let view = self.imp().view.get();
        let step = PAN_STEP * view.shown();
        match key {
            gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add if is_control => {
                self.zoom_by(ZOOM_STEP);
            }
            gdk::Key::minus | gdk::Key::KP_Subtract if is_control => {
                self.zoom_by(1.0 / ZOOM_STEP);
            }
            gdk::Key::_0 | gdk::Key::KP_0 if is_control => self.zoom_to(1.0),
            gdk::Key::Escape if self.imp().started.get().is_some() => self.start_at(None),
            gdk::Key::Left if view.zoom() > 1.0 => {
                self.change_view(|view| view.show_from(view.start() - step));
            }
            gdk::Key::Right if view.zoom() > 1.0 => {
                self.change_view(|view| view.show_from(view.start() + step));
            }
            gdk::Key::Delete | gdk::Key::KP_Delete | gdk::Key::BackSpace => {
                match self.outstanding().into_iter().flatten().next() {
                    Some(index) => self.ask(Asked::Remove(index)),
                    None => return false,
                }
            }
            _ => return false,
        }
        true
    }

    fn press(&self, x: f64, y: f64, is_control: bool) {
        let imp = self.imp();
        let view = imp.view.get();
        if view.seconds <= 0.0 {
            return;
        }
        // GTK does it for its own controls only.
        self.grab_focus();
        // A touch comes with no motion before it.
        imp.pointer.set(Some((x, y)));
        self.point();
        if let Some(index) = self.removal_at(x, y).filter(|_| !self.is_on_bar(y)) {
            self.ask(Asked::Remove(index));
            return;
        }
        let held = if self.is_on_bar(y) {
            Held::Bar(view.start())
        } else if is_control && view.zoom() > 1.0 {
            self.set_cursor_from_name(Some("grabbing"));
            Held::Pan(view.start())
        } else if self.is_on_band(y) {
            Held::Press(imp.place.get())
        } else {
            Held::Seek
        };
        imp.held.set(Some(held));
        if matches!(held, Held::Seek) {
            self.ask(Asked::Seek(view.time_at(x, f64::from(self.width()))));
        }
    }

    /// The pointer is `by` pixels from where it was pressed, at `x`.
    fn drag(&self, x: f64, by: f64) {
        let imp = self.imp();
        let (view, width) = (imp.view.get(), f64::from(self.width()));
        let held = match imp.held.get() {
            Some(Held::Press(place)) if by.abs() > DRAG_THRESHOLD && !imp.is_locked.get() => {
                let pressed = second_at(x, width, &view);
                self.start_at(None);
                let marking = Marking::begin(place, pressed, &mut imp.cuts.borrow_mut());
                Held::Mark(marking)
            }
            None | Some(Held::Press(_)) => return,
            Some(Held::Seek) => {
                if by.abs() > DRAG_THRESHOLD {
                    self.ask(Asked::Seek(view.time_at(x + by, width)));
                }
                return;
            }
            Some(held) => held,
        };
        imp.held.set(Some(held));
        match held {
            Held::Mark(marking) => {
                let time = second_at(x + by, width, &view);
                let shown = marking.drag(time, view.seconds, &mut imp.cuts.borrow_mut());
                imp.position.set(shown);
                self.view_changed();
                self.ask(Asked::Drag(shown));
            }
            Held::Pan(from) => {
                self.change_view(|view| view.show_from(from - by / width * view.shown()));
            }
            Held::Bar(from) => {
                let travel = width - self.thumb().1;
                let rest = view.seconds - view.shown();
                self.change_view(|view| view.show_from(from + by / travel.max(1.0) * rest));
            }
            Held::Press(_) | Held::Seek => {}
        }
    }

    fn release(&self, x: f64) {
        let imp = self.imp();
        let time = second_at(x, f64::from(self.width()), &imp.view.get());
        match imp.held.take() {
            Some(Held::Press(Place::Free)) => self.mark_at(time),
            Some(Held::Press(_)) => self.ask(Asked::Seek(time)),
            Some(Held::Mark(marking)) => {
                marking.end(&mut imp.cuts.borrow_mut());
                let cuts = imp.cuts.borrow().clone();
                self.queue_draw();
                self.ask(Asked::Mark(cuts));
                self.ask(Asked::Seek(imp.position.get()));
            }
            Some(Held::Seek | Held::Pan(_) | Held::Bar(_)) | None => {}
        }
        self.point();
    }

    fn draw(&self, snapshot: &gtk::Snapshot) {
        let (width, height) = (f64::from(self.width()), f64::from(self.height()));
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let imp = self.imp();
        let view = imp.view.get();
        match *imp.levels.borrow() {
            Levels::Read(_) if view.seconds > 0.0 => self.draw_levels(snapshot, width, height),
            Levels::Silent => {}
            _ => self.draw_message(snapshot, width, height),
        }
        if view.seconds > 0.0 {
            draw_band(snapshot, width, height);
            self.draw_ruler(snapshot, width, height);
            self.draw_parts(snapshot, width, height);
        }
        if view.zoom() > 1.0 {
            let (x, thumb) = self.thumb();
            let bounds = area(x, height - BAR_HEIGHT + 2.0, thumb, BAR_HEIGHT - 4.0);
            snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(
                bounds,
                BAR_HEIGHT as f32 / 2.0 - 2.0,
            ));
            snapshot.append_color(&WHITE.with_alpha(0.4), &bounds);
            snapshot.pop();
        }
    }

    fn draw_message(&self, snapshot: &gtk::Snapshot, width: f64, height: f64) {
        let told = if matches!(*self.imp().levels.borrow(), Levels::Failed) {
            let failed = i18n("Waveform could not be generated");
            let instead = i18n("Numeric segment editing is still available.");
            format!("{failed}\n{instead}")
        } else {
            i18n("Generating waveform…")
        };
        let (layout, wide, high) = words_at(self, &told, 1.0);
        layout.set_alignment(pango::Alignment::Center);
        put_words(
            snapshot,
            &layout,
            (width - wide) / 2.0,
            (height - high) / 2.0,
            0.8,
        );
    }

    /// The levels in view, drawn once for as long as the view stays.
    fn drawn_levels(&self) -> Option<gdk::MemoryTexture> {
        let imp = self.imp();
        let scale = self
            .native()
            .and_then(|native| native.surface())
            .map_or(1.0, |surface| surface.scale());
        let pixels = |size: i32| (f64::from(size) * scale).ceil() as i32;
        let (columns, rows) = (pixels(self.width()), pixels(self.height()));
        let drawn_for = (imp.view.get(), columns, rows);
        if let Some((same, texture)) = &*imp.drawn.borrow()
            && *same == drawn_for
        {
            return Some(texture.clone());
        }
        let Levels::Read(peaks) = &*imp.levels.borrow() else {
            return None;
        };
        let view = imp.view.get();
        let levels = peaks.levels(view.start(), view.end(), columns as usize);
        let image = glib::Bytes::from_owned(bars(&levels, rows as usize));
        let texture = gdk::MemoryTexture::new(
            columns,
            rows,
            gdk::MemoryFormat::A8,
            &image,
            columns as usize,
        );
        imp.drawn.replace(Some((drawn_for, texture.clone())));
        Some(texture)
    }

    /// The bars in the theme's color, and those of the parts kept in green.
    fn draw_levels(&self, snapshot: &gtk::Snapshot, width: f64, height: f64) {
        let Some(texture) = self.drawn_levels() else {
            return;
        };
        let imp = self.imp();
        let whole = area(0.0, 0.0, width, height);
        snapshot.push_mask(gsk::MaskMode::Alpha);
        snapshot.append_scaled_texture(&texture, gsk::ScalingFilter::Nearest, &whole);
        snapshot.pop();
        snapshot.append_color(&self.color(), &whole);
        if !imp.removes.get() {
            for (_, _, x, wide) in self.parts_in_view(width) {
                snapshot.append_color(&KEPT, &area(x, 0.0, wide, height));
            }
        }
        snapshot.pop();
    }

    /// Place, bounds, left end and width of the parts that show.
    fn parts_in_view(&self, width: f64) -> Vec<(usize, Cut, f64, f64)> {
        let view = self.imp().view.get();
        let cuts = self.imp().cuts.borrow();
        let shown = cuts
            .iter()
            .enumerate()
            .filter(|(_, cut)| cut.stop >= view.start() && cut.start <= view.end());
        shown
            .map(|(index, cut)| {
                let start = view.x_of(cut.start, width).clamp(0.0, width);
                let stop = view.x_of(cut.stop, width).clamp(0.0, width);
                (index, *cut, start, (stop - start).max(1.5))
            })
            .collect()
    }

    fn draw_parts(&self, snapshot: &gtk::Snapshot, width: f64, height: f64) {
        let imp = self.imp();
        let view = imp.view.get();
        let removes = imp.removes.get();
        let color = if removes { REMOVED } else { KEPT };
        let outstanding = self.outstanding();
        // Right end and top of the time labels put so far.
        let mut labels: Vec<(f64, f64, f64)> = Vec::new();
        for (index, cut, x, wide) in self.parts_in_view(width) {
            let stands_out = outstanding.contains(&Some(index));
            let tint = color.with_alpha(if stands_out { 0.4 } else { 0.25 });
            snapshot.append_color(&tint, &area(x, 0.0, wide, height));
            for (time, line) in [(cut.start, &START_LINE), (cut.stop, &STOP_LINE)] {
                let edge = view.x_of(time, width);
                if (0.0..=width).contains(&edge) {
                    snapshot.append_color(line, &area(edge - 1.0, 0.0, 2.0, height));
                }
            }
            // Of hundreds of narrow parts nothing else could be read.
            if (cut.stop - cut.start) / view.shown() * width < LEAST_LABELED {
                continue;
            }
            for time in [cut.start, cut.stop] {
                let edge = view.x_of(time, width);
                if (0.0..=width).contains(&edge) {
                    let words = words_at(self, &precise_time(time), 0.75);
                    let label = words.1 + 8.0;
                    let left = (edge - label / 2.0).clamp(1.0, (width - label - 1.0).max(1.0));
                    // Below those it would cover.
                    let top = labels
                        .iter()
                        .filter(|(start, end, _)| left < end + 4.0 && left + label > start - 4.0)
                        .map(|(_, _, top)| top + words.2 + 2.0)
                        .fold(2.0, f64::max);
                    labels.push((left, left + label, top));
                    put_label(snapshot, &words, left, top);
                }
            }
            // What is taken out has no order.
            if !removes {
                let words = words_at(self, &format!("#{}", index + 1), 0.85);
                let top = height * BAND_SHARE - words.2 - 4.0;
                put_label(snapshot, &words, x + 4.0, top);
            }
        }
        for index in outstanding.into_iter().flatten() {
            let cut = imp.cuts.borrow().get(index).copied();
            if let Some(cut) = cut {
                self.draw_remove_button(snapshot, cut);
            }
        }
        self.draw_hints(snapshot, width, height);
    }

    /// Say what a click does, until there is a part.
    fn draw_hints(&self, snapshot: &gtk::Snapshot, width: f64, height: f64) {
        let imp = self.imp();
        let started = imp.started.get();
        if let Some(time) = started {
            let x = imp.view.get().x_of(time, width);
            if (0.0..=width).contains(&x) {
                snapshot.append_color(&START_LINE, &area(x - 1.0, 0.0, 2.0, height));
                let words = words_at(self, &precise_time(time), 0.75);
                let label = words.1 + 8.0;
                let left = (x - label / 2.0).clamp(1.0, (width - label - 1.0).max(1.0));
                put_label(snapshot, &words, left, 2.0);
            }
        }
        let is_ready = matches!(*imp.levels.borrow(), Levels::Read(_) | Levels::Silent);
        let on_band = if started.is_some() {
            i18n("Click where the segment ends · Esc cancels")
        } else if imp.cuts.borrow().is_empty() && is_ready && !imp.is_locked.get() {
            let below = i18n("Click to move the position");
            let top = (height * BAND_SHARE).round() + 4.0;
            put_label(snapshot, &words_at(self, &below, 0.9), 6.0, top);
            i18n("Click where a segment starts")
        } else {
            return;
        };
        let words = words_at(self, &on_band, 0.9);
        // Under the times of the parts.
        put_label(snapshot, &words, 6.0, 20.0);
    }

    fn draw_remove_button(&self, snapshot: &gtk::Snapshot, cut: Cut) {
        let (x, y) = self.remove_button(cut);
        let bounds = area(x, y, REMOVE_SIZE, REMOVE_SIZE);
        snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(
            bounds,
            REMOVE_SIZE as f32 / 2.0,
        ));
        snapshot.append_color(&REMOVED, &bounds);
        snapshot.pop();
        let size = 14;
        let icon = gtk::IconTheme::for_display(&self.display()).lookup_icon(
            "user-trash-symbolic",
            &[],
            size,
            self.scale_factor(),
            self.direction(),
            gtk::IconLookupFlags::FORCE_SYMBOLIC,
        );
        let inset = (REMOVE_SIZE - f64::from(size)) / 2.0;
        snapshot.save();
        snapshot.translate(&graphene::Point::new(
            (x + inset) as f32,
            (y + inset) as f32,
        ));
        icon.snapshot_symbolic(snapshot, f64::from(size), f64::from(size), &[WHITE]);
        snapshot.restore();
    }

    fn draw_ruler(&self, snapshot: &gtk::Snapshot, width: f64, height: f64) {
        let view = self.imp().view.get();
        let wanted = view.shown() * RULER_SPACING / width;
        let away = |step: &f64| (step - wanted).abs();
        let step = RULER_STEPS
            .into_iter()
            .min_by(|one, other| away(one).total_cmp(&away(other)))
            .unwrap_or(1.0);
        let foot = if view.zoom() > 1.0 {
            height - BAR_HEIGHT - 4.0
        } else {
            height - 4.0
        };
        // Counted, since adding up tenths misses the whole seconds.
        let first = (view.start() / step).ceil() as u64;
        let last = (view.end() / step).floor() as u64;
        // A step far under the nearest one offered would mark every pixel.
        let last = last.min(first + (width / 4.0) as u64);
        for count in first..=last {
            let time = count as f64 * step;
            let x = view.x_of(time, width);
            let is_labeled = count.is_multiple_of(5);
            let tall = if is_labeled { 8.0 } else { 4.0 };
            snapshot.append_color(&WHITE.with_alpha(0.3), &area(x, foot - tall, 1.0, tall));
            if is_labeled {
                let words = if step < 0.2 {
                    precise_time(time)
                } else {
                    playback_time(time)
                };
                let (layout, wide, high) = words_at(self, &words, 0.7);
                let left = (x - wide / 2.0).clamp(2.0, (width - wide - 2.0).max(2.0));
                put_words(snapshot, &layout, left, foot - tall - high, 0.6);
            }
        }
    }
}

impl CursorLayer {
    fn set_playhead(&self, x: Option<f64>) {
        // Under half a pixel nothing would change on screen.
        let half_pixels = |x: Option<f64>| x.map(|x| (x * 2.0).round());
        let playhead = &self.imp().playhead;
        if half_pixels(playhead.get()) != half_pixels(x) {
            playhead.set(x);
            self.queue_draw();
        }
    }

    fn set_started(&self, x: Option<f64>) {
        if self.imp().started.replace(x) != x {
            self.queue_draw();
        }
    }

    fn set_pointer(&self, x: Option<f64>, time: impl Fn(f64) -> String) {
        let pointer = &self.imp().pointer;
        let shown = x.map(|x| (x, time(x)));
        if *pointer.borrow() != shown {
            pointer.replace(shown);
            self.queue_draw();
        }
    }

    fn draw(&self, snapshot: &gtk::Snapshot) {
        let (width, height) = (f64::from(self.width()), f64::from(self.height()));
        if let Some(x) = self.imp().playhead.get() {
            snapshot.append_color(&WHITE.with_alpha(0.1), &area(x - 3.0, 0.0, 6.0, height));
            snapshot.append_color(&WHITE.with_alpha(0.92), &area(x - 1.0, 0.0, 2.0, height));
        }
        let pointer = self.imp().pointer.borrow();
        let until = pointer.as_ref().map(|(x, _)| *x);
        if let (Some(started), Some(until)) = (
            self.imp().started.get(),
            until.or(self.imp().playhead.get()),
        ) {
            let part = area(started.min(until), 0.0, (until - started).abs(), height);
            snapshot.append_color(&WHITE.with_alpha(0.15), &part);
        }
        if let Some((x, time)) = &*pointer {
            snapshot.append_color(&WHITE.with_alpha(0.3), &area(*x, 0.0, 1.0, height));
            let words = words_at(self, time, 0.75);
            let wide = words.1 + 8.0;
            let left = if x + wide + 6.0 > width {
                x - wide - 6.0
            } else {
                x + 6.0
            };
            put_label(snapshot, &words, left, height / 2.0 - words.2 / 2.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn click_marks_above_and_only_seeks_below() {
        gtk::init().expect("GTK");
        adw::init().expect("libadwaita");
        let told = Rc::new(RefCell::new(Vec::new()));
        let (waveform, frame) = Waveform::new({
            let told = Rc::clone(&told);
            move |asked| told.borrow_mut().push(asked)
        });
        waveform.set_size_request(1000, 200);
        let window = gtk::Window::builder().child(&frame).build();
        window.present();
        while waveform.width() == 0 {
            glib::MainContext::default().iteration(true);
        }
        let width = f64::from(waveform.width());
        waveform.open(10.0, &[]);
        told.take();
        // A tap moves a little.
        let click = |second: f64, y: f64| {
            let x = second * width / 10.0;
            waveform.press(x, y, false);
            waveform.drag(x, 6.0);
            waveform.release(x);
            told.take()
        };
        gtk::prelude::GtkWindowExt::set_focus(&window, None::<&gtk::Widget>);
        assert_eq!(click(4.0, 110.0), [Asked::Seek(4.0)]);
        assert!(waveform.is_focus());
        let begins = |second| [Asked::Start(Some(second)), Asked::Seek(second)];
        assert_eq!(click(5.0, 90.0), begins(5.0));
        // The second click of a double click.
        assert_eq!(click(5.0, 90.0), []);
        // Going elsewhere in between forgets nothing.
        assert_eq!(click(7.0, 110.0), [Asked::Seek(7.0)]);
        let marked = Cut {
            start: 2.0,
            stop: 5.0,
        };
        let asked = [Asked::Mark(vec![marked]), Asked::Seek(2.0)];
        assert_eq!(click(2.0, 90.0), asked);

        assert_eq!(click(8.0, 90.0), begins(8.0));
        assert!(waveform.act_on_key(gdk::Key::Escape, false));
        assert_eq!(told.take(), [Asked::Start(None)]);
        assert_eq!(click(9.0, 90.0), begins(9.0));
        waveform.set_editable(false);
        told.take();
        assert_eq!(click(6.0, 90.0), [Asked::Seek(6.0)]);

        // Below the band the position goes with the pointer.
        waveform.press(width * 0.2, 150.0, false);
        waveform.drag(width * 0.2, width * 0.1);
        waveform.release(width * 0.2);
        assert_eq!(told.take(), [Asked::Seek(2.0), Asked::Seek(3.0)]);
    }

    #[test]
    fn bars_are_mirrored_and_never_vanish() {
        for height in [100, 101] {
            let image = bars(&[1.0, 0.0], height);
            let column = |x: usize| -> Vec<u8> { (0..height).map(|y| image[y * 2 + x]).collect() };
            let covered = |x| column(x).iter().map(|&pixel| f64::from(pixel)).sum::<f64>() / 255.0;
            assert!((covered(0) - height as f64 * 0.8).abs() < 1.1);
            assert!((0.9..=2.1).contains(&covered(1)), "{}", covered(1));
            let mut mirrored = column(0);
            mirrored.reverse();
            assert_eq!(mirrored, column(0));
        }
    }
}
