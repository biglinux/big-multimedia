//! The strip of the whole video: in color what stays, under stripes what
//! leaves, a frame around each part and the playhead. A press goes there; an
//! edge is a slider that a drag or the arrow keys move, and a press on it asks
//! to see it closely.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use big_player_ui::cut_list::Cut;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene};

use super::CutAction;
use super::edge_control::{describe, follow_keys};
use super::parts::Edge;
use super::pictures::{Changed, Pictures, Stretch};
use super::stripes;
use crate::i18n::i18n;

const PICTURE_HEIGHT: i32 = 72;
/// What the playhead stands out above and below the pictures.
const OVERHANG: i32 = 8;
/// What a part's frame stands out.
const FRAME_OVERHANG: i32 = 3;
/// How far from its line, on each side, an edge takes the pointer.
const EDGE_REACH: i32 = 14;
/// How far beside a part a press still chooses it, in pixels.
const PRESS_REACH: f64 = 6.0;
const EDGE_WIDTH: f32 = 8.0;
const HELD_EDGE_WIDTH: f32 = 14.0;
/// Pixels the pointer moves before a press on an edge is a drag.
const DRAG_THRESHOLD: f64 = 8.0;

/// What the strip shows.
#[derive(Clone, Debug, Default)]
pub(super) struct ReelView {
    pub(super) parts: Vec<Cut>,
    pub(super) chosen: Option<u64>,
    /// The edge shown closely.
    pub(super) held: Option<(u64, Edge)>,
    /// The start of the part being marked, which runs to the playhead.
    pub(super) pending: Option<f64>,
    pub(super) leaving: Vec<(f64, f64)>,
    pub(super) duration: f64,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Reel {
        pub(super) view: RefCell<ReelView>,
        pub(super) position: Cell<f64>,
        pub(super) pictures: Pictures,
        /// Each part's frame, with its number.
        pub(super) frames: RefCell<Vec<gtk::Label>>,
        /// Each part's start and end.
        pub(super) edges: RefCell<Vec<super::ReelEdge>>,
        pub(super) act: RefCell<Option<Rc<dyn Fn(CutAction)>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Reel {
        const NAME: &'static str = "BigVideoReel";
        type Type = super::Reel;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("reel");
            klass.set_accessible_role(gtk::AccessibleRole::Group);
        }
    }

    impl ObjectImpl for Reel {
        fn constructed(&self) {
            self.parent_constructed();
            let reel = self.obj();
            reel.set_hexpand(true);
            reel.update_property(&[gtk::accessible::Property::Label(&i18n("The whole video"))]);
            reel.install_pointer();
        }

        fn dispose(&self) {
            for edge in self.edges.take() {
                edge.unparent();
            }
            for frame in self.frames.take() {
                frame.unparent();
            }
        }
    }

    impl WidgetImpl for Reel {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            if orientation == gtk::Orientation::Horizontal {
                return (160, 640, -1, -1);
            }
            let height = PICTURE_HEIGHT + 2 * OVERHANG;
            (height, height, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let stretch = self.obj().stretch();
            self.pictures.ask(stretch);
            let view = self.view.borrow();
            let (frames, edges) = (self.frames.borrow(), self.edges.borrow());
            let ends = edges.as_chunks().0;
            for (index, ((part, frame), ends)) in
                view.parts.iter().zip(&*frames).zip(ends).enumerate()
            {
                let [start, end]: &[ReelEdge; 2] = ends;
                let (from, to) = columns(stretch, part, width);
                let (number_width, ..) = frame.measure(gtk::Orientation::Horizontal, -1);
                // Too narrow for its number, the frame shows alone.
                frame.set_child_visible(number_width <= to - from);
                let y = OVERHANG - FRAME_OVERHANG;
                let frame_height = height - 2 * y;
                if frame.is_child_visible() {
                    frame
                        .size_allocate(&gtk::Allocation::new(from, y, to - from, frame_height), -1);
                }
                let inside = EDGE_REACH.min((to - from) / 2);
                let is_free = view.chosen == Some(part.id) || self.has_room(index, stretch);
                for (edge, x) in [(start, from - EDGE_REACH), (end, to - inside)] {
                    edge.set_child_visible(is_free);
                    if !is_free {
                        continue;
                    }
                    let _ = edge.measure(gtk::Orientation::Horizontal, -1);
                    let place = gtk::Allocation::new(x, y, EDGE_REACH + inside, frame_height);
                    edge.size_allocate(&place, -1);
                }
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let reel = self.obj();
            let stretch = reel.stretch();
            let (width, height) = (reel.width() as f32, PICTURE_HEIGHT as f32);
            snapshot.save();
            snapshot.translate(&graphene::Point::new(0.0, OVERHANG as f32));
            snapshot.push_clip(&graphene::Rect::new(0.0, 0.0, width, height));
            self.pictures.draw(snapshot, stretch);
            let view = self.view.borrow();
            let span = |from: f64, to: f64| {
                let x = stretch.x_of(from) as f32;
                graphene::Rect::new(x, 0.0, stretch.x_of(to) as f32 - x, height)
            };
            for &(from, to) in &view.leaving {
                stripes::draw(snapshot, span(from, to));
            }
            snapshot.pop();
            let now = self.position.get();
            let frame_color = tray_text_color(reel.upcast_ref());
            if let Some(start) = view.pending {
                let marked = span(start.min(now), start.max(now)).inset_r(0.0, -2.0);
                draw_frame(snapshot, marked, frame_color);
            }
            for part in &view.parts {
                let is_chosen = view.chosen == Some(part.id);
                let bounds = span(part.start, part.end).inset_r(0.0, -(FRAME_OVERHANG as f32));
                draw_frame(snapshot, bounds, frame_color);
                if is_chosen {
                    draw_frame(snapshot, bounds.inset_r(2.0, 2.0), frame_color);
                }
            }
            snapshot.restore();
            for frame in &*self.frames.borrow() {
                reel.snapshot_child(frame, snapshot);
            }
            for edge in &*self.edges.borrow() {
                reel.snapshot_child(edge, snapshot);
            }
            let x = stretch.x_of(now) as f32;
            let height = reel.height() as f32;
            snapshot.append_color(
                &gdk::RGBA::WHITE,
                &graphene::Rect::new(x - 2.5, 0.0, 5.0, height),
            );
            snapshot.append_color(
                &reel.color(),
                &graphene::Rect::new(x - 1.5, 0.0, 3.0, height),
            );
        }
    }

    impl Reel {
        /// Whether the edges of the part at `index` can be told from those
        /// around it.
        fn has_room(&self, index: usize, stretch: Stretch) -> bool {
            let parts = &self.view.borrow().parts;
            let pixels = |seconds: f64| seconds / stretch.seconds_per_pixel();
            let part = &parts[index];
            let before = index.checked_sub(1).map(|before| parts[before].end);
            let after = parts.get(index + 1).map(|after| after.start);
            let is_apart = [
                before.map(|end| part.start - end),
                after.map(|start| start - part.end),
            ]
            .into_iter()
            .flatten()
            .all(|gap| pixels(gap) >= f64::from(2 * EDGE_REACH));
            is_apart || pixels(part.end - part.start) >= f64::from(2.0 * EDGE_WIDTH)
        }
    }

    /// The columns `part` takes of a strip of this `width`, two at least.
    pub(super) fn columns(stretch: Stretch, part: &Cut, width: i32) -> (i32, i32) {
        let from = stretch.x_of(part.start).round() as i32;
        let from = from.min(width - 2).max(0);
        (from, (stretch.x_of(part.end).round() as i32).max(from + 2))
    }

    /// Two pixels along the inside of `bounds`.
    fn draw_frame(snapshot: &gtk::Snapshot, bounds: graphene::Rect, color: gdk::RGBA) {
        let outline = gtk::gsk::RoundedRect::from_rect(bounds, 6.0);
        snapshot.append_border(&outline, &[2.0; 4], &[color; 4]);
    }
}

glib::wrapper! {
    pub struct Reel(ObjectSubclass<imp::Reel>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// The color of the text around a strip, whose own color is its playhead's:
/// what stands out from the tray in the light and the dark look.
pub(super) fn tray_text_color(strip: &gtk::Widget) -> gdk::RGBA {
    strip
        .parent()
        .map_or_else(|| strip.color(), |tray| tray.color())
}

impl Reel {
    /// An empty strip that reports what the person does through `act`.
    pub(super) fn new(act: &Rc<dyn Fn(CutAction)>) -> Self {
        let reel: Self = glib::Object::new();
        reel.imp().act.replace(Some(Rc::clone(act)));
        reel
    }

    fn act(&self, action: CutAction) {
        let act = self.imp().act.borrow().clone();
        if let Some(act) = act {
            act(action);
        }
    }

    /// The local file whose pictures fill the strip, or none.
    pub(super) fn set_file(&self, file: Option<String>) {
        let reel = self.downgrade();
        self.imp().pictures.set_file(file, false, move |frame| {
            if let Some(reel) = reel.upgrade()
                && reel.imp().pictures.keep(frame, reel.stretch())
            {
                reel.queue_draw();
            }
        });
        self.queue_allocate();
    }

    pub(super) fn show_changed(&self, changed: Option<Changed>) {
        if self.imp().pictures.show_changed(changed) {
            self.queue_allocate();
            self.queue_draw();
        }
    }

    pub(super) fn show_view(&self, view: ReelView) {
        self.sync_children(&view);
        self.imp().view.replace(view);
        self.queue_allocate();
        self.queue_draw();
    }

    /// Move the playhead; drawn again when it moved half a pixel.
    pub(super) fn set_position(&self, position: f64) {
        let stretch = self.stretch();
        let before = self.imp().position.get();
        // Not laid out yet, no time has a place to compare.
        if stretch.width <= 0.0 || ((position - before) / stretch.seconds_per_pixel()).abs() >= 0.5
        {
            self.imp().position.set(position);
            self.queue_draw();
        }
    }

    fn stretch(&self) -> Stretch {
        let duration = self.imp().view.borrow().duration;
        Stretch {
            start: 0.0,
            end: duration,
            width: f64::from(self.width()),
            height: f64::from(PICTURE_HEIGHT),
            duration,
        }
    }

    /// The time under `x`, inside the video.
    fn time_at(&self, x: f64) -> f64 {
        let stretch = self.stretch();
        stretch.time_of(x).clamp(0.0, stretch.duration)
    }

    /// One frame and two edges for each part, reused by place so that an edge
    /// keeps the focus while its part changes.
    fn sync_children(&self, view: &ReelView) {
        let imp = self.imp();
        let mut frames = imp.frames.borrow_mut();
        let mut edges = imp.edges.borrow_mut();
        let kept = view.parts.len().min(frames.len());
        for frame in frames.drain(kept..) {
            frame.unparent();
        }
        let kept = (view.parts.len() * 2).min(edges.len());
        for edge in edges.drain(kept..) {
            edge.unparent();
        }
        while frames.len() < view.parts.len() {
            let frame = gtk::Label::builder()
                .css_classes(["part-number", "numeric"])
                .halign(gtk::Align::Center)
                .valign(gtk::Align::Center)
                .can_target(false)
                .accessible_role(gtk::AccessibleRole::Presentation)
                .build();
            frame.insert_before(self, edges.first());
            frames.push(frame);
        }
        while edges.len() < view.parts.len() * 2 {
            let side = if edges.len().is_multiple_of(2) {
                Edge::Start
            } else {
                Edge::End
            };
            let edge = ReelEdge::new(side);
            edge.set_parent(self);
            edges.push(edge);
        }
        for (index, (part, frame)) in view.parts.iter().zip(&*frames).enumerate() {
            frame.set_label(&(index + 1).to_string());
            set_class(frame, "chosen", view.chosen == Some(part.id));
            for edge in &edges[index * 2..index * 2 + 2] {
                let side = edge.imp().side.get();
                let time = match side {
                    Edge::Start => part.start,
                    Edge::End => part.end,
                };
                edge.imp().part.set(part.id);
                edge.imp().time.set(time);
                set_class(edge, "held", view.held == Some((part.id, side)));
                describe(edge, index + 1, side, time, view.duration);
            }
        }
    }

    /// A press goes to the time under it and chooses the part there; held, it
    /// goes on with the pointer.
    fn install_pointer(&self) {
        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin({
            let reel = self.downgrade();
            move |gesture, x, _| {
                // Claimed, so the press neither moves the window nor counts
                // toward a double-click into fullscreen.
                gesture.set_state(gtk::EventSequenceState::Claimed);
                if let Some(reel) = reel.upgrade() {
                    reel.act(CutAction::Point {
                        time: reel.time_at(x),
                        reach: PRESS_REACH * reel.stretch().seconds_per_pixel(),
                    });
                }
            }
        });
        drag.connect_drag_update({
            let reel = self.downgrade();
            move |gesture, offset, _| {
                if let (Some(reel), Some((x, _))) = (reel.upgrade(), gesture.start_point()) {
                    reel.act(CutAction::Seek(reel.time_at(x + offset)));
                }
            }
        });
        self.add_controller(drag);
    }
}

pub(super) fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

mod edge_imp {
    use super::*;

    #[derive(Default)]
    pub struct ReelEdge {
        pub(super) part: Cell<u64>,
        pub(super) side: Cell<Edge>,
        pub(super) time: Cell<f64>,
        /// Where a drag began: the edge's time and the pointer on the strip.
        pub(super) dragged_from: Cell<(f64, f64)>,
        pub(super) is_dragged: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ReelEdge {
        const NAME: &'static str = "BigVideoReelEdge";
        type Type = super::ReelEdge;
        type ParentType = gtk::Widget;
        // GTK exposes the AT-SPI Value interface only on an AccessibleRange.
        type Interfaces = (gtk::AccessibleRange,);

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("edge");
            klass.set_accessible_role(gtk::AccessibleRole::Slider);
        }
    }

    impl ObjectImpl for ReelEdge {
        fn constructed(&self) {
            self.parent_constructed();
            let edge = self.obj();
            edge.set_focusable(true);
            edge.set_focus_on_click(true);
            edge.set_cursor_from_name(Some("ew-resize"));
            edge.install_controllers();
        }
    }

    impl WidgetImpl for ReelEdge {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let edge = self.obj();
            let width = if edge.has_css_class("held") {
                HELD_EDGE_WIDTH
            } else {
                EDGE_WIDTH
            };
            let (whole, reach) = (edge.width() as f32, EDGE_REACH as f32);
            let width = width.min(whole - reach);
            let x = match self.side.get() {
                Edge::Start => reach,
                Edge::End => whole - reach - width,
            };
            let bar = graphene::Rect::new(x, 0.0, width, edge.height() as f32);
            snapshot.append_color(&edge.color(), &bar);
        }
    }
    impl AccessibleImpl for ReelEdge {}
    impl AccessibleRangeImpl for ReelEdge {
        fn set_current_value(&self, value: f64) -> bool {
            self.obj().move_to(value);
            true
        }
    }
}

glib::wrapper! {
    pub struct ReelEdge(ObjectSubclass<edge_imp::ReelEdge>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::AccessibleRange, gtk::Buildable, gtk::ConstraintTarget;
}

impl ReelEdge {
    fn new(side: Edge) -> Self {
        let edge: Self = glib::Object::new();
        edge.imp().side.set(side);
        edge
    }

    fn reel(&self) -> Option<Reel> {
        self.parent().and_downcast()
    }

    fn act(&self, action: impl FnOnce(u64, Edge) -> CutAction) {
        if let Some(reel) = self.reel() {
            let imp = self.imp();
            reel.act(action(imp.part.get(), imp.side.get()));
        }
    }

    fn move_to(&self, time: f64) {
        self.act(|id, edge| CutAction::MoveEdge { id, edge, time });
    }

    fn install_controllers(&self) {
        follow_keys(self, |edge, step| {
            edge.act(|id, edge| CutAction::StepEdge { id, edge, step });
        });
        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin({
            let edge = self.downgrade();
            move |gesture, _, _| {
                if let Some(edge) = edge.upgrade()
                    && let Some(pointer) = edge.pointer(gesture)
                {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    let imp = edge.imp();
                    imp.dragged_from.set((imp.time.get(), pointer));
                    imp.is_dragged.set(false);
                    edge.grab_focus();
                }
            }
        });
        drag.connect_drag_update({
            let edge = self.downgrade();
            move |gesture, _, _| {
                if let Some(edge) = edge.upgrade()
                    && let Some(pointer) = edge.pointer(gesture)
                    && let Some(reel) = edge.reel()
                {
                    let (time, from) = edge.imp().dragged_from.get();
                    let is_dragged = &edge.imp().is_dragged;
                    is_dragged.set(is_dragged.get() || (pointer - from).abs() >= DRAG_THRESHOLD);
                    if is_dragged.get() {
                        let moved = (pointer - from) * reel.stretch().seconds_per_pixel();
                        edge.move_to(time + moved);
                    }
                }
            }
        });
        drag.connect_drag_end({
            let edge = self.downgrade();
            move |_, _, _| {
                if let Some(edge) = edge.upgrade() {
                    edge.act(|id, edge| CutAction::Adjust { id, edge });
                }
            }
        });
        self.add_controller(drag);
        let enter = gtk::EventControllerKey::new();
        enter.connect_key_pressed({
            let edge = self.downgrade();
            move |_, key, _, _| {
                if let (Some(edge), gdk::Key::Return | gdk::Key::KP_Enter) = (edge.upgrade(), key) {
                    edge.act(|id, edge| CutAction::Adjust { id, edge });
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        });
        self.add_controller(enter);
    }

    /// The pointer of `drag` on the strip: the gesture measures from the edge,
    /// which moves with it.
    fn pointer(&self, drag: &gtk::GestureDrag) -> Option<f64> {
        let ((start, _), (offset, _)) = (drag.start_point()?, drag.offset()?);
        let point = graphene::Point::new((start + offset) as f32, 0.0);
        Some(f64::from(self.compute_point(&self.reel()?, &point)?.x()))
    }
}

#[cfg(test)]
mod tests {
    use super::{Cut, Stretch, imp};

    #[test]
    fn a_tiny_part_at_the_end_is_drawn() {
        let hour = Stretch {
            start: 0.0,
            end: 3600.0,
            width: 1100.0,
            height: 40.0,
            duration: 3600.0,
        };
        let columns = |start, end| imp::columns(hour, &Cut { id: 0, start, end }, 1100);
        assert_eq!(columns(3599.9, 3600.0), (1098, 1100));
        assert_eq!(columns(0.0, 0.1), (0, 2));
        assert_eq!(columns(1800.0, 3600.0), (550, 1100));
    }
}
