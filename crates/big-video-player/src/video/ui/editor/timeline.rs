//! The photos and videos as wide as they last, with their sound and what lies
//! over them. A press goes to the moment under it, and what lies over the
//! picture is dragged by its ends to when it shows.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use big_media_convert::AudioTrack;
use big_media_runtime::player::thumbnail::{StripFrame, StripFrames};
use big_media_widgets::time::playback_time;
use big_media_widgets::time::view::{MOST_ZOOM, View};
use gtk::{gdk, glib, graphene, gsk};

use super::Input;
use super::laid::{Grasp, Laid, LaidAct};
use super::sounds_read::SoundsRead;
use crate::i18n::i18n;
use crate::video::ui::video_shell::cutting::CutAction;
use crate::video::ui::video_shell::cutting::marks::Outcome;
use crate::video::ui::video_shell::cutting::pictures::{Changed, Shelf, Stretch};

const PICTURE_HEIGHT: f32 = 56.0;
const SOUND_HEIGHT: f32 = 36.0;
/// How many bars of what lies over the picture have their whole height; more
/// of them share it.
const WHOLE_LANES: f32 = 2.5;
/// The least that a bar with room for its name is high.
const BAR_HEIGHT: f32 = 26.0;
/// Between two of them, or two clips.
const GAP: f32 = 2.0;
const RADIUS: f32 = 8.0;
/// Pixels from one line of the sound to the next.
const SOUND_STEP: f64 = 3.0;
/// The shape of a picture that was not read yet.
const USUAL_ASPECT: f64 = 16.0 / 9.0;
/// Where one picture stands for less than this many seconds, it is the one of
/// its moment and not the key frame before it.
const EXACT_UNDER: f64 = 3.0;
/// The least that is shown, in seconds.
const LEAST_SHOWN: f64 = 1.0;
/// What is shown at first, in seconds.
const SHOWN_AT_FIRST: f64 = 60.0;
/// A wheel's notch, or a key.
const ZOOM_STEP: f64 = 1.25;
/// The share of what shows that a notch moves over.
const PAN_STEP: f64 = 0.05;
/// Pixels on each side of an end that take hold of it.
const REACH: f32 = 7.0;
/// Pixels from the playhead at which what is dragged settles on it.
const SNAP: f64 = 6.0;
/// How wide the ends of the chosen bar are.
const HANDLE: f32 = 8.0;

/// A photo or a video of the row.
pub(super) struct ClipSpan {
    pub(super) id: u64,
    pub(super) name: String,
    pub(super) seconds: f64,
    /// With its changes; `None` until it was read.
    pub(super) still: Option<gdk::Paintable>,
    /// `None` for a photo.
    pub(super) video: Option<VideoSpan>,
}

/// What is shown of a video along its time.
pub(super) struct VideoSpan {
    pub(super) path: PathBuf,
    /// What the pictures are asked for as.
    pub(super) file: String,
    pub(super) left: Outcome,
    pub(super) changed: Changed,
    pub(super) sound: Option<AudioTrack>,
}

/// Something that lies over the picture of a clip.
pub(super) struct LaidSpan {
    pub(super) clip: u64,
    pub(super) laid: Laid,
    pub(super) name: String,
    /// The seconds of the whole video in which it shows.
    pub(super) time: (f64, f64),
}

impl ClipSpan {
    /// The width of its picture over the height.
    fn aspect(&self) -> f64 {
        let changed = self.video.as_ref().map(|video| video.changed.aspect());
        let still = || {
            self.still
                .as_ref()
                .map(PaintableExt::intrinsic_aspect_ratio)
        };
        let aspect = changed.or_else(still).filter(|aspect| *aspect > 0.0);
        aspect.unwrap_or(USUAL_ASPECT)
    }
}

/// The lane of each of `times`, the first one in which nothing else shows then,
/// and how many there are.
fn lanes(times: &[(f64, f64)]) -> (Vec<usize>, usize) {
    let mut order: Vec<_> = (0..times.len()).collect();
    order.sort_by(|one, other| times[*one].0.total_cmp(&times[*other].0));
    let mut ends: Vec<f64> = Vec::new();
    let mut lanes = vec![0; times.len()];
    for index in order {
        let (from, until) = times[index];
        let free = ends.iter().position(|end| *end <= from);
        let lane = free.unwrap_or(ends.len());
        if lane == ends.len() {
            ends.push(until);
        } else {
            ends[lane] = until;
        }
        lanes[index] = lane;
    }
    (lanes, ends.len())
}

/// Hears which stretch is shown, and how far in a person can look.
type Looked = Box<dyn Fn(View, f64)>;

/// What the pointer holds.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Held {
    Playhead,
    /// This of the chosen bar, and how far the pointer is before it, in seconds.
    Bar(Grasp, f64),
}

struct Clip {
    span: ClipSpan,
    /// Its first second in the whole video.
    start: f64,
    name: gtk::Label,
}

struct Bar {
    span: LaidSpan,
    lane: usize,
    name: gtk::Label,
}

mod imp {
    use super::*;

    pub struct Timeline {
        pub(super) view: Cell<View>,
        /// It was shown before, at some zoom.
        pub(super) is_placed: Cell<bool>,
        pub(super) position: Cell<f64>,
        pub(super) clips: RefCell<Vec<Clip>>,
        pub(super) bars: RefCell<Vec<Bar>>,
        pub(super) lanes: Cell<usize>,
        /// The open clip, and the bar whose choices are beside the picture.
        pub(super) open: Cell<u64>,
        pub(super) chosen: Cell<Option<Laid>>,
        pub(super) held: Cell<Option<Held>>,
        pub(super) pointer: Cell<Option<f64>>,
        pub(super) shelves: RefCell<HashMap<String, Shelf>>,
        pub(super) decoder: RefCell<Option<StripFrames>>,
        pub(super) asked: RefCell<Vec<(String, f64)>>,
        pub(super) sounds: RefCell<Rc<SoundsRead>>,
        pub(super) input: OnceCell<relm4::Sender<Input>>,
        pub(super) looked: OnceCell<Looked>,
    }

    impl Default for Timeline {
        fn default() -> Self {
            Self {
                view: Cell::new(View::of(0.0)),
                is_placed: Cell::default(),
                position: Cell::default(),
                clips: RefCell::default(),
                bars: RefCell::default(),
                lanes: Cell::default(),
                open: Cell::default(),
                chosen: Cell::default(),
                held: Cell::default(),
                pointer: Cell::default(),
                shelves: RefCell::default(),
                decoder: RefCell::default(),
                asked: RefCell::default(),
                sounds: RefCell::default(),
                input: OnceCell::new(),
                looked: OnceCell::new(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Timeline {
        const NAME: &'static str = "BigVideoTimeline";
        type Type = super::Timeline;
        type ParentType = gtk::Widget;
        // GTK exposes the AT-SPI Value interface only on an AccessibleRange.
        type Interfaces = (gtk::AccessibleRange,);

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("timeline");
            klass.set_accessible_role(gtk::AccessibleRole::Slider);
        }
    }

    impl ObjectImpl for Timeline {
        fn constructed(&self) {
            self.parent_constructed();
            let timeline = self.obj();
            timeline.set_hexpand(true);
            timeline.set_focusable(true);
            timeline.set_overflow(gtk::Overflow::Hidden);
            timeline.update_property(&[gtk::accessible::Property::Label(&i18n(
                "Photos and videos along their time",
            ))]);
            timeline.install_controllers();
            timeline.connect_has_focus_notify(super::Timeline::tell_position);
        }

        fn dispose(&self) {
            for clip in self.clips.take() {
                clip.name.unparent();
            }
            for bar in self.bars.take() {
                bar.name.unparent();
            }
        }
    }

    impl WidgetImpl for Timeline {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            if orientation == gtk::Orientation::Horizontal {
                return (160, 640, -1, -1);
            }
            let height = self.obj().row_top() + PICTURE_HEIGHT + SOUND_HEIGHT;
            (height as i32, height as i32, -1, -1)
        }

        fn size_allocate(&self, _width: i32, _height: i32, _baseline: i32) {
            let timeline = self.obj();
            timeline.place_names();
            timeline.ask();
        }

        fn unmap(&self) {
            self.parent_unmap();
            self.obj().rest();
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.obj().draw(snapshot);
        }
    }
    impl AccessibleImpl for Timeline {}
    impl AccessibleRangeImpl for Timeline {
        fn set_current_value(&self, value: f64) -> bool {
            self.obj().seek(value);
            true
        }
    }
}

glib::wrapper! {
    pub struct Timeline(ObjectSubclass<imp::Timeline>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::AccessibleRange, gtk::Buildable, gtk::ConstraintTarget;
}

impl Timeline {
    /// `looked` hears which stretch is shown from then on, and the farthest in
    /// that a person can look.
    pub(super) fn new(input: &relm4::Sender<Input>, looked: impl Fn(View, f64) + 'static) -> Self {
        let timeline: Self = glib::Object::new();
        let _ = timeline.imp().input.set(input.clone());
        let _ = timeline.imp().looked.set(Box::new(looked));
        timeline
    }

    /// Forget how another video was looked at.
    pub(super) fn start_over(&self) {
        let imp = self.imp();
        imp.is_placed.set(false);
        imp.view.set(View::of(0.0));
        imp.position.set(0.0);
    }

    /// Show `clips` one after the other, with the one named `open` open, and
    /// `laid` over them, with `chosen` of the open one chosen.
    pub(super) fn show(
        &self,
        clips: Vec<ClipSpan>,
        open: u64,
        laid: Vec<LaidSpan>,
        chosen: Option<Laid>,
    ) {
        let imp = self.imp();
        imp.open.set(open);
        imp.chosen.set(chosen);
        let mut names = Vec::new();
        names.extend(imp.clips.take().into_iter().map(|clip| clip.name));
        let mut total = 0.0;
        let mut kept = names.into_iter();
        let clips = clips.into_iter().map(|span| {
            let start = total;
            total += span.seconds;
            let name = self.name(kept.next(), "clip-name", &span.name);
            Clip { span, start, name }
        });
        imp.clips.replace(clips.collect());
        kept.for_each(|name| name.unparent());

        let had = imp.bars.take();
        // Under the hand they stay where they are.
        let is_held = matches!(imp.held.get(), Some(Held::Bar(..))) && had.len() == laid.len();
        let times: Vec<_> = laid.iter().map(|span| span.time).collect();
        let (lanes, count) = if is_held {
            (had.iter().map(|bar| bar.lane).collect(), imp.lanes.get())
        } else {
            lanes(&times)
        };
        let mut kept = had.into_iter().map(|bar| bar.name);
        let bars = laid.into_iter().zip(lanes).map(|(span, lane)| {
            let name = self.name(kept.next(), "laid-name", &span.name);
            Bar { span, lane, name }
        });
        imp.bars.replace(bars.collect());
        kept.for_each(|name| name.unparent());

        if imp.lanes.replace(count) != count {
            self.queue_resize();
        }
        let mut view = imp.view.get();
        view.resize(total);
        if !imp.is_placed.get() && total > 0.0 {
            imp.is_placed.set(true);
            view.zoom_to(total / SHOWN_AT_FIRST, view.anchor_of(imp.position.get()));
            view.follow(imp.position.get(), 1.0, false);
        }
        imp.view.set(view);
        self.update_property(&[
            gtk::accessible::Property::ValueMin(0.0),
            gtk::accessible::Property::ValueMax(total),
        ]);
        self.view_changed();
    }

    /// A label for `text`, `known` where there is one to use.
    fn name(&self, known: Option<gtk::Label>, class: &str, text: &str) -> gtk::Label {
        let name = known.unwrap_or_else(|| {
            let name = gtk::Label::builder()
                .css_classes([class])
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .can_target(false)
                .accessible_role(gtk::AccessibleRole::Presentation)
                .build();
            name.set_parent(self);
            name
        });
        name.set_label(text);
        name
    }

    /// Put the playhead at this second, in sight unless the person moves it.
    pub(super) fn set_position(&self, position: f64, is_playing: bool) {
        let imp = self.imp();
        let mut view = imp.view.get();
        let width = f64::from(self.width());
        let moved = view.x_of(position, width) - view.x_of(imp.position.get(), width);
        // Without a size no time has a place to compare.
        if width > 0.0 && moved.abs() < 0.5 {
            return;
        }
        imp.position.set(position);
        // A screen reader says each new value of the control in focus: it
        // would count what plays out loud.
        if !(is_playing && self.has_focus()) {
            self.tell_position();
        }
        if width > 0.0 && imp.held.get().is_none() {
            view.follow(position, width, is_playing);
            if view != imp.view.replace(view) {
                self.view_changed();
                return;
            }
        }
        self.queue_draw();
    }

    fn tell_position(&self) {
        let position = self.imp().position.get();
        self.update_property(&[
            gtk::accessible::Property::ValueNow(position),
            gtk::accessible::Property::ValueText(&playback_time(position)),
        ]);
    }

    /// The farthest in that a person can look.
    pub(super) fn most_zoom(&self) -> f64 {
        let most = self.imp().view.get().seconds / LEAST_SHOWN;
        most.clamp(1.0, MOST_ZOOM)
    }

    /// Look from nearer or farther at the playhead.
    pub(super) fn zoom_to(&self, zoom: f64) {
        let anchor = self.imp().view.get().anchor_of(self.imp().position.get());
        self.zoom_around(zoom, anchor);
    }

    /// Look one step nearer, or farther.
    pub(super) fn zoom_by_step(&self, is_nearer: bool) {
        let step = if is_nearer {
            ZOOM_STEP
        } else {
            ZOOM_STEP.recip()
        };
        self.zoom_to(self.imp().view.get().zoom() * step);
    }

    fn zoom_around(&self, zoom: f64, anchor: f64) {
        let zoom = zoom.min(self.most_zoom());
        self.look(|view| view.zoom_to(zoom, anchor));
    }

    fn look(&self, change: impl FnOnce(&mut View)) {
        let before = self.imp().view.get();
        let mut view = before;
        change(&mut view);
        if view != before && view.seconds > 0.0 {
            self.imp().view.set(view);
            self.view_changed();
        }
    }

    fn view_changed(&self) {
        self.queue_allocate();
        self.queue_draw();
        if let Some(looked) = self.imp().looked.get() {
            looked(self.imp().view.get(), self.most_zoom());
        }
    }

    /// Where the clips begin, under the bars.
    fn row_top(&self) -> f32 {
        let lanes = self.imp().lanes.get();
        if lanes == 0 {
            0.0
        } else {
            (self.lane_height() * lanes as f32).ceil() + 2.0 * GAP
        }
    }

    fn lane_height(&self) -> f32 {
        let bars = self.imp().bars.borrow();
        let name = bars.first().map_or(0, |bar| {
            let (_, natural, ..) = bar.name.measure(gtk::Orientation::Vertical, -1);
            natural
        });
        let whole = (name as f32).max(BAR_HEIGHT) + GAP;
        whole * (WHOLE_LANES / self.imp().lanes.get().max(1) as f32).min(1.0)
    }

    /// The pixels from `from` to `until`, which end little beyond the row.
    fn across(&self, from: f64, until: f64) -> (f32, f32) {
        let (view, width) = (self.imp().view.get(), f64::from(self.width()));
        let x = |time: f64| view.x_of(time, width).clamp(-20.0, width + 20.0) as f32;
        (x(from), x(until))
    }

    fn bar_bounds(&self, bar: &Bar) -> graphene::Rect {
        let (from, until) = self.across(bar.span.time.0, bar.span.time.1);
        let height = self.lane_height();
        graphene::Rect::new(from, height * bar.lane as f32, until - from, height - GAP)
    }

    fn clip_bounds(&self, clip: &Clip) -> graphene::Rect {
        let (from, until) = self.across(clip.start, clip.start + clip.span.seconds);
        let height = PICTURE_HEIGHT + SOUND_HEIGHT;
        graphene::Rect::new(from, self.row_top(), (until - from - GAP).max(1.0), height)
    }

    fn is_in_sight(&self, bounds: graphene::Rect) -> bool {
        bounds.x() < self.width() as f32 && bounds.x() + bounds.width() > 0.0
    }

    /// The time of a clip under the row, in the clip's own seconds.
    fn stretch(&self, clip: &Clip) -> Stretch {
        let view = self.imp().view.get();
        Stretch {
            start: view.start() - clip.start,
            end: view.end() - clip.start,
            width: f64::from(self.width()),
            height: f64::from(PICTURE_HEIGHT),
            duration: clip.span.seconds,
        }
    }

    fn place_names(&self) {
        let width = self.width() as f32;
        let place = |name: &gtk::Label, bounds: graphene::Rect, before: f32, is_middle: bool| {
            let from = bounds.x().max(0.0) + before;
            let room = (bounds.x() + bounds.width()).min(width) - before - from;
            let (least, natural, ..) = name.measure(gtk::Orientation::Horizontal, -1);
            let (_, height, ..) = name.measure(gtk::Orientation::Vertical, -1);
            let fits = room >= least as f32 && height as f32 <= bounds.height();
            name.set_child_visible(fits);
            if fits {
                let y = if is_middle {
                    bounds.y() + (bounds.height() - height as f32) / 2.0
                } else {
                    bounds.y() + 4.0
                };
                let across = natural.min(room as i32);
                name.size_allocate(
                    &gtk::Allocation::new(from as i32, y as i32, across, height),
                    -1,
                );
            }
        };
        for clip in &*self.imp().clips.borrow() {
            place(&clip.name, self.clip_bounds(clip), 6.0, false);
        }
        for bar in &*self.imp().bars.borrow() {
            place(&bar.name, self.bar_bounds(bar), HANDLE + 4.0, true);
        }
    }

    /// Have what is in sight read and decoded.
    fn ask(&self) {
        let imp = self.imp();
        if self.width() <= 0 || !self.is_mapped() {
            return;
        }
        let clips = imp.clips.borrow();
        let in_sight: Vec<_> = clips
            .iter()
            .filter(|clip| self.is_in_sight(self.clip_bounds(clip)))
            .collect();
        let videos = || {
            let videos = in_sight.iter();
            videos.filter_map(|clip| Some((*clip, clip.span.video.as_ref()?)))
        };
        let shown = imp.view.get().shown();
        let share = shown * f64::from(PICTURE_HEIGHT) * USUAL_ASPECT / f64::from(self.width());
        let is_exact = share < EXACT_UNDER;
        let mut shelves = imp.shelves.borrow_mut();
        shelves.retain(|file, _| videos().any(|(_, video)| video.file == *file));
        let mut wanted = Vec::new();
        for (clip, video) in videos() {
            let aspect = clip.span.aspect();
            // One picture is there already.
            let is_narrow = self.clip_bounds(clip).width() < PICTURE_HEIGHT * aspect as f32 * 1.5;
            if is_narrow {
                continue;
            }
            let places = self.stretch(clip).places(aspect);
            let times = places.map(|place| video.left.position(place.time));
            let shelf = shelves.entry(video.file.clone()).or_default();
            let missing = shelf.missing(times, is_exact);
            wanted.extend(missing.into_iter().map(|time| (video.file.clone(), time)));
        }
        drop(shelves);
        if !wanted.is_empty() && *imp.asked.borrow() != wanted {
            imp.asked.replace(wanted.clone());
            let mut decoder = imp.decoder.borrow_mut();
            let decoder = decoder.get_or_insert_with(|| self.decoder());
            decoder.request_of_several(wanted, is_exact);
        }
        let sounds = videos().filter_map(|(_, video)| Some((&*video.path, video.sound.as_ref()?)));
        let timeline = self.downgrade();
        imp.sounds.borrow().ask(sounds, move |is_all| {
            if let Some(timeline) = timeline.upgrade() {
                timeline.queue_draw();
                if is_all {
                    timeline.ask();
                }
            }
        });
    }

    fn decoder(&self) -> StripFrames {
        let (sender, receiver) = async_channel::bounded::<StripFrame>(64);
        let timeline = self.downgrade();
        glib::spawn_future_local(async move {
            while let Ok(frame) = receiver.recv().await {
                if let Some(timeline) = timeline.upgrade() {
                    timeline.keep(frame);
                }
            }
        });
        StripFrames::new(sender)
    }

    fn keep(&self, frame: StripFrame) {
        let clips = self.imp().clips.borrow();
        let shown = clips.iter().find_map(|clip| {
            let video = clip.span.video.as_ref()?;
            let stretch = self.stretch(clip);
            let middle = f64::midpoint(stretch.start, stretch.end);
            (video.file == frame.file).then(|| video.left.position(middle))
        });
        if let Some(center) = shown
            && let Some(shelf) = self.imp().shelves.borrow_mut().get_mut(&frame.file)
        {
            shelf.keep(frame, center);
            self.queue_draw();
        }
    }

    /// Out of sight it needs no pictures, and reads nothing.
    fn rest(&self) {
        let imp = self.imp();
        imp.decoder.take();
        imp.asked.take();
        imp.shelves.take();
        imp.sounds.take();
    }

    fn draw(&self, snapshot: &gtk::Snapshot) {
        let imp = self.imp();
        let (accent, text) = (self.color(), self.text_color());
        for bar in &*imp.bars.borrow() {
            let bounds = self.bar_bounds(bar);
            if self.is_in_sight(bounds) {
                self.draw_bar(snapshot, bar, bounds, accent);
                self.snapshot_child(&bar.name, snapshot);
            }
        }
        for clip in &*imp.clips.borrow() {
            let bounds = self.clip_bounds(clip);
            if !self.is_in_sight(bounds) || clip.span.seconds <= 0.0 {
                continue;
            }
            let is_open = clip.span.id == imp.open.get();
            let outline = gsk::RoundedRect::from_rect(bounds, RADIUS);
            snapshot.push_rounded_clip(&outline);
            snapshot.append_color(&text.with_alpha(0.07), &bounds);
            self.draw_pictures(snapshot, clip);
            let color = accent.with_alpha(if is_open { 1.0 } else { 0.55 });
            self.draw_sound(snapshot, clip, color);
            snapshot.pop();
            if is_open {
                snapshot.append_border(&outline, &[2.0; 4], &[accent; 4]);
            }
            self.snapshot_child(&clip.name, snapshot);
        }
        let view = imp.view.get();
        let x = view.x_of(imp.position.get(), f64::from(self.width()));
        if view.seconds > 0.0 && (0.0..=f64::from(self.width())).contains(&x) {
            let (x, height) = (x as f32, self.height() as f32);
            let around = if text.red() > 0.5 {
                gdk::RGBA::BLACK
            } else {
                gdk::RGBA::WHITE
            };
            let line = |width: f32| graphene::Rect::new(x - width / 2.0, 0.0, width, height);
            snapshot.append_color(&around.with_alpha(0.8), &line(5.0));
            snapshot.append_color(&text, &line(3.0));
        }
    }

    /// The color of the text around it: its own is that of what is marked.
    fn text_color(&self) -> gdk::RGBA {
        self.parent()
            .map_or_else(|| self.color(), |parent| parent.color())
    }

    fn draw_bar(
        &self,
        snapshot: &gtk::Snapshot,
        bar: &Bar,
        bounds: graphene::Rect,
        accent: gdk::RGBA,
    ) {
        let outline = gsk::RoundedRect::from_rect(bounds, 4.0);
        let is_chosen = bar.span.clip == self.imp().open.get()
            && Some(bar.span.laid) == self.imp().chosen.get();
        snapshot.push_rounded_clip(&outline);
        snapshot.append_color(&accent.with_alpha(0.25), &bounds);
        if is_chosen {
            let handle = |x: f32| graphene::Rect::new(x, bounds.y(), HANDLE, bounds.height());
            snapshot.append_color(&accent, &handle(bounds.x()));
            let last = bounds.x() + bounds.width() - HANDLE;
            snapshot.append_color(&accent, &handle(last.max(bounds.x())));
        }
        snapshot.pop();
        let edge = if is_chosen { 2.0 } else { 1.0 };
        snapshot.append_border(&outline, &[edge; 4], &[accent; 4]);
    }

    fn draw_pictures(&self, snapshot: &gtk::Snapshot, clip: &Clip) {
        let shelves = self.imp().shelves.borrow();
        let video = clip.span.video.as_ref();
        let shelf = video.and_then(|video| Some((video, shelves.get(&video.file)?)));
        snapshot.save();
        snapshot.translate(&graphene::Point::new(0.0, self.row_top()));
        for place in self.stretch(clip).places(clip.span.aspect()) {
            let picture = shelf.and_then(|(video, shelf)| {
                let texture = shelf.nearest(video.left.position(place.time))?;
                video.changed.picture(texture)
            });
            if let Some(picture) = picture.or_else(|| clip.span.still.clone()) {
                place.draw(snapshot, &picture, f64::from(PICTURE_HEIGHT));
            }
        }
        snapshot.restore();
    }

    fn draw_sound(&self, snapshot: &gtk::Snapshot, clip: &Clip, color: gdk::RGBA) {
        let Some(video) = &clip.span.video else {
            return;
        };
        let stretch = self.stretch(clip);
        let half = SOUND_HEIGHT / 2.0;
        let middle = self.row_top() + PICTURE_HEIGHT + half;
        // One line each so many seconds of a piece, so they slide with it.
        let step = SOUND_STEP * (stretch.end - stretch.start) / stretch.width;
        let Some(sound) = &video.sound else {
            return;
        };
        self.imp()
            .sounds
            .borrow()
            .with(&video.path, sound, |peaks| {
                let mut elapsed = 0.0;
                for &(from, until) in video.left.pieces() {
                    let start = elapsed;
                    elapsed += until - from;
                    let first = ((stretch.start - start) / step).floor().max(0.0);
                    let last = ((stretch.end.min(elapsed) - start) / step).ceil();
                    if last <= first {
                        continue;
                    }
                    let heard = (from + first * step, from + last * step);
                    let levels = peaks.levels(heard.0, heard.1, (last - first) as usize);
                    for (index, level) in levels.into_iter().enumerate() {
                        let time = start + (first + index as f64) * step;
                        let reach = (level * (half - 3.0)).max(0.5);
                        let x = stretch.x_of(time) as f32;
                        let line = graphene::Rect::new(x, middle - reach, 2.0, 2.0 * reach);
                        snapshot.append_color(&color, &line);
                    }
                }
            });
    }

    fn send(&self, message: Input) {
        if let Some(input) = self.imp().input.get() {
            let _ = input.send(message);
        }
    }

    fn seek(&self, time: f64) {
        self.send(Input::Cut(CutAction::Seek(time)));
    }

    /// The bar at this point, what of it is there, and when it shows.
    fn bar_at(&self, x: f32, y: f32) -> Option<(u64, Laid, Grasp, (f64, f64))> {
        let bars = self.imp().bars.borrow();
        let near = |bar: &Bar| {
            let bounds = self.bar_bounds(bar);
            let (from, until) = (bounds.x(), bounds.x() + bounds.width());
            let is_there = (bounds.y()..bounds.y() + bounds.height()).contains(&y)
                && (from - REACH..until + REACH).contains(&x);
            // Of one too short for both, the nearer end.
            let (before, after) = ((x - from).abs(), (x - until).abs());
            let grasp = if before.min(after) > REACH {
                Grasp::All
            } else if before < after {
                Grasp::Start
            } else {
                Grasp::Stop
            };
            is_there.then_some((bar.span.clip, bar.span.laid, grasp, bar.span.time))
        };
        let is_chosen = |bar: &&Bar| {
            Some(bar.span.laid) == self.imp().chosen.get() && bar.span.clip == self.imp().open.get()
        };
        let chosen = bars.iter().filter(is_chosen).find_map(near);
        chosen.or_else(|| bars.iter().find_map(near))
    }

    /// The name at this point, where it has no room to be read, and what it is
    /// the name of.
    fn cut_name_at(&self, x: f64, y: f64) -> Option<(String, gdk::Rectangle)> {
        let imp = self.imp();
        if imp.held.get().is_some() {
            return None;
        }
        let point = graphene::Point::new(x as f32, y as f32);
        let (bars, clips) = (imp.bars.borrow(), imp.clips.borrow());
        let bars = bars.iter().map(|bar| (&bar.name, self.bar_bounds(bar)));
        let clips = clips
            .iter()
            .map(|clip| (&clip.name, self.clip_bounds(clip)));
        let (name, bounds) = bars
            .chain(clips)
            .find(|(_, bounds)| bounds.contains_point(&point))?;
        let is_cut = !name.is_child_visible() || name.layout().is_ellipsized();
        is_cut.then(|| {
            let from = bounds.x().max(0.0);
            let until = (bounds.x() + bounds.width()).min(self.width() as f32);
            let area = gdk::Rectangle::new(
                from as i32,
                bounds.y() as i32,
                (until - from) as i32,
                bounds.height() as i32,
            );
            (name.label().into(), area)
        })
    }

    fn time_at(&self, x: f64) -> f64 {
        let view = self.imp().view.get();
        view.time_at(x, f64::from(self.width()))
    }

    fn press(&self, x: f64, y: f64) {
        let imp = self.imp();
        if imp.view.get().seconds <= 0.0 {
            return;
        }
        let time = self.time_at(x);
        let Some((clip, laid, grasp, shown)) = self.bar_at(x as f32, y as f32) else {
            imp.held.set(Some(Held::Playhead));
            self.seek(time);
            return;
        };
        self.send(Input::Laid(LaidAct::ChooseIn(clip, laid)));
        // Another clip has to be opened first.
        if clip == imp.open.get() {
            let end = if grasp == Grasp::Stop {
                shown.1
            } else {
                shown.0
            };
            imp.held.set(Some(Held::Bar(grasp, end - time)));
        }
    }

    fn drag(&self, x: f64) {
        let time = self.time_at(x);
        match self.imp().held.get() {
            Some(Held::Playhead) => self.seek(time),
            Some(Held::Bar(grasp, before)) => {
                let (view, width) = (self.imp().view.get(), f64::from(self.width()));
                let position = self.imp().position.get();
                let told = time + before;
                let from_playhead = view.x_of(told, width) - view.x_of(position, width);
                let told = if from_playhead.abs() < SNAP {
                    position
                } else {
                    told
                };
                self.send(Input::Laid(LaidAct::Time(grasp, told)));
            }
            None => {}
        }
    }

    fn install_controllers(&self) {
        big_gtk_kit::tooltip::set_area_tips(self, |timeline, x, y| {
            timeline.downcast_ref::<Self>()?.cut_name_at(x, y)
        });
        let of = |widget: Option<gtk::Widget>| widget.and_downcast::<Self>();
        let motion = gtk::EventControllerMotion::new();
        motion.connect_motion(move |motion, x, y| {
            let Some(timeline) = of(motion.widget()) else {
                return;
            };
            timeline.imp().pointer.set(Some(x));
            if timeline.imp().held.get().is_none() {
                let bar = timeline.bar_at(x as f32, y as f32);
                timeline.set_cursor_from_name(bar.map(|(_, _, grasp, _)| match grasp {
                    Grasp::Start | Grasp::Stop => "ew-resize",
                    Grasp::All => "grab",
                }));
            }
        });
        motion.connect_leave(move |motion| {
            if let Some(timeline) = of(motion.widget()) {
                timeline.imp().pointer.set(None);
            }
        });
        self.add_controller(motion);

        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin(move |drag, x, y| {
            if let Some(timeline) = of(drag.widget()) {
                drag.set_state(gtk::EventSequenceState::Claimed);
                timeline.press(x, y);
            }
        });
        drag.connect_drag_update(move |drag, by, _| {
            if let (Some(timeline), Some((x, _))) = (of(drag.widget()), drag.start_point()) {
                timeline.drag(x + by);
            }
        });
        drag.connect_drag_end(move |drag, _, _| {
            if let Some(timeline) = of(drag.widget()) {
                timeline.imp().held.set(None);
            }
        });
        self.add_controller(drag);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        scroll.connect_scroll(move |scroll, dx, dy| {
            let Some(timeline) = of(scroll.widget()) else {
                return glib::Propagation::Proceed;
            };
            let state = scroll.current_event_state();
            let is_sideways = dx.abs() > dy.abs();
            let view = timeline.imp().view.get();
            if is_sideways || state.contains(gdk::ModifierType::SHIFT_MASK) {
                let by = if is_sideways { dx } else { dy };
                let start = view.start() + by * PAN_STEP * view.shown();
                timeline.look(|view| view.show_from(start));
            } else {
                let width = f64::from(timeline.width().max(1));
                let anchor = timeline.imp().pointer.get().map_or(0.5, |x| x / width);
                timeline.zoom_around(view.zoom() * ZOOM_STEP.powf(-dy), anchor);
            }
            glib::Propagation::Stop
        });
        self.add_controller(scroll);

        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |keys, key, _, state| {
            let Some(timeline) = of(keys.widget()) else {
                return glib::Propagation::Proceed;
            };
            if !state.contains(gdk::ModifierType::CONTROL_MASK) {
                return glib::Propagation::Proceed;
            }
            match key {
                gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => timeline.zoom_by_step(true),
                gdk::Key::minus | gdk::Key::KP_Subtract => timeline.zoom_by_step(false),
                gdk::Key::_0 | gdk::Key::KP_0 => timeline.zoom_to(1.0),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        self.add_controller(keys);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_shows_together_lies_in_lanes() {
        let times = [(5.0, 9.0), (0.0, 5.0), (3.0, 8.0), (8.0, 9.0)];
        assert_eq!(lanes(&times), (vec![0, 0, 1, 1], 2));
        assert_eq!(lanes(&[]), (vec![], 0));
    }
}
