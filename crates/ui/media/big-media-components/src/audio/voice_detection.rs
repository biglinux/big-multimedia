//! How strictly voices are told from other sounds.

use gtk::prelude::*;

use crate::text::text as i18n;

/// The voice detector's sensitivity levels by name, from 1, very sensitive,
/// to 5, very strict.
#[must_use]
pub fn voice_level_names() -> [String; 5] {
    [
        i18n("Very sensitive"),
        i18n("Sensitive"),
        i18n("Normal"),
        i18n("Strict"),
        i18n("Very strict"),
    ]
}

/// A heading with `title` and its scale with a step per name; the heading
/// and a screen reader name the scale's level from `names`, the first
/// naming `first_level`.
#[must_use]
pub fn voice_detection_controls(
    title: &str,
    level: i32,
    first_level: i32,
    names: &[String],
) -> (gtk::Box, gtk::Scale) {
    let last_level = first_level + names.len() as i32 - 1;
    let level = level.clamp(first_level, last_level);
    let level_name = gtk::Label::builder().css_classes(["dim-label"]).build();
    let heading = gtk::Box::builder().spacing(12).build();
    heading.append(
        &gtk::Label::builder()
            .label(title)
            .xalign(0.0)
            .hexpand(true)
            .build(),
    );
    heading.append(&level_name);
    let scale = big_gtk_kit::slider::with_range(
        gtk::Orientation::Horizontal,
        f64::from(first_level),
        f64::from(last_level),
        1.0,
    );
    scale.set_round_digits(0);
    scale.set_draw_value(false);
    scale.set_value(f64::from(level));
    for mark in first_level..=last_level {
        scale.add_mark(f64::from(mark), gtk::PositionType::Bottom, None);
    }
    scale.update_property(&[gtk::accessible::Property::Label(title)]);
    let show_level = {
        let names = names.to_vec();
        let level_name = level_name.downgrade();
        move |scale: &gtk::Scale| {
            let level = (scale.value().round() as i32).clamp(first_level, last_level);
            let name = names[(level - first_level) as usize].as_str();
            scale.update_property(&[gtk::accessible::Property::ValueText(name)]);
            if let Some(level_name) = level_name.upgrade() {
                level_name.set_label(name);
            }
        }
    };
    show_level(&scale);
    scale.connect_value_changed(show_level);
    (heading, scale)
}
