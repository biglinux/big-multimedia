//! The thumbnail strip of edit mode: frames of a stretch of the video around
//! the selected part or the playhead, the numbered cuts over them, the cut
//! being marked, and a handle at each end of a cut. Handles are sliders a
//! person drags or moves with the arrow keys (Shift for a frame); a drag over
//! the frames outside the cuts marks a new one.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};

use big_media_runtime::player::thumbnail::{StripFrame, StripFrames};
use big_player_ui::cut_list::Cut;

use super::EditAction;
use super::clock::{clock_text, step_frames};
use super::parts::{Edge, strip_window};
use crate::i18n::i18n;

const STRIP_HEIGHT: i32 = 44;
const HANDLE_WIDTH: i32 = 12;
/// How far the pointer moves over the frames before a press becomes a drag
/// that marks a cut, in pixels.
const DRAG_CUT_THRESHOLD: f64 = 8.0;
/// Seconds an arrow key moves a handle; Shift moves a frame.
const HANDLE_STEP: f64 = 1.0;
/// Frames kept for the strip of one file, nearest the shown stretch first.
const MAX_TILES: usize = 240;

/// What the strip shows, from the shell's parts and playback.
#[derive(Clone, Debug, Default)]
pub(super) struct StripView {
    pub(super) parts: Vec<Cut>,
    pub(super) selected: Option<u64>,
    /// The start of the cut being marked, which runs to the playhead.
    pub(super) pending: Option<f64>,
    pub(super) remove: bool,
    pub(super) playhead: f64,
    pub(super) duration: f64,
    pub(super) fps: f64,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct PartStrip {
        pub(super) view: RefCell<StripView>,
        /// The stretch of video shown, in seconds.
        pub(super) window: Cell<(f64, f64)>,
        /// The part, as it was, the window was last framed on.
        pub(super) framed: Cell<Option<(u64, f64, f64)>>,
        /// Decoded frames of `file` by millisecond.
        pub(super) tiles: RefCell<BTreeMap<i64, gdk::Texture>>,
        pub(super) requested: RefCell<Vec<i64>>,
        pub(super) file: RefCell<Option<String>>,
        pub(super) frames: RefCell<Option<StripFrames>>,
        pub(super) handles: RefCell<Vec<super::PartHandle>>,
        pub(super) marks: RefCell<Vec<gtk::Widget>>,
        /// The cut being marked, by New Cut or by a drag over the frames.
        pub(super) pending_mark: RefCell<Option<gtk::Widget>>,
        /// A drag over the frames marking a cut: where it started and where
        /// it is, in seconds.
        pub(super) drag_cut: Cell<Option<(f64, f64)>>,
        pub(super) dragging: Cell<bool>,
        pub(super) act: RefCell<Option<Rc<dyn Fn(EditAction)>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PartStrip {
        const NAME: &'static str = "BigVideoPartStrip";
        type Type = super::PartStrip;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("part-strip");
            klass.set_accessible_role(gtk::AccessibleRole::Group);
        }
    }

    impl ObjectImpl for PartStrip {
        fn constructed(&self) {
            self.parent_constructed();
            let strip = self.obj();
            strip.set_hexpand(true);
            strip.set_overflow(gtk::Overflow::Hidden);
            let pending: gtk::Widget = gtk::Box::builder()
                .css_name("part")
                .css_classes(["pending"])
                .can_target(false)
                .accessible_role(gtk::AccessibleRole::Presentation)
                .build()
                .upcast();
            pending.set_parent(&*strip);
            pending.set_child_visible(false);
            self.pending_mark.replace(Some(pending));
            strip.install_pointer();
        }

        fn dispose(&self) {
            for handle in self.handles.take() {
                handle.unparent();
            }
            for mark in self.marks.take() {
                mark.unparent();
            }
            if let Some(pending) = self.pending_mark.take() {
                pending.unparent();
            }
        }
    }

    impl WidgetImpl for PartStrip {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            match orientation {
                gtk::Orientation::Horizontal => (160, 640, -1, -1),
                _ => (STRIP_HEIGHT, STRIP_HEIGHT, -1, -1),
            }
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let strip = self.obj();
            strip.request_tiles(width, height);
            let view = self.view.borrow();
            if let Some(pending) = self.pending_mark.borrow().as_ref() {
                let span = self
                    .drag_cut
                    .get()
                    .or_else(|| view.pending.map(|start| (start, view.playhead)));
                pending.set_child_visible(span.is_some());
                if let Some((from, to)) = span {
                    let x0 = strip.x_of(from.min(to), width).round() as i32;
                    let x1 = strip.x_of(from.max(to), width).round() as i32;
                    let _ = pending.measure(gtk::Orientation::Horizontal, -1);
                    pending
                        .size_allocate(&gtk::Allocation::new(x0, 0, (x1 - x0).max(2), height), -1);
                }
            }
            let marks = self.marks.borrow();
            let handles = self.handles.borrow();
            for (index, part) in view.parts.iter().enumerate() {
                let x0 = strip.x_of(part.start, width).round() as i32;
                let x1 = strip.x_of(part.end, width).round() as i32;
                let shown = x1 > -HANDLE_WIDTH && x0 < width + HANDLE_WIDTH;
                let (left, right) = (x0.max(-HANDLE_WIDTH), x1.min(width + HANDLE_WIDTH));
                let pieces = [
                    marks
                        .get(index)
                        .map(|mark| (mark, left, (right - left).max(1))),
                    handles
                        .get(index * 2)
                        .map(|handle| (handle.upcast_ref(), x0 - HANDLE_WIDTH, HANDLE_WIDTH)),
                    handles
                        .get(index * 2 + 1)
                        .map(|handle| (handle.upcast_ref(), x1, HANDLE_WIDTH)),
                ];
                for (child, x, child_width) in pieces.into_iter().flatten() {
                    child.set_child_visible(shown);
                    let _ = child.measure(gtk::Orientation::Horizontal, -1);
                    child.size_allocate(&gtk::Allocation::new(x, 0, child_width, height), -1);
                }
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let strip = self.obj();
            let (width, height) = (strip.width(), strip.height());
            let bounds = graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
            snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(bounds, 6.0));
            strip.draw_tiles(snapshot, width, height);
            let view = self.view.borrow();
            if !view.remove && !view.parts.is_empty() {
                // What saving drops lies dimmed: everything outside the parts.
                let shade = gdk::RGBA::new(0.0, 0.0, 0.0, 0.55);
                let mut from = 0.0_f32;
                for part in &view.parts {
                    let x0 = strip.x_of(part.start, width) as f32;
                    if x0 > from {
                        snapshot.append_color(
                            &shade,
                            &graphene::Rect::new(from, 0.0, x0 - from, height as f32),
                        );
                    }
                    from = from.max(strip.x_of(part.end, width) as f32);
                }
                if (width as f32) > from {
                    snapshot.append_color(
                        &shade,
                        &graphene::Rect::new(from, 0.0, width as f32 - from, height as f32),
                    );
                }
            }
            snapshot.pop();
            for mark in self.marks.borrow().iter() {
                strip.snapshot_child(mark, snapshot);
            }
            if let Some(pending) = self.pending_mark.borrow().as_ref() {
                strip.snapshot_child(pending, snapshot);
            }
            let x = strip.x_of(view.playhead, width) as f32;
            if (0.0..=width as f32).contains(&x) {
                let h = height as f32;
                snapshot.append_color(
                    &gdk::RGBA::new(0.0, 0.0, 0.0, 0.5),
                    &graphene::Rect::new(x - 2.0, 0.0, 4.0, h),
                );
                snapshot.append_color(
                    &gdk::RGBA::WHITE,
                    &graphene::Rect::new(x - 1.0, 0.0, 2.0, h),
                );
            }
            for handle in self.handles.borrow().iter() {
                strip.snapshot_child(handle, snapshot);
            }
        }
    }
}

glib::wrapper! {
    pub struct PartStrip(ObjectSubclass<imp::PartStrip>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl PartStrip {
    /// An empty strip that reports what the person does through `act`.
    pub(super) fn new(act: Rc<dyn Fn(EditAction)>) -> Self {
        let strip: Self = glib::Object::new();
        strip.update_property(&[gtk::accessible::Property::Label(&i18n("Cuts"))]);
        strip.imp().act.replace(Some(act));
        strip
    }

    fn act(&self, action: EditAction) {
        let act = self.imp().act.borrow().clone();
        if let Some(act) = act {
            act(action);
        }
    }

    /// The local file whose frames fill the strip; `None` stops asking for them.
    pub(super) fn set_file(&self, file: Option<String>) {
        let imp = self.imp();
        if *imp.file.borrow() == file {
            return;
        }
        imp.tiles.borrow_mut().clear();
        imp.requested.borrow_mut().clear();
        imp.framed.set(None);
        imp.window.set((0.0, 0.0));
        if file.is_some() && imp.frames.borrow().is_none() {
            imp.frames.replace(Some(self.start_frames()));
        }
        imp.file.replace(file);
        self.queue_allocate();
    }

    /// The decoder, and the loop that puts its frames on the strip while the
    /// strip lives.
    fn start_frames(&self) -> StripFrames {
        let (sender, receiver) = async_channel::bounded::<StripFrame>(64);
        let strip = self.downgrade();
        glib::spawn_future_local(async move {
            while let Ok(frame) = receiver.recv().await {
                let Some(strip) = strip.upgrade() else {
                    break;
                };
                strip.add_tile(frame);
            }
        });
        StripFrames::new(sender)
    }

    fn add_tile(&self, frame: StripFrame) {
        let imp = self.imp();
        if imp.file.borrow().as_deref() != Some(frame.file.as_str()) {
            return;
        }
        let key = (frame.time * 1000.0).round() as i64;
        let mut tiles = imp.tiles.borrow_mut();
        tiles.insert(key, frame.into_texture().upcast());
        if tiles.len() > MAX_TILES {
            let (start, end) = imp.window.get();
            let center = ((start + end) * 500.0) as i64;
            let farthest = tiles.keys().copied().max_by_key(|key| (key - center).abs());
            if let Some(farthest) = farthest {
                tiles.remove(&farthest);
            }
        }
        drop(tiles);
        self.queue_draw();
    }

    /// Show `view`; the stretch shown follows a newly selected part, and the
    /// playhead when it leaves the stretch.
    pub(super) fn set_view(&self, view: StripView) {
        let imp = self.imp();
        if imp.dragging.get() {
            imp.view.borrow_mut().playhead = view.playhead;
            self.queue_draw();
            return;
        }
        let selected = view
            .selected
            .and_then(|id| view.parts.iter().find(|part| part.id == id).copied());
        let (start, end) = imp.window.get();
        let window = match selected {
            Some(part) if imp.framed.get() != Some((part.id, part.start, part.end)) => {
                imp.framed.set(Some((part.id, part.start, part.end)));
                Some(strip_window(view.duration, (part.start, part.end)))
            }
            _ if end <= start || view.playhead < start || view.playhead > end => {
                Some(strip_window(view.duration, (view.playhead, view.playhead)))
            }
            _ => None,
        };
        if let Some(window) = window {
            imp.window.set(window);
        }
        if selected.is_none() {
            imp.framed.set(None);
        }
        if view.remove {
            self.add_css_class("remove");
        } else {
            self.remove_css_class("remove");
        }
        self.sync_children(&view);
        imp.view.replace(view);
        self.queue_allocate();
        self.queue_draw();
    }

    /// Move the playhead only: a redraw when it moved half a pixel.
    pub(super) fn set_playhead(&self, playhead: f64) {
        let imp = self.imp();
        let width = self.width();
        let before = self.x_of(imp.view.borrow().playhead, width);
        imp.view.borrow_mut().playhead = playhead;
        let (start, end) = imp.window.get();
        if !imp.dragging.get() && (playhead < start || playhead > end) {
            let view = imp.view.borrow().clone();
            self.set_view(view);
        } else if (self.x_of(playhead, width) - before).abs() >= 0.5 {
            // The cut being marked runs to the playhead.
            if imp.view.borrow().pending.is_some() {
                self.queue_allocate();
            }
            self.queue_draw();
        }
    }

    /// One mark and two handles per part, reused by place so a focused handle
    /// keeps the focus while its part changes.
    fn sync_children(&self, view: &StripView) {
        let imp = self.imp();
        let mut marks = imp.marks.borrow_mut();
        let mut handles = imp.handles.borrow_mut();
        while marks.len() > view.parts.len() {
            if let Some(mark) = marks.pop() {
                mark.unparent();
            }
        }
        while handles.len() > view.parts.len() * 2 {
            if let Some(handle) = handles.pop() {
                handle.unparent();
            }
        }
        while marks.len() < view.parts.len() {
            let mark = gtk::Box::builder()
                .css_name("part")
                .can_target(false)
                .accessible_role(gtk::AccessibleRole::Presentation)
                .build();
            // The cut's number, as the Cuts card lists it.
            mark.append(
                &gtk::Label::builder()
                    .css_classes(["cut-number", "caption-heading"])
                    .halign(gtk::Align::Start)
                    .valign(gtk::Align::Start)
                    .build(),
            );
            let mark: gtk::Widget = mark.upcast();
            mark.insert_before(self, handles.first());
            marks.push(mark);
        }
        while handles.len() < view.parts.len() * 2 {
            let edge = if handles.len().is_multiple_of(2) {
                Edge::Start
            } else {
                Edge::End
            };
            let handle = PartHandle::new(edge);
            handle.set_parent(self);
            handles.push(handle);
        }
        for (index, part) in view.parts.iter().enumerate() {
            let selected = view.selected == Some(part.id);
            if let Some(mark) = marks.get(index) {
                set_class(mark, "selected", selected);
                if let Some(number) = mark.first_child().and_downcast::<gtk::Label>() {
                    number.set_label(&(index + 1).to_string());
                }
            }
            for handle in &handles[index * 2..index * 2 + 2] {
                handle.show_part(part, index + 1, view.duration);
                set_class(handle.upcast_ref(), "selected", selected);
            }
        }
    }

    /// Where `time` falls on the strip, `width` wide.
    fn x_of(&self, time: f64, width: i32) -> f64 {
        let (start, end) = self.imp().window.get();
        if end <= start {
            return 0.0;
        }
        (time - start) / (end - start) * f64::from(width)
    }

    fn time_of(&self, x: f64) -> f64 {
        let (start, end) = self.imp().window.get();
        let width = f64::from(self.width().max(1));
        (start + x / width * (end - start)).clamp(0.0, self.imp().view.borrow().duration)
    }

    fn seconds_per_pixel(&self) -> f64 {
        let (start, end) = self.imp().window.get();
        (end - start) / f64::from(self.width().max(1))
    }

    /// The tiles across `width`, each about 16:9 at the strip's height.
    fn tile_times(&self, width: i32, height: i32) -> Vec<f64> {
        let (start, end) = self.imp().window.get();
        if end <= start || width <= 0 || height <= 0 {
            return Vec::new();
        }
        let count = (f64::from(width) / (f64::from(height) * 16.0 / 9.0))
            .ceil()
            .max(1.0);
        let step = (end - start) / count;
        (0..count as usize)
            .map(|index| start + (index as f64 + 0.5) * step)
            .collect()
    }

    fn request_tiles(&self, width: i32, height: i32) {
        let imp = self.imp();
        let Some(file) = imp.file.borrow().clone() else {
            return;
        };
        let times = self.tile_times(width, height);
        let keys: Vec<i64> = times
            .iter()
            .map(|time| (time * 1000.0).round() as i64)
            .collect();
        if *imp.requested.borrow() == keys {
            return;
        }
        let tiles = imp.tiles.borrow();
        let missing: Vec<f64> = times
            .iter()
            .zip(&keys)
            .filter(|(_, key)| !tiles.contains_key(key))
            .map(|(time, _)| *time)
            .collect();
        drop(tiles);
        imp.requested.replace(keys);
        if let Some(frames) = imp.frames.borrow().as_ref()
            && !missing.is_empty()
        {
            frames.request(&file, missing);
        }
    }

    /// Each tile shows its frame, or the nearest one decoded while it comes.
    fn draw_tiles(&self, snapshot: &gtk::Snapshot, width: i32, height: i32) {
        let times = self.tile_times(width, height);
        if times.is_empty() {
            return;
        }
        let tiles = self.imp().tiles.borrow();
        let tile_width = width as f32 / times.len() as f32;
        let empty = gdk::RGBA::new(0.5, 0.5, 0.5, 0.2);
        for (index, time) in times.iter().enumerate() {
            let rect = graphene::Rect::new(
                index as f32 * tile_width,
                0.0,
                tile_width + 0.5,
                height as f32,
            );
            let key = (time * 1000.0).round() as i64;
            let below = tiles.range(..=key).next_back();
            let above = tiles.range(key..).next();
            let nearest = match (below, above) {
                (Some(below), Some(above)) => Some(if key - below.0 <= above.0 - key {
                    below
                } else {
                    above
                }),
                (one, other) => one.or(other),
            };
            match nearest {
                Some((_, texture)) => snapshot.append_texture(texture, &rect),
                None => snapshot.append_color(&empty, &rect),
            }
        }
    }

    /// A press selects the cut under it and seeks there; a drag inside a cut
    /// scrubs, and one over the frames outside the cuts marks a new cut.
    fn install_pointer(&self) {
        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin({
            let strip = self.downgrade();
            move |gesture, x, _| {
                // Claimed, so the press neither moves the window nor counts
                // toward a double-click into fullscreen.
                gesture.set_state(gtk::EventSequenceState::Claimed);
                if let Some(strip) = strip.upgrade() {
                    let time = strip.time_of(x);
                    let part = strip
                        .imp()
                        .view
                        .borrow()
                        .parts
                        .iter()
                        .find(|part| part.start <= time && time < part.end)
                        .map(|part| part.id);
                    if let Some(id) = part {
                        strip.act(EditAction::Select(id));
                    }
                    strip.imp().drag_cut.set(None);
                    strip.act(EditAction::Seek(time));
                }
            }
        });
        drag.connect_drag_update({
            let strip = self.downgrade();
            move |gesture, offset_x, _| {
                let (Some(strip), Some((x, _))) = (strip.upgrade(), gesture.start_point()) else {
                    return;
                };
                let (from, to) = (strip.time_of(x), strip.time_of(x + offset_x));
                let imp = strip.imp();
                let outside = !imp
                    .view
                    .borrow()
                    .parts
                    .iter()
                    .any(|part| part.start <= from && from < part.end);
                if imp.drag_cut.get().is_some() || (outside && offset_x.abs() >= DRAG_CUT_THRESHOLD)
                {
                    imp.drag_cut.set(Some((from, to)));
                    strip.queue_allocate();
                }
                strip.act(EditAction::Seek(to));
            }
        });
        drag.connect_drag_end({
            let strip = self.downgrade();
            move |_, _, _| {
                if let Some(strip) = strip.upgrade()
                    && let Some((from, to)) = strip.imp().drag_cut.take()
                {
                    strip.queue_allocate();
                    strip.act(EditAction::DragCut {
                        start: from.min(to),
                        end: from.max(to),
                    });
                }
            }
        });
        self.add_controller(drag);
    }

    /// A handle moved by the person: the drawn part follows at once, and the
    /// shell hears the new time on `done`.
    fn move_handle(&self, handle: &PartHandle, time: f64, done: bool) {
        let imp = self.imp();
        let Some(id) = handle.imp().part.get() else {
            return;
        };
        let edge = handle.imp().edge.get();
        imp.dragging.set(!done);
        {
            let mut view = imp.view.borrow_mut();
            if let Some(part) = view.parts.iter_mut().find(|part| part.id == id) {
                match edge {
                    Edge::Start => part.start = time.min(part.end),
                    Edge::End => part.end = time.max(part.start),
                }
            }
        }
        self.queue_allocate();
        self.queue_draw();
        self.act(EditAction::Seek(time));
        if done {
            self.act(EditAction::MoveEdge { id, edge, time });
        }
    }
}

fn set_class(widget: &gtk::Widget, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

mod handle_imp {
    use super::*;

    #[derive(Default)]
    pub struct PartHandle {
        pub(super) part: Cell<Option<u64>>,
        pub(super) edge: Cell<Edge>,
        pub(super) time: Cell<f64>,
        /// Where a drag began: the edge's time and the pointer on the strip.
        pub(super) drag_from: Cell<(f64, f64)>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PartHandle {
        const NAME: &'static str = "BigVideoPartHandle";
        type Type = super::PartHandle;
        type ParentType = gtk::Widget;
        // GTK exposes the AT-SPI Value interface only on an AccessibleRange.
        type Interfaces = (gtk::AccessibleRange,);

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("handle");
            klass.set_accessible_role(gtk::AccessibleRole::Slider);
        }
    }

    impl ObjectImpl for PartHandle {
        fn constructed(&self) {
            self.parent_constructed();
            let handle = self.obj();
            handle.set_focusable(true);
            handle.set_focus_on_click(true);
            handle.set_cursor_from_name(Some("ew-resize"));
            handle.install_controllers();
        }
    }

    impl WidgetImpl for PartHandle {}
    impl AccessibleImpl for PartHandle {}
    impl AccessibleRangeImpl for PartHandle {
        fn set_current_value(&self, value: f64) -> bool {
            self.obj().moved(value, true);
            true
        }
    }
}

glib::wrapper! {
    pub struct PartHandle(ObjectSubclass<handle_imp::PartHandle>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::AccessibleRange, gtk::Buildable, gtk::ConstraintTarget;
}

impl PartHandle {
    fn new(edge: Edge) -> Self {
        let handle: Self = glib::Object::new();
        handle.imp().edge.set(edge);
        handle
    }

    /// Stand for an end of `part`, the `number`th of a video of `duration`.
    fn show_part(&self, part: &Cut, number: usize, duration: f64) {
        let imp = self.imp();
        imp.part.set(Some(part.id));
        let (label, time) = match imp.edge.get() {
            Edge::Start => (i18n("Start of cut {number}"), part.start),
            Edge::End => (i18n("End of cut {number}"), part.end),
        };
        imp.time.set(time);
        self.update_property(&[
            gtk::accessible::Property::Label(&label.replace("{number}", &number.to_string())),
            gtk::accessible::Property::ValueMin(0.0),
            gtk::accessible::Property::ValueMax(duration),
            gtk::accessible::Property::ValueNow(time),
            gtk::accessible::Property::ValueText(&clock_text(time)),
        ]);
    }

    fn strip(&self) -> Option<PartStrip> {
        self.parent().and_downcast()
    }

    fn moved(&self, time: f64, done: bool) {
        if let Some(strip) = self.strip() {
            self.imp().time.set(time);
            strip.move_handle(self, time, done);
        }
    }

    fn install_controllers(&self) {
        self.install_keys();
        self.install_drag();
    }

    /// Left and Right move the edge a second, a frame with Shift.
    fn install_keys(&self) {
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed({
            let handle = self.downgrade();
            move |_, key, _, state| {
                let Some(handle) = handle.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let direction = match key {
                    gdk::Key::Left | gdk::Key::KP_Left => -1,
                    gdk::Key::Right | gdk::Key::KP_Right => 1,
                    _ => return glib::Propagation::Proceed,
                };
                let Some(strip) = handle.strip() else {
                    return glib::Propagation::Proceed;
                };
                let (fps, duration) = {
                    let view = strip.imp().view.borrow();
                    (view.fps, view.duration)
                };
                let time = handle.imp().time.get();
                let time = if state.contains(gdk::ModifierType::SHIFT_MASK) {
                    step_frames(time, direction, fps, duration)
                } else {
                    (time + direction as f64 * HANDLE_STEP).clamp(0.0, duration)
                };
                handle.moved(time, true);
                glib::Propagation::Stop
            }
        });
        self.add_controller(keys);
    }

    /// The pointer of `drag` across `strip`: the gesture measures from the
    /// handle, which moves with the pointer.
    fn pointer_on(&self, strip: &PartStrip, drag: &gtk::GestureDrag) -> Option<f64> {
        let (start, _) = drag.start_point()?;
        let (offset, _) = drag.offset()?;
        let point = graphene::Point::new((start + offset) as f32, 0.0);
        Some(f64::from(self.compute_point(strip, &point)?.x()))
    }

    /// A drag moves the edge with the pointer, telling the shell on release.
    fn install_drag(&self) {
        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin({
            let handle = self.downgrade();
            move |gesture, _, _| {
                if let Some(handle) = handle.upgrade()
                    && let Some(strip) = handle.strip()
                    && let Some(pointer) = handle.pointer_on(&strip, gesture)
                {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    let imp = handle.imp();
                    imp.drag_from.set((imp.time.get(), pointer));
                    handle.grab_focus();
                }
            }
        });
        for done in [false, true] {
            let handle = self.downgrade();
            let follow = move |gesture: &gtk::GestureDrag| {
                let Some(handle) = handle.upgrade() else {
                    return;
                };
                let Some(strip) = handle.strip() else {
                    return;
                };
                let Some(pointer) = handle.pointer_on(&strip, gesture) else {
                    return;
                };
                let (time, from) = handle.imp().drag_from.get();
                let duration = strip.imp().view.borrow().duration;
                let time =
                    (time + (pointer - from) * strip.seconds_per_pixel()).clamp(0.0, duration);
                handle.moved(time, done);
            };
            if done {
                drag.connect_drag_end(move |gesture, _, _| follow(gesture));
            } else {
                drag.connect_drag_update(move |gesture, _, _| follow(gesture));
            }
        }
        self.add_controller(drag);
    }
}
