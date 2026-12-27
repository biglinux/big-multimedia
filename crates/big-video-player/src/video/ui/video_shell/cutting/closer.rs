//! Twenty seconds around one edge of a part, whatever the video's length: the
//! pictures and the sound slide under a line that stays, which is where the
//! edge is. A drag moves them, and the arrow keys as on the other strip.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use big_media_convert::{Cancel, Cut, Peaks, audio_tracks, peaks_within};
use big_relm4_components::task::spawn_blocking_result;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene};

use super::CutAction;
use super::edge_control::{describe, follow_keys};
use super::parts::Edge;
use super::pictures::{Changed, Pictures, Stretch};
use super::stripes;
use crate::player::mpv_backend::{TrackMetadata, TrackStream};
use big_media_components::time::playback_time;

const PICTURE_HEIGHT: i32 = 68;
const SOUND_HEIGHT: i32 = 36;
/// Seconds shown on each side of the edge.
const AROUND: f64 = 10.0;
/// Seconds of sound read on each side, so a drag of some seconds has it.
const SOUND_AROUND: f64 = 30.0;
/// Pixels from one bar of the sound to the next.
const BAR_STEP: f64 = 3.0;

/// The edge shown and what is around it.
#[derive(Clone, Debug)]
pub(super) struct CloserView {
    pub(super) id: u64,
    pub(super) edge: Edge,
    pub(super) number: usize,
    pub(super) time: f64,
    pub(super) leaving: Vec<(f64, f64)>,
    pub(super) duration: f64,
}

/// The sound track to draw: a file and the track's place among its sounds.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::video::ui) struct SoundSource {
    pub(in crate::video::ui) path: PathBuf,
    pub(in crate::video::ui) track: usize,
}

impl SoundSource {
    /// The sound of `file` that plays, or its first with the sound off, going
    /// by its `tracks`.
    pub(in crate::video::ui) fn playing(file: &Path, tracks: &[TrackMetadata]) -> Option<Self> {
        if !tracks.iter().any(|track| track.track_type == "audio") {
            return None;
        }
        let stream = TrackStream::selected(tracks, "audio").unwrap_or(TrackStream {
            file: None,
            index: 0,
        });
        let path = match &stream.file {
            Some(file) => big_media_engines::url::local_path(file)?,
            None => file.to_owned(),
        };
        Some(Self {
            path,
            track: stream.index,
        })
    }
}

/// The sound read around an edge.
#[derive(Default)]
pub struct NearSound {
    source: RefCell<Option<SoundSource>>,
    /// Where it was read, with nothing when it could not be.
    read: RefCell<Option<(Cut, Option<Peaks>)>>,
    is_reading: Cell<bool>,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Closer {
        pub(super) view: RefCell<Option<CloserView>>,
        pub(super) pictures: Pictures,
        pub(super) sound: NearSound,
        pub(super) from: RefCell<Option<gtk::Label>>,
        pub(super) to: RefCell<Option<gtk::Label>>,
        /// The edge's time where a drag began.
        pub(super) dragged_from: Cell<f64>,
        pub(super) act: RefCell<Option<Rc<dyn Fn(CutAction)>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Closer {
        const NAME: &'static str = "BigVideoCloser";
        type Type = super::Closer;
        type ParentType = gtk::Widget;
        // GTK exposes the AT-SPI Value interface only on an AccessibleRange.
        type Interfaces = (gtk::AccessibleRange,);

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("closer");
            klass.set_accessible_role(gtk::AccessibleRole::Slider);
        }
    }

    impl ObjectImpl for Closer {
        fn constructed(&self) {
            self.parent_constructed();
            let closer = self.obj();
            closer.set_hexpand(true);
            closer.set_focusable(true);
            closer.set_overflow(gtk::Overflow::Hidden);
            closer.set_cursor_from_name(Some("grab"));
            for slot in [&self.from, &self.to] {
                let label = gtk::Label::builder()
                    .css_classes(["part-number", "numeric"])
                    .can_target(false)
                    .accessible_role(gtk::AccessibleRole::Presentation)
                    .build();
                label.set_parent(&*closer);
                slot.replace(Some(label));
            }
            closer.install_controllers();
        }

        fn dispose(&self) {
            for slot in [&self.from, &self.to] {
                if let Some(label) = slot.take() {
                    label.unparent();
                }
            }
        }
    }

    impl WidgetImpl for Closer {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            if orientation == gtk::Orientation::Horizontal {
                return (160, 640, -1, -1);
            }
            let height = PICTURE_HEIGHT + SOUND_HEIGHT;
            (height, height, -1, -1)
        }

        fn size_allocate(&self, width: i32, _height: i32, _baseline: i32) {
            const INSET: i32 = 8;
            if let Some(stretch) = self.obj().stretch() {
                self.pictures.ask(stretch);
            }
            for (slot, is_end) in [(&self.from, false), (&self.to, true)] {
                if let Some(label) = &*slot.borrow() {
                    let (_, label_width, ..) = label.measure(gtk::Orientation::Horizontal, -1);
                    let (_, label_height, ..) =
                        label.measure(gtk::Orientation::Vertical, label_width);
                    let x = if is_end {
                        width - INSET - label_width
                    } else {
                        INSET
                    };
                    label.size_allocate(
                        &gtk::Allocation::new(x, INSET, label_width, label_height),
                        -1,
                    );
                }
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let closer = self.obj();
            let (Some(stretch), Some(view)) = (closer.stretch(), &*self.view.borrow()) else {
                return;
            };
            let (width, pictures) = (closer.width() as f32, PICTURE_HEIGHT as f32);
            snapshot.push_clip(&graphene::Rect::new(0.0, 0.0, width, pictures));
            self.pictures.draw(snapshot, stretch);
            for &(from, to) in &view.leaving {
                let x = stretch.x_of(from.max(stretch.start)) as f32;
                let end = stretch.x_of(to.min(stretch.end)) as f32;
                stripes::draw(snapshot, graphene::Rect::new(x, 0.0, end - x, pictures));
            }
            snapshot.pop();
            closer.draw_sound(snapshot, stretch);
            for label in [&self.from, &self.to] {
                if let Some(label) = &*label.borrow() {
                    closer.snapshot_child(label, snapshot);
                }
            }
            let (middle, height) = (width / 2.0, closer.height() as f32);
            snapshot.append_color(
                &gdk::RGBA::WHITE,
                &graphene::Rect::new(middle - 4.0, 0.0, 8.0, height),
            );
            snapshot.append_color(
                &closer.color(),
                &graphene::Rect::new(middle - 2.0, 0.0, 4.0, height),
            );
        }
    }
    impl AccessibleImpl for Closer {}
    impl AccessibleRangeImpl for Closer {
        fn set_current_value(&self, value: f64) -> bool {
            self.obj().move_to(value);
            true
        }
    }
}

glib::wrapper! {
    pub struct Closer(ObjectSubclass<imp::Closer>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::AccessibleRange, gtk::Buildable, gtk::ConstraintTarget;
}

impl Closer {
    /// An empty strip that reports what the person does through `act`.
    pub(super) fn new(act: &Rc<dyn Fn(CutAction)>) -> Self {
        let closer: Self = glib::Object::new();
        closer.imp().act.replace(Some(Rc::clone(act)));
        closer
    }

    /// The local file whose pictures it shows and the sound track playing, or
    /// none, which frees them.
    pub(super) fn set_source(&self, file: Option<String>, sound: Option<SoundSource>) {
        let imp = self.imp();
        let closer = self.downgrade();
        imp.pictures.set_file(file, true, move |frame| {
            if let Some(closer) = closer.upgrade()
                && let Some(stretch) = closer.stretch()
                && closer.imp().pictures.keep(frame, stretch)
            {
                closer.queue_draw();
            }
        });
        if *imp.sound.source.borrow() != sound {
            imp.sound.source.replace(sound);
            imp.sound.read.take();
        }
    }

    pub(super) fn show_changed(&self, changed: Option<Changed>) {
        if self.imp().pictures.show_changed(changed) {
            self.queue_allocate();
            self.queue_draw();
        }
    }

    pub(super) fn show_view(&self, view: CloserView) {
        describe(self, view.number, view.edge, view.time, view.duration);
        let imp = self.imp();
        for (slot, time) in [
            (&imp.from, view.time - AROUND),
            (&imp.to, view.time + AROUND),
        ] {
            if let Some(label) = &*slot.borrow() {
                label.set_visible((0.0..=view.duration).contains(&time));
                label.set_label(&playback_time(time));
            }
        }
        imp.view.replace(Some(view));
        self.read_sound();
        self.queue_allocate();
        self.queue_draw();
    }

    fn stretch(&self) -> Option<Stretch> {
        let view = self.imp().view.borrow();
        let view = view.as_ref()?;
        Some(Stretch {
            start: view.time - AROUND,
            end: view.time + AROUND,
            width: f64::from(self.width()),
            height: f64::from(PICTURE_HEIGHT),
            duration: view.duration,
        })
    }

    /// Read the sound around the edge unless what was read still covers it.
    fn read_sound(&self) {
        let sound = &self.imp().sound;
        let (Some(source), Some(stretch)) = (sound.source.borrow().clone(), self.stretch()) else {
            return;
        };
        let (from, to) = (stretch.start.max(0.0), stretch.end.min(stretch.duration));
        let is_covered = sound
            .read
            .borrow()
            .as_ref()
            .is_some_and(|(read, _)| read.start <= from && to <= read.stop);
        if is_covered || from >= to || sound.is_reading.replace(true) {
            return;
        }
        let middle = f64::midpoint(stretch.start, stretch.end);
        let part = Cut {
            start: (middle - SOUND_AROUND).max(0.0),
            stop: (middle + SOUND_AROUND).min(stretch.duration),
        };
        let asked = source.clone();
        let closer = self.downgrade();
        spawn_blocking_result(
            move || {
                let cancel = Cancel::default();
                let tracks = audio_tracks(&asked.path, &cancel)?;
                let track = tracks.get(asked.track);
                track
                    .map(|track| peaks_within(&asked.path, track, part, &cancel))
                    .transpose()
            },
            move |peaks| {
                let Some(closer) = closer.upgrade() else {
                    return;
                };
                let sound = &closer.imp().sound;
                sound.is_reading.set(false);
                if *sound.source.borrow() == Some(source) {
                    let peaks = peaks.unwrap_or_else(|error| {
                        log::warn!("the sound around the edge could not be read: {error:?}");
                        None
                    });
                    sound.read.replace(Some((part, peaks)));
                    closer.queue_draw();
                }
                // The edge may have gone on meanwhile.
                closer.read_sound();
            },
        );
    }

    fn draw_sound(&self, snapshot: &gtk::Snapshot, stretch: Stretch) {
        let read = self.imp().sound.read.borrow();
        let Some((part, Some(peaks))) = &*read else {
            return;
        };
        let bars = (stretch.width / BAR_STEP) as usize;
        let levels = peaks.levels(
            (stretch.start - part.start).max(0.0),
            stretch.end - part.start,
            bars,
        );
        // Before the video's start the levels begin later on the strip.
        let first = stretch.x_of(stretch.start.max(part.start));
        let step = (stretch.width - first) / bars.max(1) as f64;
        let half = SOUND_HEIGHT as f32 / 2.0;
        let middle = PICTURE_HEIGHT as f32 + half;
        let color = super::reel::tray_text_color(self.upcast_ref()).with_alpha(0.85);
        for (index, level) in levels.into_iter().enumerate() {
            let reach = (level * (half - 2.0)).max(0.5);
            let x = (first + step * index as f64) as f32;
            snapshot.append_color(
                &color,
                &graphene::Rect::new(x, middle - reach, 1.5, 2.0 * reach),
            );
        }
    }

    fn act(&self, action: impl FnOnce(u64, Edge) -> CutAction) {
        let imp = self.imp();
        let shown = imp.view.borrow().as_ref().map(|view| (view.id, view.edge));
        let act = imp.act.borrow().clone();
        if let (Some((id, edge)), Some(act)) = (shown, act) {
            act(action(id, edge));
        }
    }

    fn move_to(&self, time: f64) {
        self.act(|id, edge| CutAction::MoveEdge { id, edge, time });
    }

    /// The pictures follow the pointer, so the edge moves the other way.
    fn install_controllers(&self) {
        follow_keys(self, |closer, step| {
            closer.act(|id, edge| CutAction::StepEdge { id, edge, step });
        });
        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin({
            let closer = self.downgrade();
            move |gesture, _, _| {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                if let Some(closer) = closer.upgrade() {
                    let time = closer.imp().view.borrow().as_ref().map(|view| view.time);
                    closer.imp().dragged_from.set(time.unwrap_or_default());
                    closer.set_cursor_from_name(Some("grabbing"));
                    closer.grab_focus();
                }
            }
        });
        drag.connect_drag_update({
            let closer = self.downgrade();
            move |_, offset, _| {
                if let Some(closer) = closer.upgrade()
                    && let Some(stretch) = closer.stretch()
                {
                    let from = closer.imp().dragged_from.get();
                    closer.move_to(from - offset * stretch.seconds_per_pixel());
                }
            }
        });
        drag.connect_drag_end({
            let closer = self.downgrade();
            move |_, _, _| {
                if let Some(closer) = closer.upgrade() {
                    closer.set_cursor_from_name(Some("grab"));
                }
            }
        });
        self.add_controller(drag);
    }
}
