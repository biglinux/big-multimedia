//! The titles over the picture, as the new video will have them. A press
//! chooses the one above the others, and dragging puts the chosen one elsewhere;
//! the choices beside the picture do the same from the keyboard.

use std::cell::{Cell, OnceCell, RefCell};

use big_video_converter::{DrawnTitle, Title};
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{glib, graphene};

use super::box_layer::AtPoint;

/// How near to the middle a title stays there, in points.
const HOLD: f64 = 8.0;
/// How far the hand goes before a press is a drag, in points.
const STILL: f64 = 4.0;

/// What a person does to a title on the picture, named by its place among those
/// of the clip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Touched {
    Chosen(usize),
    /// Its middle was put here.
    Moved(usize, (f64, f64)),
}

type OnTouched = Box<dyn Fn(Touched)>;

/// A title in sight.
struct Shown {
    place: usize,
    title: Title,
    /// Drawn for this size of the picture, in pixels.
    drawn: RefCell<Option<((u32, u32), DrawnTitle)>>,
}

/// One that is held, and where its middle was then.
#[derive(Clone, Copy)]
struct Held {
    place: usize,
    from: (f64, f64),
    pressed: (f64, f64),
    /// The hand went far enough for it to follow.
    follows: bool,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct TitleLayer {
        pub(super) shown: RefCell<Vec<Shown>>,
        pub(super) chosen: Cell<Option<usize>>,
        pub(super) held: Cell<Option<Held>>,
        pub(super) touched: OnceCell<OnTouched>,
        /// Whether what is chosen under the titles is there.
        pub(super) chosen_below: OnceCell<AtPoint>,
        /// Around the chosen one.
        pub(super) edge: gtk::Box,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TitleLayer {
        const NAME: &'static str = "BigVideoTitleLayer";
        type Type = super::TitleLayer;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("title-layer");
            class.set_accessible_role(gtk::AccessibleRole::Presentation);
        }
    }

    impl ObjectImpl for TitleLayer {
        fn constructed(&self) {
            self.parent_constructed();
            self.edge.add_css_class("edge");
            self.edge.set_can_target(false);
            self.edge.set_visible(false);
            self.edge.set_parent(&*self.obj());
        }

        fn dispose(&self) {
            self.edge.unparent();
        }
    }

    impl WidgetImpl for TitleLayer {
        /// Beside the titles, and over what is chosen under them, a press is for
        /// what is there.
        fn contains(&self, x: f64, y: f64) -> bool {
            let is_below = || self.chosen_below.get().is_some_and(|below| below(x, y));
            self.held.get().is_some() || (self.obj().at(x, y).is_some() && !is_below())
        }

        fn size_allocate(&self, _: i32, _: i32, _: i32) {
            let layer = self.obj();
            let shown = self.shown.borrow();
            let mut shown = shown.iter();
            let chosen = shown.find(|shown| Some(shown.place) == self.chosen.get());
            let bounds = chosen.and_then(|shown| layer.bounds_of(shown));
            if let Some(bounds) = bounds {
                let place = gtk::Allocation::new(
                    bounds.x() as i32,
                    bounds.y() as i32,
                    bounds.width().ceil() as i32,
                    bounds.height().ceil() as i32,
                );
                // Without this GTK warns that its size was never asked for.
                let _ = self.edge.measure(gtk::Orientation::Horizontal, -1);
                self.edge.size_allocate(&place, -1);
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let layer = self.obj();
            for shown in &*self.shown.borrow() {
                let Some(bounds) = layer.bounds_of(shown) else {
                    continue;
                };
                if let Some((_, drawn)) = &*shown.drawn.borrow() {
                    snapshot.append_texture(&drawn.texture, &bounds);
                }
            }
            self.parent_snapshot(snapshot);
        }
    }
}

glib::wrapper! {
    pub struct TitleLayer(ObjectSubclass<imp::TitleLayer>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl TitleLayer {
    pub(super) fn new(touched: impl Fn(Touched) + 'static) -> Self {
        let layer: Self = glib::Object::new();
        layer.set_cursor_from_name(Some("move"));
        let _ = layer.imp().touched.set(Box::new(touched));
        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin(|drag, x, y| {
            let layer = drag.widget().and_downcast::<Self>();
            let held = layer.as_ref().and_then(|layer| layer.hold(x, y));
            drag.set_state(if held.is_some() {
                gtk::EventSequenceState::Claimed
            } else {
                gtk::EventSequenceState::Denied
            });
        });
        drag.connect_drag_update(|drag, x, y| {
            if let Some(layer) = drag.widget().and_downcast::<Self>() {
                layer.drag_to(x, y);
            }
        });
        drag.connect_drag_end(|drag, x, y| {
            if let Some(layer) = drag.widget().and_downcast::<Self>() {
                let moved = layer.drag_to(x, y);
                let held = layer.imp().held.take();
                match (held, moved) {
                    (Some(held), Some(center)) => layer.tell(Touched::Moved(held.place, center)),
                    (Some(held), None) => _ = layer.choose_at(held.pressed.0, held.pressed.1),
                    (None, _) => {}
                }
            }
        });
        layer.add_controller(drag);
        layer
    }

    /// Leave a press to what `chosen_below` finds.
    pub(super) fn yield_to(&self, chosen_below: impl Fn(f64, f64) -> bool + 'static) {
        let _ = self.imp().chosen_below.set(Box::new(chosen_below));
    }

    /// Choose the title above the others at this point. Returns whether one is
    /// there.
    pub(super) fn choose_at(&self, x: f64, y: f64) -> bool {
        let found = self.top_at(x, y, |_| true);
        if let Some(place) = found {
            self.tell(Touched::Chosen(place));
        }
        found.is_some()
    }

    /// Show these of the `titles`, by their places, with the one at `chosen`
    /// framed.
    pub(super) fn show(&self, titles: &[Title], places: &[usize], chosen: Option<usize>) {
        let imp = self.imp();
        let was_chosen = imp.chosen.replace(chosen);
        let is_framed = chosen.is_some_and(|chosen| places.contains(&chosen));
        imp.edge.set_visible(is_framed);
        if was_chosen != chosen {
            self.queue_allocate();
        }
        // What is dragged is where the hand is.
        if imp.held.get().is_some() {
            return;
        }
        let mut shown = imp.shown.borrow_mut();
        let is_same = shown.len() == places.len()
            && shown
                .iter()
                .zip(places)
                .all(|(shown, place)| shown.place == *place && shown.title == titles[*place]);
        if is_same {
            return;
        }
        let mut before = std::mem::take(&mut *shown);
        *shown = places
            .iter()
            .map(|&place| {
                let title = &titles[place];
                let known = before
                    .iter()
                    .position(|shown| is_alike(&shown.title, title));
                let drawn = known.map(|known| before.swap_remove(known).drawn);
                Shown {
                    place,
                    title: title.clone(),
                    drawn: drawn.unwrap_or_default(),
                }
            })
            .collect();
        self.queue_allocate();
        self.queue_draw();
    }

    #[cfg(test)]
    pub(super) fn places(&self) -> Vec<usize> {
        let shown = self.imp().shown.borrow();
        shown.iter().map(|shown| shown.place).collect()
    }

    fn tell(&self, touched: Touched) {
        if let Some(tell) = self.imp().touched.get() {
            tell(touched);
        }
    }

    /// Where `shown` is on this widget, drawn as large as it is there.
    fn bounds_of(&self, shown: &Shown) -> Option<graphene::Rect> {
        let (width, height) = (self.width(), self.height());
        let scale = self.scale_factor();
        let pixels = |points: i32| u32::try_from(points * scale).unwrap_or(0);
        let size = (pixels(width), pixels(height));
        let mut drawn = shown.drawn.borrow_mut();
        if drawn.as_ref().is_none_or(|(of, _)| *of != size) {
            *drawn = shown.title.drawn(size).map(|drawn| (size, drawn));
        }
        let place = drawn.as_ref()?.1.place(shown.title.center);
        // On whole pixels, or the letters would blur.
        let scale = scale as f32;
        let whole = |share: f32, points: i32| (share * points as f32 * scale).round() / scale;
        Some(graphene::Rect::new(
            whole(place.x(), width),
            whole(place.y(), height),
            whole(place.width(), width),
            whole(place.height(), height),
        ))
    }

    /// The title at this point: the chosen one, or else the one above the others.
    fn at(&self, x: f64, y: f64) -> Option<usize> {
        let chosen = self.imp().chosen.get();
        self.top_at(x, y, |place| Some(place) == chosen)
            .or_else(|| self.top_at(x, y, |_| true))
    }

    /// The one above the others at this point, of those that `counts` takes.
    fn top_at(&self, x: f64, y: f64, counts: impl Fn(usize) -> bool) -> Option<usize> {
        let point = graphene::Point::new(x as f32, y as f32);
        let shown = self.imp().shown.try_borrow().ok()?;
        let at = |shown: &&Shown| {
            counts(shown.place)
                && self
                    .bounds_of(shown)
                    .is_some_and(|bounds| bounds.contains_point(&point))
        };
        shown.iter().rev().find(at).map(|shown| shown.place)
    }

    fn hold(&self, x: f64, y: f64) -> Option<Held> {
        let place = self.at(x, y)?;
        let from = {
            let shown = self.imp().shown.borrow();
            let shown = shown.iter().find(|shown| shown.place == place)?;
            let middle = self.bounds_of(shown)?.center();
            (
                f64::from(middle.x()) / f64::from(self.width().max(1)),
                f64::from(middle.y()) / f64::from(self.height().max(1)),
            )
        };
        self.tell(Touched::Chosen(place));
        let held = Held {
            place,
            from,
            pressed: (x, y),
            follows: false,
        };
        self.imp().held.set(Some(held));
        Some(held)
    }

    /// Put the title that is held this far from where it was. Returns where its
    /// middle is then, unless the hand is still where it pressed.
    fn drag_to(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let mut held = self.imp().held.get()?;
        held.follows |= x.hypot(y) >= STILL;
        self.imp().held.set(Some(held));
        if !held.follows {
            return None;
        }
        let mut shown = self.imp().shown.borrow_mut();
        let shown = shown.iter_mut().find(|shown| shown.place == held.place)?;
        let middle = |from: f64, by: f64, all: i32| {
            let all = f64::from(all.max(1));
            let center = from + by / all;
            if (center - 0.5).abs() * all < HOLD {
                0.5
            } else {
                center.clamp(0.0, 1.0)
            }
        };
        let center = (
            middle(held.from.0, x, self.width()),
            middle(held.from.1, y, self.height()),
        );
        shown.title.center = center;
        self.queue_allocate();
        self.queue_draw();
        Some(center)
    }
}

/// Whether both look the same, wherever they are.
fn is_alike(one: &Title, other: &Title) -> bool {
    let look = |title: &Title| (title.size, title.color, title.has_band);
    one.text == other.text && one.family == other.family && look(one) == look(other)
}
