//! The photos and videos of the video, in order: one card for each, to choose
//! it, to put it elsewhere and to take it out.

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

use adw::prelude::*;
use big_converter_ui::{Ordering, Shot, order_by_dragging};
use big_media_widgets::time::playback_time;
use big_video_converter::Shape;
use gtk::{gdk, glib};

use super::Input;
use crate::i18n::i18n;

/// How high the picture of a card is.
const HEIGHT: u32 = 97;
/// Under this width there is no room for a name.
const LEAST_WIDTH: i32 = 96;

/// What a card shows.
#[derive(Debug)]
pub(super) struct CardView {
    pub(super) id: u64,
    pub(super) name: String,
    pub(super) is_photo: bool,
    pub(super) seconds: f64,
    /// Its marks leave nothing of it.
    pub(super) is_empty: bool,
    /// With its changes; `None` until it was read.
    pub(super) picture: Option<gdk::Paintable>,
    pub(super) has_title: bool,
    /// The picture fills the shape of the video.
    pub(super) is_covering: bool,
}

pub(super) struct Cards {
    pub(super) root: gtk::ScrolledWindow,
    row: gtk::Box,
    shown: Vec<Card>,
    ordering: Rc<Ordering<gtk::Widget>>,
    input: relm4::Sender<Input>,
}

struct Card {
    id: u64,
    button: gtk::ToggleButton,
    shot: Shot,
    photo: gtk::Image,
    title: gtk::Image,
    name: gtk::Label,
    length: gtk::Label,
}

impl Cards {
    pub(super) fn new(input: &relm4::Sender<Input>) -> Self {
        let row = gtk::Box::builder()
            .spacing(8)
            .css_classes(["clip-cards"])
            .accessible_role(gtk::AccessibleRole::Group)
            .build();
        row.update_property(&[gtk::accessible::Property::Label(&i18n(
            "Photos and videos, in order",
        ))]);
        let root = gtk::ScrolledWindow::builder()
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .child(&row)
            .build();
        follow_keys(&row, input);
        let moved = {
            let input = input.clone();
            move |card: gtk::Widget, other: gtk::Widget| {
                if let (Some(id), Some(to)) = (id_of(&card), place_of(&other)) {
                    let _ = input.send(Input::MoveClip(id, to));
                }
            }
        };
        let ordering = Rc::new(Ordering {
            is_open: Cell::new(true),
            moved: Box::new(moved),
            removed: Box::new(|_| {}),
        });
        Self {
            root,
            row,
            shown: Vec::new(),
            ordering,
            input: input.clone(),
        }
    }

    /// Show `views`, whose picture has `shape`, with the one at `chosen` open.
    pub(super) fn show(&mut self, views: &[CardView], chosen: usize, shape: Shape) {
        self.shown.retain(|card| {
            let stays = views.iter().any(|view| view.id == card.id);
            if !stays {
                self.row.remove(&card.button);
            }
            stays
        });
        for (place, view) in views.iter().enumerate() {
            let at = self.shown.iter().position(|card| card.id == view.id);
            let known = at.map(|at| self.shown.remove(at));
            let card = known.unwrap_or_else(|| self.card(view.id));
            card.show(view, shape);
            let before = place
                .checked_sub(1)
                .map(|before| &self.shown[before].button);
            self.row.reorder_child_after(&card.button, before);
            self.shown.insert(place, card);
        }
        if let Some(card) = self.shown.get(chosen)
            && !card.button.is_active()
        {
            card.button.set_active(true);
            self.reveal(&card.button);
        }
    }

    /// Put the playhead into the card at `place`, this far through it.
    pub(super) fn show_time(&self, place: usize, share: f64) {
        for (at, card) in self.shown.iter().enumerate() {
            card.shot.set_playhead((at == place).then_some(share));
        }
    }

    pub(super) fn has_focus(&self) -> bool {
        let state = self.row.state_flags();
        state.contains(gtk::StateFlags::FOCUS_WITHIN)
    }

    /// Put the keyboard on the chosen card.
    pub(super) fn focus(&self) {
        let chosen = self.shown.iter().find(|card| card.button.is_active());
        if let Some(card) = chosen {
            card.button.grab_focus();
        }
    }

    /// Bring `button` into sight once it has a place.
    fn reveal(&self, button: &gtk::ToggleButton) {
        let (row, button) = (self.row.downgrade(), button.downgrade());
        glib::idle_add_local_once(move || {
            let viewport = row.upgrade().and_then(|row| row.parent());
            let viewport = viewport.and_downcast::<gtk::Viewport>();
            if let (Some(viewport), Some(button)) = (viewport, button.upgrade()) {
                viewport.scroll_to(&button, None);
            }
        });
    }

    fn card(&self, id: u64) -> Card {
        let shot = Shot::default();
        let badges = gtk::Box::builder()
            .halign(gtk::Align::End)
            .valign(gtk::Align::End)
            .can_target(false)
            .build();
        let badge = |icon: &str| {
            let badge = gtk::Image::builder()
                .icon_name(icon)
                .css_classes(["clip-badge"])
                .build();
            badges.append(&badge);
            badge
        };
        let title = badge("insert-text-symbolic");
        let photo = badge("image-x-generic-symbolic");
        let picture = gtk::Overlay::builder()
            .child(&shot)
            .halign(gtk::Align::Center)
            .build();
        picture.add_overlay(&badges);
        let name = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build();
        // The box takes the width of the picture, not that of the name.
        name.set_width_chars(1);
        name.set_max_width_chars(1);
        let length = gtk::Label::builder()
            .css_classes(["caption", "dimmed", "numeric"])
            .build();
        let names = gtk::Box::builder().spacing(8).build();
        names.append(&name);
        names.append(&length);
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .build();
        content.append(&picture);
        content.append(&names);
        let button = gtk::ToggleButton::builder()
            .child(&content)
            .css_classes(["flat", "clip-card"])
            // The name in it takes the room there is, the card does not.
            .hexpand(false)
            .focus_on_click(false)
            .name(id.to_string())
            .build();
        if let Some(first) = self.shown.first() {
            button.set_group(Some(&first.button));
        }
        self.follow_presses(&button, &shot, id);
        order_by_dragging(&button, &self.ordering, |card| Some(card.clone()));
        self.row.append(&button);
        Card {
            id,
            button,
            shot,
            photo,
            title,
            name,
            length,
        }
    }

    /// A press chooses the card, and in the one chosen already goes to the
    /// moment under the pointer.
    fn follow_presses(&self, button: &gtk::ToggleButton, shot: &Shot, id: u64) {
        let pressed = Rc::new(Cell::new(None));
        let press = gtk::GestureClick::new();
        press.set_propagation_phase(gtk::PropagationPhase::Capture);
        press.connect_pressed({
            let (pressed, button, shot) =
                (Rc::clone(&pressed), button.downgrade(), shot.downgrade());
            move |_, _, x, y| {
                let place = || {
                    let (button, shot) = (button.upgrade()?, shot.upgrade()?);
                    let at = gtk::graphene::Point::new(x as f32, y as f32);
                    let at = button.compute_point(&shot, &at)?;
                    let share = f64::from(at.x()) / f64::from(shot.width().max(1));
                    button.is_active().then_some(share.clamp(0.0, 1.0))
                };
                pressed.set(place());
            }
        });
        button.add_controller(press);
        let input = self.input.clone();
        button.connect_clicked(move |_| {
            let _ = input.send(Input::ChooseClip(id, pressed.take()));
        });
    }
}

impl Card {
    fn show(&self, view: &CardView, shape: Shape) {
        let (width, height) = shape.size(HEIGHT);
        // Two sides of a video are even, those of a card need not be.
        let width = if shape == Shape::Tall {
            HEIGHT * 9 / 16
        } else {
            width
        };
        let height = if shape == Shape::Tall { HEIGHT } else { height };
        let (width, height) = (width.cast_signed(), height.cast_signed());
        self.shot.set_size_request(width, height);
        self.button.set_width_request(width.max(LEAST_WIDTH));
        self.shot
            .set_picture(view.picture.as_ref(), view.is_covering);
        self.photo.set_visible(view.is_photo);
        self.title.set_visible(view.has_title);
        let stem = Path::new(&view.name).file_stem();
        let short = stem.map_or_default(|stem| stem.to_string_lossy().into_owned());
        self.name.set_label(&short);
        let length = if view.is_empty {
            i18n("Nothing left")
        } else if view.is_photo {
            i18n("{seconds} s").replace("{seconds}", &view.seconds.round().to_string())
        } else {
            playback_time(view.seconds)
        };
        self.length.set_label(&length);
        let told = match (view.is_photo, view.has_title) {
            (true, false) => i18n("{name}, photo, {length}"),
            (true, true) => i18n("{name}, photo with a title, {length}"),
            (false, false) => i18n("{name}, video, {length}"),
            (false, true) => i18n("{name}, video with a title, {length}"),
        };
        let told = told
            .replace("{length}", &length)
            .replace("{name}", &view.name);
        self.button.set_tooltip_text(Some(&view.name));
        self.button
            .update_property(&[gtk::accessible::Property::Label(&told)]);
    }
}

fn id_of(card: &gtk::Widget) -> Option<u64> {
    card.widget_name().parse().ok()
}

fn place_of(card: &gtk::Widget) -> Option<usize> {
    let mut before = std::iter::successors(card.prev_sibling(), WidgetExt::prev_sibling);
    card.parent().is_some().then(|| before.by_ref().count())
}

/// The arrows go from card to card, with Alt they take the card along, and
/// Delete takes it out.
fn follow_keys(row: &gtk::Box, input: &relm4::Sender<Input>) {
    let keys = gtk::EventControllerKey::new();
    // The scrolled row takes the arrows for itself.
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let input = input.clone();
    keys.connect_key_pressed(move |keys, key, _, state| {
        let row = keys.widget();
        let Some(card) = row.and_then(|row| row.focus_child()) else {
            return glib::Propagation::Proceed;
        };
        let is_alt = state.contains(gdk::ModifierType::ALT_MASK);
        let is_next = match key {
            gdk::Key::Left => card.direction() == gtk::TextDirection::Rtl,
            gdk::Key::Right => card.direction() != gtk::TextDirection::Rtl,
            gdk::Key::Delete | gdk::Key::KP_Delete => {
                if let Some(id) = id_of(&card) {
                    let _ = input.send(Input::RemoveClip(id));
                }
                return glib::Propagation::Stop;
            }
            _ => return glib::Propagation::Proceed,
        };
        let beside = if is_next {
            card.next_sibling()
        } else {
            card.prev_sibling()
        };
        if let Some(beside) = beside {
            let to = place_of(&beside);
            if let (true, Some(id), Some(to)) = (is_alt, id_of(&card), to) {
                let _ = input.send(Input::MoveClip(id, to));
            } else {
                beside.grab_focus();
            }
        }
        glib::Propagation::Stop
    });
    row.add_controller(keys);
}
