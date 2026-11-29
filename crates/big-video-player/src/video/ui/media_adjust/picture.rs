//! The settings panel's "Picture" page: ready-made looks over the current
//! frame, then brightness and color as levels said in words.

use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::{gdk, glib};

use super::SLIDER_DEBOUNCE;
use super::level_row::{LevelRow, LevelSpec, level_list, level_words};
use crate::i18n::i18n;
use crate::player::mpv_backend::MpvBackend;
use big_media_runtime::i18n::gettext_noop;
use big_media_widgets::input::debounce::connect_debounced_adjustment;
use big_media_widgets::input::radio_group::make_radio_group;

/// mpv's video equalizer, in the order [`Look::levels`] lists it.
#[derive(Clone, Copy)]
enum Level {
    Brightness,
    Contrast,
    Saturation,
    Gamma,
    Hue,
}

const LEVELS: [Level; 5] = [
    Level::Brightness,
    Level::Contrast,
    Level::Saturation,
    Level::Gamma,
    Level::Hue,
];

impl Level {
    fn read(self, mpv: &MpvBackend) -> i64 {
        match self {
            Self::Brightness => mpv.get_brightness(),
            Self::Contrast => mpv.get_contrast(),
            Self::Saturation => mpv.get_saturation(),
            Self::Gamma => mpv.get_gamma(),
            Self::Hue => mpv.get_hue(),
        }
    }

    fn write(self, mpv: &MpvBackend, value: i64) {
        match self {
            Self::Brightness => mpv.set_brightness(value),
            Self::Contrast => mpv.set_contrast(value),
            Self::Saturation => mpv.set_saturation(value),
            Self::Gamma => mpv.set_gamma(value),
            Self::Hue => mpv.set_hue(value),
        }
    }

    fn spec(self, initial: i64) -> LevelSpec {
        let (title, subtitle) = match self {
            Self::Brightness => (i18n("Brightness"), None),
            Self::Contrast => (i18n("Contrast"), None),
            Self::Saturation => (i18n("Colors"), Some(i18n("How strong the colors are"))),
            Self::Gamma => (i18n("Gamma"), Some(i18n("Lightens or darkens the shadows"))),
            Self::Hue => (
                i18n("Hue"),
                Some(i18n("Turns every color around the wheel")),
            ),
        };
        LevelSpec {
            title,
            subtitle,
            range: (-100.0, 100.0, 1.0),
            normal: 0.0,
            initial: initial as f64,
            words: level_words,
        }
    }
}

/// A ready-made look: its name (a msgid), the style class that shows it on
/// the frame, and its levels in [`LEVELS`] order.
struct Look {
    name: &'static str,
    class: &'static str,
    levels: [i64; 5],
}

const LOOKS: [Look; 4] = [
    Look {
        name: gettext_noop("Normal"),
        class: "look-normal",
        levels: [0, 0, 0, 0, 0],
    },
    Look {
        name: gettext_noop("Vivid"),
        class: "look-vivid",
        levels: [0, 10, 35, 0, 0],
    },
    Look {
        name: gettext_noop("Cinema"),
        class: "look-cinema",
        levels: [-5, 15, -15, -10, 0],
    },
    Look {
        name: gettext_noop("Brighter"),
        class: "look-brighter",
        levels: [10, 0, 5, 20, 0],
    },
];

/// The look `levels` are, if any.
fn matching_look(levels: [i64; 5]) -> Option<usize> {
    LOOKS.iter().position(|look| look.levels == levels)
}

/// The page; `still` is a frame of the video to show each look on.
pub(crate) fn build_picture_section(
    mpv: &Arc<MpvBackend>,
    still: Option<gdk::Paintable>,
) -> gtk::Widget {
    let rows: Vec<LevelRow> = LEVELS
        .iter()
        .map(|level| {
            let row = LevelRow::new(level.spec(level.read(mpv)));
            let (mpv, level) = (Arc::clone(mpv), *level);
            connect_debounced_adjustment(&row.adjustment, SLIDER_DEBOUNCE, move |value| {
                level.write(&mpv, value.round() as i64);
            });
            row
        })
        .collect();
    let adjustments: Vec<gtk::Adjustment> = rows.iter().map(|row| row.adjustment.clone()).collect();
    let temperature = temperature_row(mpv);
    let page = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(24)
        .build();
    page.append(&look_tiles(&adjustments, still));
    page.append(&level_list(rows.iter().chain([&temperature])));
    page.upcast()
}

/// Warm to cool: the one color control mpv has no GPU property for, so it is
/// a software filter, on only away from normal.
fn temperature_row(mpv: &Arc<MpvBackend>) -> LevelRow {
    use crate::video::ui::filters::{
        TEMPERATURE_VF_LABEL, colortemp_vf, temperature_kelvin, temperature_position,
    };
    let row = LevelRow::new(LevelSpec {
        title: i18n("Color Temperature"),
        subtitle: Some(i18n("Uses more processing power while on")),
        range: (-100.0, 100.0, 1.0),
        normal: 0.0,
        initial: temperature_position(&mpv.get_vf()),
        words: temperature_words,
    });
    let mpv = Arc::clone(mpv);
    connect_debounced_adjustment(&row.adjustment, SLIDER_DEBOUNCE, move |position| {
        if position.round() == 0.0 {
            mpv.vf_remove(TEMPERATURE_VF_LABEL);
        } else {
            mpv.vf_append(
                TEMPERATURE_VF_LABEL,
                &colortemp_vf(temperature_kelvin(position)),
            );
        }
    });
    row
}

/// A temperature position (-100 warm to 100 cool) in words.
fn temperature_words(position: f64) -> String {
    match position.round() as i64 {
        0 => i18n("Normal"),
        1..=40 => i18n("A little cooler"),
        41.. => i18n("Cooler"),
        -40..=-1 => i18n("A little warmer"),
        _ => i18n("Warmer"),
    }
}

/// The looks as tiles over the levels' `adjustments`: picking one sets every
/// level; moving a level away from every look leaves none picked.
fn look_tiles(adjustments: &[gtk::Adjustment], still: Option<gdk::Paintable>) -> gtk::Box {
    // Room above for the chosen tile's ring, which the scroller would cut.
    let tiles = gtk::Box::builder()
        .spacing(8)
        .homogeneous(true)
        .margin_top(4)
        .build();
    tiles.update_property(&[gtk::accessible::Property::Label(&i18n("Look"))]);
    let mut buttons: Vec<gtk::ToggleButton> = Vec::new();
    for look in &LOOKS {
        let tile = look_tile(&i18n(look.name), look.class, still.as_ref());
        tile.set_group(buttons.first());
        let adjustments = adjustments.to_vec();
        let levels = look.levels;
        tile.connect_clicked(move |_| {
            for (adjustment, level) in adjustments.iter().zip(levels) {
                adjustment.set_value(level as f64);
            }
        });
        tiles.append(&tile);
        buttons.push(tile);
    }
    // Held by the adjustments, which the sliders hold: weak, or a cycle.
    let weak_adjustments: Rc<[glib::WeakRef<gtk::Adjustment>]> =
        adjustments.iter().map(ObjectExt::downgrade).collect();
    let weak_buttons: Rc<[glib::WeakRef<gtk::ToggleButton>]> =
        buttons.iter().map(ObjectExt::downgrade).collect();
    let show_match = move || {
        let levels: [i64; 5] = std::array::from_fn(|index| {
            weak_adjustments
                .get(index)
                .and_then(glib::WeakRef::upgrade)
                .map_or(0, |adjustment| adjustment.value().round() as i64)
        });
        let matching = matching_look(levels);
        for (index, button) in weak_buttons.iter().enumerate() {
            if let Some(button) = button.upgrade() {
                button.set_active(matching == Some(index));
            }
        }
    };
    show_match();
    make_radio_group(&buttons);
    let show_match = Rc::new(show_match);
    for adjustment in adjustments {
        let show_match = Rc::clone(&show_match);
        adjustment.connect_value_changed(move |_| show_match());
    }
    tiles
}

fn look_tile(name: &str, class: &str, still: Option<&gdk::Paintable>) -> gtk::ToggleButton {
    let scene = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Cover)
        .height_request(52)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["look-scene", class])
        .build();
    scene.set_paintable(still);
    let check = gtk::Image::builder()
        .icon_name("object-select-symbolic")
        .halign(gtk::Align::End)
        .valign(gtk::Align::Start)
        .margin_top(4)
        .margin_end(4)
        .css_classes(["tile-check"])
        .build();
    let overlay = gtk::Overlay::builder().child(&scene).build();
    overlay.add_overlay(&check);
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .build();
    content.append(&overlay);
    content.append(
        &gtk::Label::builder()
            .label(name)
            .css_classes(["caption"])
            .build(),
    );
    let tile = gtk::ToggleButton::builder()
        .child(&content)
        .css_classes(["flat", "look-tile"])
        .accessible_role(gtk::AccessibleRole::Radio)
        .build();
    tile.update_property(&[gtk::accessible::Property::Label(name)]);
    tile.bind_property("active", &check, "visible")
        .sync_create()
        .build();
    tile
}

#[cfg(test)]
mod tests {
    use super::{LOOKS, matching_look};

    #[test]
    fn temperature_said_by_direction() {
        assert_eq!(super::temperature_words(0.0), "Normal");
        assert_eq!(super::temperature_words(-20.0), "A little warmer");
        assert_eq!(super::temperature_words(-100.0), "Warmer");
        assert_eq!(super::temperature_words(41.0), "Cooler");
    }

    #[test]
    fn looks_match_only_themselves() {
        for (index, look) in LOOKS.iter().enumerate() {
            assert_eq!(matching_look(look.levels), Some(index));
        }
        assert_eq!(matching_look([0, 0, 1, 0, 0]), None);
    }
}
