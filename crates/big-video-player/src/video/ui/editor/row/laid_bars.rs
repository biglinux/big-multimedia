//! What lies over the picture as bars along the time it shows, in lanes where
//! it shows together. A hand drags a bar, or either end of it.

use std::cell::{Cell, RefCell};

use adw::prelude::*;
use big_media_widgets::time::view::View;
use gtk::{gdk, graphene, gsk};

use crate::video::ui::editor::over_picture::overlay_selection::{Grasp, Laid};

/// How many bars have their whole height; more of them share it.
const WHOLE_LANES: f32 = 2.5;
/// The least that a bar with room for its name is high.
const BAR_HEIGHT: f32 = 26.0;
/// Between two of them, or two clips.
pub const GAP: f32 = 2.0;
/// Pixels on each side of an end that take hold of it.
const REACH: f32 = 7.0;
/// Pixels from the playhead at which what is dragged settles on it.
const SNAP: f64 = 6.0;
/// How wide the ends of the chosen bar are.
const HANDLE: f32 = 8.0;

/// Something that lies over the picture of a clip.
pub struct LaidSpan {
    pub clip: u64,
    pub laid: Laid,
    pub name: String,
    /// The seconds in which it shows.
    pub time: (f64, f64),
}

/// What the pointer holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Held {
    Playhead,
    /// This of the chosen bar, and how far the pointer is before it, in seconds.
    Bar(Grasp, f64),
}

/// The bar under the pointer.
pub struct Reached {
    pub clip: u64,
    pub laid: Laid,
    pub grasp: Grasp,
    time: (f64, f64),
}

impl Reached {
    /// It in a hand that took it at this second.
    pub fn held(&self, second: f64) -> Held {
        let end = if self.grasp == Grasp::Stop {
            self.time.1
        } else {
            self.time.0
        };
        Held::Bar(self.grasp, end - second)
    }

    pub fn cursor(&self) -> &'static str {
        match self.grasp {
            Grasp::Start | Grasp::Stop => "ew-resize",
            Grasp::All => "grab",
        }
    }
}

struct Bar {
    span: LaidSpan,
    lane: usize,
    name: gtk::Label,
}

/// The bars of a widget, which are at its top and as wide as it is.
#[derive(Default)]
pub struct LaidBars {
    bars: RefCell<Vec<Bar>>,
    lanes: Cell<usize>,
    /// The one whose choices are beside the picture, and its clip.
    chosen: Cell<Option<(u64, Laid)>>,
}

impl LaidBars {
    /// Show `spans` on `owner`, with `chosen` chosen. Where they are `held`
    /// they stay in their lanes. Returns whether their height is another.
    pub fn show(
        &self,
        owner: &impl IsA<gtk::Widget>,
        spans: Vec<LaidSpan>,
        chosen: Option<(u64, Laid)>,
        is_held: bool,
    ) -> bool {
        self.chosen.set(chosen);
        let had = self.bars.take();
        let times: Vec<_> = spans.iter().map(|span| span.time).collect();
        let (lanes, count) = if is_held && had.len() == spans.len() {
            (had.iter().map(|bar| bar.lane).collect(), self.lanes.get())
        } else {
            lanes(&times)
        };
        let mut kept = had.into_iter().map(|bar| bar.name);
        let bars = spans.into_iter().zip(lanes).map(|(span, lane)| {
            let name = name_label(owner, kept.next(), "laid-name", &span.name);
            Bar { span, lane, name }
        });
        self.bars.replace(bars.collect());
        kept.for_each(|name| name.unparent());
        self.lanes.replace(count) != count
    }

    pub fn clear(&self) {
        for bar in self.bars.take() {
            bar.name.unparent();
        }
    }

    /// The pixels that all of them take, 0 without any.
    pub fn height(&self) -> f32 {
        (self.lane_height() * self.lanes.get() as f32).ceil()
    }

    fn lane_height(&self) -> f32 {
        let bars = self.bars.borrow();
        let name = bars.first().map_or(0, |bar| {
            let (_, natural, ..) = bar.name.measure(gtk::Orientation::Vertical, -1);
            natural
        });
        let whole = (name as f32).max(BAR_HEIGHT) + GAP;
        whole * (WHOLE_LANES / self.lanes.get().max(1) as f32).min(1.0)
    }

    fn bounds(&self, bar: &Bar, view: View, width: i32) -> graphene::Rect {
        let (from, until) = across(view, width, bar.span.time);
        let height = self.lane_height();
        graphene::Rect::new(from, height * bar.lane as f32, until - from, height - GAP)
    }

    pub fn place_names(&self, view: View, width: i32) {
        for bar in &*self.bars.borrow() {
            let bounds = self.bounds(bar, view, width);
            place_name(&bar.name, bounds, width, HANDLE + 4.0, true);
        }
    }

    pub fn draw(&self, owner: &impl IsA<gtk::Widget>, snapshot: &gtk::Snapshot, view: View) {
        let accent = owner.color();
        for bar in &*self.bars.borrow() {
            let bounds = self.bounds(bar, view, owner.width());
            if is_in_sight(bounds, owner.width()) {
                let is_chosen = self.is_chosen(bar);
                draw_bar(snapshot, bounds, is_chosen, accent);
                owner.snapshot_child(&bar.name, snapshot);
            }
        }
    }

    fn is_chosen(&self, bar: &Bar) -> bool {
        self.chosen.get() == Some((bar.span.clip, bar.span.laid))
    }

    /// The bar at this point, the chosen one before another.
    pub fn at(&self, x: f64, y: f64, view: View, width: i32) -> Option<Reached> {
        let (x, y) = (x as f32, y as f32);
        let bars = self.bars.borrow();
        let near = |bar: &Bar| {
            let bounds = self.bounds(bar, view, width);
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
            is_there.then_some(Reached {
                clip: bar.span.clip,
                laid: bar.span.laid,
                grasp,
                time: bar.span.time,
            })
        };
        let chosen = bars.iter().filter(|bar| self.is_chosen(bar));
        let chosen = { chosen }.find_map(near);
        chosen.or_else(|| bars.iter().find_map(near))
    }

    /// The name at this point, where it has no room to be read, and what it is
    /// the name of.
    pub fn cut_name_at(
        &self,
        x: f64,
        y: f64,
        view: View,
        width: i32,
    ) -> Option<(String, gdk::Rectangle)> {
        let bars = self.bars.borrow();
        bars.iter()
            .find_map(|bar| cut_name(&bar.name, self.bounds(bar, view, width), x, y, width))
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

/// The second to which what is held `before` the pointer, now at `second`, is
/// brought: the playhead where that is near.
pub fn settled(second: f64, before: f64, playhead: f64, view: View, width: i32) -> f64 {
    let (told, width) = (second + before, f64::from(width));
    if (view.x_of(told, width) - view.x_of(playhead, width)).abs() < SNAP {
        playhead
    } else {
        told
    }
}

/// The pixels from `from` to `until`, which end little beyond the row.
pub fn across(view: View, width: i32, (from, until): (f64, f64)) -> (f32, f32) {
    let width = f64::from(width);
    let x = |time: f64| view.x_of(time, width).clamp(-20.0, width + 20.0) as f32;
    (x(from), x(until))
}

pub fn is_in_sight(bounds: graphene::Rect, width: i32) -> bool {
    bounds.x() < width as f32 && bounds.x() + bounds.width() > 0.0
}

/// A label on `owner` for `text`, `known` where there is one to use.
pub fn name_label(
    owner: &impl IsA<gtk::Widget>,
    known: Option<gtk::Label>,
    class: &str,
    text: &str,
) -> gtk::Label {
    let name = known.unwrap_or_else(|| {
        let name = gtk::Label::builder()
            .css_classes([class])
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .can_target(false)
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        name.set_parent(owner);
        name
    });
    name.set_label(text);
    name
}

/// Put `name` on what has these `bounds`, `before` its start, where a row
/// `width` wide has room for it.
pub fn place_name(
    name: &gtk::Label,
    bounds: graphene::Rect,
    width: i32,
    before: f32,
    is_middle: bool,
) {
    let from = bounds.x().max(0.0) + before;
    let room = (bounds.x() + bounds.width()).min(width as f32) - before - from;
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
}

/// `name` and what it is the name of, where that is at this point and the name
/// has no room to be read.
pub fn cut_name(
    name: &gtk::Label,
    bounds: graphene::Rect,
    x: f64,
    y: f64,
    width: i32,
) -> Option<(String, gdk::Rectangle)> {
    let is_there = bounds.contains_point(&graphene::Point::new(x as f32, y as f32));
    let is_cut = !name.is_child_visible() || name.layout().is_ellipsized();
    (is_there && is_cut).then(|| {
        let from = bounds.x().max(0.0);
        let until = (bounds.x() + bounds.width()).min(width as f32);
        let area = gdk::Rectangle::new(
            from as i32,
            bounds.y() as i32,
            (until - from) as i32,
            bounds.height() as i32,
        );
        (name.label().into(), area)
    })
}

/// The color of the text around `row`: its own is that of what is marked.
pub fn text_color(row: &impl IsA<gtk::Widget>) -> gdk::RGBA {
    row.parent()
        .map_or_else(|| row.color(), |parent| parent.color())
}

/// The playhead at `position` over all of `row`, where that is in sight.
pub fn draw_playhead(
    row: &impl IsA<gtk::Widget>,
    snapshot: &gtk::Snapshot,
    view: View,
    position: f64,
) {
    let width = f64::from(row.width());
    let x = view.x_of(position, width);
    if view.seconds <= 0.0 || !(0.0..=width).contains(&x) {
        return;
    }
    let text = text_color(row);
    let around = if text.red() > 0.5 {
        gdk::RGBA::BLACK
    } else {
        gdk::RGBA::WHITE
    };
    let (x, height) = (x as f32, row.height() as f32);
    let line = |width: f32| graphene::Rect::new(x - width / 2.0, 0.0, width, height);
    snapshot.append_color(&around.with_alpha(0.8), &line(5.0));
    snapshot.append_color(&text, &line(3.0));
}

fn draw_bar(snapshot: &gtk::Snapshot, bounds: graphene::Rect, is_chosen: bool, accent: gdk::RGBA) {
    let outline = gsk::RoundedRect::from_rect(bounds, 4.0);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_shows_together_lies_in_lanes() {
        let times = [(5.0, 9.0), (0.0, 5.0), (3.0, 8.0), (8.0, 9.0)];
        assert_eq!(lanes(&times), (vec![0, 0, 1, 1], 2));
        assert_eq!(lanes(&[]), (vec![], 0));
    }

    #[test]
    fn near_playhead_settles_on_it() {
        // 10 pixels for each second.
        let view = View::of(100.0);
        assert_eq!(settled(19.0, 0.5, 20.0, view, 1000), 20.0);
        assert_eq!(settled(19.0, 0.1, 20.0, view, 1000), 19.1);
    }
}
