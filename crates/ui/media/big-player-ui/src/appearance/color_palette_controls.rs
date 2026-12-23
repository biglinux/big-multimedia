//! Rows the audio and video players' Appearance pages share.

use adw::prelude::*;
use big_media_data::i18n::{gettext_noop, i18n};
use big_media_data::settings::Settings;
use big_media_widgets::theme::{self, opaque_rgba, parse_hex_color};
use big_relm4_components::layout::preferences::BigPreferencesGroupSpec;
use big_relm4_components::list::button_strip_row::{BigButtonStripRow, BigButtonStripRowSpec};
use gtk::gdk;
use std::rc::Rc;

use big_media_components::player_chrome::percent_text;

pub(super) struct ColorPreset {
    pub(super) bg: &'static str,
    pub(super) font: &'static str,
    pub(super) icon: &'static str,
    pub(super) dialog: &'static str,
}

pub(super) const PRESET_LABELS: [&str; 12] = [
    gettext_noop("Custom"),
    gettext_noop("Light"),
    gettext_noop("Dark"),
    "Solarized Light",
    "Solarized Dark",
    "Monokai",
    "Dracula",
    "Nord",
    "Tokyo Night",
    "Catppuccin Mocha",
    "Rose Pine",
    gettext_noop("Pink Light"),
];

pub(super) const PRESETS: [ColorPreset; 11] = [
    ColorPreset {
        bg: "#FFFFFF",
        font: "#000000",
        icon: "#000000",
        dialog: "#F0F0F0",
    },
    ColorPreset {
        bg: "#1C1C1C",
        font: "#FFFFFF",
        icon: "#FFFFFF",
        dialog: "#2A2A2A",
    },
    ColorPreset {
        bg: "#FDF6E3",
        font: "#073642",
        icon: "#0B6E4F",
        dialog: "#EEE8D5",
    },
    ColorPreset {
        bg: "#002B36",
        font: "#93A1A1",
        icon: "#268BD2",
        dialog: "#073642",
    },
    ColorPreset {
        bg: "#272822",
        font: "#F8F8F2",
        icon: "#66D9EF",
        dialog: "#3A3B34",
    },
    ColorPreset {
        bg: "#282A36",
        font: "#F8F8F2",
        icon: "#BD93F9",
        dialog: "#3A3C4E",
    },
    ColorPreset {
        bg: "#2E3440",
        font: "#D8DEE9",
        icon: "#88C0D0",
        dialog: "#3B4252",
    },
    ColorPreset {
        bg: "#1A1B26",
        font: "#C0CAF5",
        icon: "#7AA2F7",
        dialog: "#1F2335",
    },
    ColorPreset {
        bg: "#1E1E2E",
        font: "#F5E0DC",
        icon: "#89B4FA",
        dialog: "#181825",
    },
    ColorPreset {
        bg: "#191724",
        font: "#E0DEF4",
        icon: "#EBBCBA",
        dialog: "#1F1D2E",
    },
    ColorPreset {
        bg: "#FFE4EC",
        font: "#4A2040",
        icon: "#D63384",
        dialog: "#FFD0DD",
    },
];

/// Untitled: its first row is named "Theme" already.
pub(super) fn color_source_group() -> adw::PreferencesGroup {
    adw::PreferencesGroup::new()
}

/// Adds to `group` the "Theme" dropdown naming `values` with `labels`,
/// set to `current`, or to `values[fallback]` when `current` is none of them.
pub(super) fn color_source_row(
    group: &adw::PreferencesGroup,
    values: &[&'static str],
    labels: impl IntoIterator<Item = String>,
    current: &str,
    fallback: usize,
) -> adw::ComboRow {
    let selected = values
        .iter()
        .position(|&value| value == current)
        .unwrap_or(fallback);
    let labels: Vec<String> = labels.into_iter().collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let row = big_gtk_kit::dropdown::choice_row(&i18n("Theme"), &labels);
    row.set_selected(u32::try_from(selected).unwrap_or(0));
    group.add(&row);
    row
}

/// Saves under `key` the source `dropdown` picks from `values`, and shows
/// `custom_group` only while that source is the custom one.
pub(super) fn save_color_source(
    dropdown: &adw::ComboRow,
    values: &[&'static str],
    key: big_media_data::settings::keys::StringKey,
    settings: &Settings,
    custom_group: adw::PreferencesGroup,
    on_changed: &Rc<dyn Fn()>,
) {
    let values: Box<[&'static str]> = values.into();
    let settings = settings.clone();
    let on_changed = on_changed.clone();
    dropdown.connect_selected_notify(move |dropdown| {
        let value = values
            .get(dropdown.selected() as usize)
            .copied()
            .unwrap_or(theme::COLOR_SOURCE_CUSTOM);
        let _ = settings.put_string(key, value);
        custom_group.set_visible(value == theme::COLOR_SOURCE_CUSTOM);
        on_changed();
    });
}

/// A slider from Opaque to Transparent over the opacity fraction `key` holds,
/// shown as transparency in percent from 0 to `max`; the setting keeps storing
/// the opacity.
pub(super) fn transparency_row(
    title: &str,
    max: f64,
    key: big_media_data::settings::keys::DoubleKey,
    settings: &Settings,
    on_changed: &Rc<dyn Fn()>,
) -> adw::PreferencesRow {
    let value = gtk::Label::builder()
        .css_classes(["numeric", "dimmed"])
        .valign(gtk::Align::Start)
        .build();
    let line = gtk::Box::builder().spacing(12).build();
    line.append(
        &gtk::Label::builder()
            .label(title)
            .xalign(0.0)
            .wrap(true)
            .hexpand(true)
            .build(),
    );
    line.append(&value);

    let scale = big_gtk_kit::slider::with_range(gtk::Orientation::Horizontal, 0.0, max, 5.0);
    scale.set_draw_value(false);
    scale.set_round_digits(0);
    scale.update_property(&[gtk::accessible::Property::Label(title)]);
    // Mark labels would be centered on the ends and overflow the row.
    let ends = gtk::Box::builder()
        .spacing(12)
        .css_classes(["caption", "dimmed"])
        .build();
    ends.append(
        &gtk::Label::builder()
            .label(i18n("Opaque"))
            .xalign(0.0)
            .hexpand(true)
            .build(),
    );
    ends.append(&gtk::Label::new(Some(&i18n("Transparent"))));
    let show = move |scale: &gtk::Scale| {
        let text = percent_text(scale.value());
        scale.update_property(&[gtk::accessible::Property::ValueText(&text)]);
        value.set_label(&text);
    };
    scale.set_value(transparency_percent(settings.get_double(key), max));
    show(&scale);

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .margin_top(12)
        .margin_bottom(8)
        .margin_start(12)
        .margin_end(12)
        .build();
    content.append(&line);
    content.append(&scale);
    content.append(&ends);

    let settings = settings.clone();
    let on_changed = on_changed.clone();
    scale.connect_value_changed(move |scale| {
        show(scale);
        let _ = settings.put_double(key, opacity_of_transparency(scale.value()));
        on_changed();
    });
    // Tab goes straight to the slider, which carries the name and value.
    let row = adw::PreferencesRow::builder()
        .title(title)
        .activatable(false)
        .focusable(false)
        .child(&content)
        .build();
    row.update_property(&[gtk::accessible::Property::Label(title)]);
    row
}

/// The transparency in whole percent that `opacity`, a fraction, gives, at
/// most `max`.
fn transparency_percent(opacity: f64, max: f64) -> f64 {
    (100.0 - opacity * 100.0).round().clamp(0.0, max)
}

fn opacity_of_transparency(percent: f64) -> f64 {
    (100.0 - percent) / 100.0
}

pub(super) struct CustomColorKeys {
    pub(super) background: &'static str,
    pub(super) font: &'static str,
    pub(super) icon: &'static str,
    pub(super) dialog: &'static str,
}

pub(super) fn add_custom_color_group(
    page: &adw::PreferencesPage,
    settings: &Settings,
    on_changed: &Rc<dyn Fn()>,
    keys: CustomColorKeys,
    current_source: &str,
) -> adw::PreferencesGroup {
    let custom_group = BigPreferencesGroupSpec::new(i18n("Custom Colors")).build();

    let preset_labels: Vec<String> = PRESET_LABELS.iter().map(|label| i18n(label)).collect();
    let preset_labels: Vec<&str> = preset_labels.iter().map(String::as_str).collect();
    let preset_dropdown = big_gtk_kit::dropdown::choice_row(&i18n("Color Preset"), &preset_labels);
    custom_group.add(&preset_dropdown);

    let bg_button = add_color_row(
        &custom_group,
        &i18n("Background Color"),
        keys.background,
        settings,
        on_changed,
    );
    let fg_button = add_color_row(
        &custom_group,
        &i18n("Font Color"),
        keys.font,
        settings,
        on_changed,
    );
    let icon_button = add_color_row(
        &custom_group,
        &i18n("Icon Color"),
        keys.icon,
        settings,
        on_changed,
    );
    let dialog_button = add_color_row(
        &custom_group,
        &i18n("Dialogs and Menus Color"),
        keys.dialog,
        settings,
        on_changed,
    );

    preset_dropdown.connect_selected_notify(move |dropdown| {
        let idx = dropdown.selected() as usize;
        if idx == 0 {
            return;
        }
        if let Some(preset) = PRESETS.get(idx - 1) {
            for (button, color) in [
                (&bg_button, preset.bg),
                (&fg_button, preset.font),
                (&icon_button, preset.icon),
                (&dialog_button, preset.dialog),
            ] {
                if let Some(color) = parse_hex_color(color) {
                    button.set_rgba(&opaque_rgba(color));
                }
            }
        }
    });

    custom_group.set_visible(current_source == big_media_widgets::theme::COLOR_SOURCE_CUSTOM);
    page.add(&custom_group);
    custom_group
}

fn rgba_to_hex(rgba: gdk::RGBA) -> String {
    let red = (rgba.red() * 255.0) as u8;
    let green = (rgba.green() * 255.0) as u8;
    let blue = (rgba.blue() * 255.0) as u8;
    format!("#{red:02X}{green:02X}{blue:02X}")
}

fn add_color_row(
    group: &adw::PreferencesGroup,
    title: &str,
    key: &str,
    settings: &Settings,
    on_changed: &Rc<dyn Fn()>,
) -> gtk::ColorDialogButton {
    let button = gtk::ColorDialogButton::builder()
        .valign(gtk::Align::Center)
        .build();
    button.set_dialog(&gtk::ColorDialog::new());
    button.set_rgba(&opaque_rgba(super::saved_color(settings, key)));
    let row_builder = BigButtonStripRow::new(BigButtonStripRowSpec::new(title));
    row_builder.append(&button);
    row_builder.root().set_activatable_widget(Some(&button));
    let settings = settings.clone();
    let key = key.to_string();
    let on_changed = on_changed.clone();
    button.connect_rgba_notify(move |button| {
        let _ = settings.set_string(&key, &rgba_to_hex(button.rgba()));
        on_changed();
    });
    let row = row_builder.into_root();
    group.add(&row);
    button
}

#[cfg(test)]
mod tests {
    use super::{
        PRESET_LABELS, PRESETS, opacity_of_transparency, rgba_to_hex, transparency_percent,
    };

    #[test]
    fn hex_drops_alpha() {
        let rgba = gtk::gdk::RGBA::new(0.5, 0.25, 1.0, 0.1);
        assert_eq!(rgba_to_hex(rgba), "#7F3FFF");
    }

    #[test]
    fn preset_arrays_stay_aligned() {
        assert_eq!(PRESET_LABELS.len(), PRESETS.len() + 1);
    }

    /// The slider shows transparency; the setting keeps the opacity it always held.
    #[test]
    fn transparency_row_inverts_stored_opacity() {
        assert_eq!(transparency_percent(0.95, 70.0), 5.0);
        assert!((opacity_of_transparency(30.0) - 0.70).abs() < 1e-9);
        assert_eq!(
            transparency_percent(0.10, 70.0),
            70.0,
            "the slider stops at its maximum"
        );
    }
}
