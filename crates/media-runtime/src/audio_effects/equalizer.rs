//! Binds equalizer dialog to app settings/mpv callbacks.

use adw::prelude::*;
use big_gtk_kit::tooltip;
use big_media_widgets::layout::secondary_window::secondary_window;
use big_media_widgets::layout::toolbar_pane::{
    BigToolbarHeader, BigToolbarHeaderSpec, BigToolbarPane, BigToolbarPaneSpec,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use crate::i18n::{gettext_noop, i18n};
use crate::player::mpv_backend::MpvBackend;
use crate::settings::keys;

use super::{EQ_LABELS, parse_eq_bands, rebuild_filters};

/// `id` is what `EQ_PRESET` stores; `name` is the label (a msgid) every
/// surface shows.
struct EqPreset {
    id: &'static str,
    name: &'static str,
    gains: [f64; 10],
}

fn presets() -> Vec<EqPreset> {
    vec![
        EqPreset {
            id: "flat",
            name: gettext_noop("Normal"),
            gains: [0.0; 10],
        },
        EqPreset {
            id: "bass boost",
            name: gettext_noop("More bass"),
            gains: [6.0, 5.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        },
        EqPreset {
            id: "treble boost",
            name: gettext_noop("More treble"),
            gains: [0.0, 0.0, 0.0, 0.0, 0.0, 2.0, 4.0, 5.0, 6.0, 6.0],
        },
        EqPreset {
            id: "pop",
            name: gettext_noop("Pop"),
            gains: [1.0, 3.0, 5.0, 4.0, 2.0, -1.0, -2.0, -1.0, 2.0, 4.0],
        },
        EqPreset {
            id: "rock",
            name: gettext_noop("Rock"),
            gains: [5.0, 4.0, 2.0, 0.0, -2.0, -1.0, 0.0, 3.0, 4.0, 5.0],
        },
        EqPreset {
            id: "jazz",
            name: gettext_noop("Jazz"),
            gains: [3.0, 2.0, 1.0, 2.0, -2.0, -2.0, 0.0, 2.0, 3.0, 4.0],
        },
        EqPreset {
            id: "classical",
            name: gettext_noop("Classical"),
            gains: [5.0, 4.0, 3.0, 2.0, -1.0, -1.0, 0.0, 3.0, 4.0, 5.0],
        },
        EqPreset {
            id: "vocal",
            name: gettext_noop("Voices"),
            gains: [-2.0, -1.0, 0.0, 3.0, 5.0, 5.0, 3.0, 1.0, 0.0, -1.0],
        },
        EqPreset {
            id: "electronic",
            name: gettext_noop("Electronic"),
            gains: [5.0, 4.0, 2.0, 0.0, -2.0, 0.0, 2.0, 4.0, 5.0, 5.0],
        },
    ]
}

/// The preset labels (translation msgids, "Normal" first), in dialog order.
pub fn equalizer_preset_names() -> Vec<&'static str> {
    presets().iter().map(|preset| preset.name).collect()
}

/// The preset these saved bands (`EQ_BANDS` text) match, by index
/// (`None`: set by hand).
pub fn equalizer_preset_matching(bands: &str) -> Option<usize> {
    let gains = parse_eq_bands(bands);
    presets().iter().position(|preset| {
        preset
            .gains
            .iter()
            .zip(gains)
            .all(|(want, have)| (want - have).abs() < 0.05)
    })
}

pub fn create_equalizer_dialog(
    settings: &crate::settings::Settings,
    mpv: Option<Arc<MpvBackend>>,
    on_change: Option<Rc<dyn Fn()>>,
) -> adw::Window {
    let main_box = create_equalizer_content(settings, mpv, on_change);
    let dialog = secondary_window(|builder| {
        builder
            .title(i18n("Equalizer"))
            .default_width(520)
            .modal(false)
    });

    let toolbar_pane = BigToolbarPane::new(BigToolbarPaneSpec::new());
    let header = BigToolbarHeader::new(BigToolbarHeaderSpec::new());
    toolbar_pane.add_top_bar(header.root());
    toolbar_pane.set_content(&main_box);
    let toolbar_view = toolbar_pane.into_root();
    dialog.set_content(Some(&toolbar_view));

    dialog
}

/// The equalizer itself (presets, bands, reset), to show in a dialog or
/// straight inside another view.
pub fn create_equalizer_content(
    settings: &crate::settings::Settings,
    mpv: Option<Arc<MpvBackend>>,
    on_change: Option<Rc<dyn Fn()>>,
) -> gtk::Box {
    let main_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_top(8)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();

    // The stored text is clamped like every other reader of it: a hand-edited
    // value outside the sliders' range would otherwise reach mpv.
    let eq_gains = Rc::new(RefCell::new(parse_eq_bands(
        &settings.get_string(keys::EQ_BANDS),
    )));
    let updating_from_preset: Rc<Cell<bool>> = Rc::new(Cell::new(false));

    // Preset selector, at the top.
    let preset_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .halign(gtk::Align::Center)
        .margin_top(4)
        .margin_bottom(4)
        .build();

    let preset_label = gtk::Label::new(Some(&i18n("Profile")));

    let preset_names: Vec<String> = presets().iter().map(|p| i18n(p.name)).collect();
    let preset_refs: Vec<&str> = preset_names.iter().map(String::as_str).collect();
    let preset_list = gtk::StringList::new(&preset_refs);
    let preset_combo = big_relm4_components::input::dropdown::build_drop_down(
        gtk::DropDown::builder().model(&preset_list),
    );

    let current_preset = settings.get_string(keys::EQ_PRESET);
    let preset_idx = presets()
        .iter()
        .position(|p| p.id.eq_ignore_ascii_case(&current_preset))
        .unwrap_or(0);
    preset_combo.set_selected(preset_idx as u32);

    preset_box.append(&preset_label);
    preset_box.append(&preset_combo);

    // Reset button
    let reset_button = tooltip::icon_button(
        "edit-clear-symbolic",
        &i18n("Reset"),
        &["image-button", "flat"],
    );
    preset_box.append(&reset_button);

    main_box.append(&preset_box);

    // EQ sliders: dB scale on the left, then the 10 band sliders.
    let eq_area = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .halign(gtk::Align::Center)
        .build();

    // dB scale labels (left side)
    let db_scale = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .margin_end(4)
        .build();
    // Spacer for freq_label height alignment
    let db_spacer_top = gtk::Label::new(Some(""));
    db_spacer_top.set_height_request(20);
    db_scale.append(&db_spacer_top);
    // dB markers
    for db_val in &["+12", "+6", "0", "-6", "-12"] {
        let decibel_marker_label = gtk::Label::new(Some(db_val));
        decibel_marker_label.add_css_class("dim-label");
        decibel_marker_label.add_css_class("caption");
        decibel_marker_label.set_vexpand(true);
        decibel_marker_label.set_valign(gtk::Align::Center);
        db_scale.append(&decibel_marker_label);
    }
    // Spacer for val_label height alignment
    let db_spacer_bot = gtk::Label::new(Some(""));
    db_spacer_bot.set_height_request(20);
    db_scale.append(&db_spacer_bot);
    eq_area.append(&db_scale);

    let sliders_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .halign(gtk::Align::Center)
        .build();

    let initial_gains = *eq_gains.borrow();
    let eq_adjs: Rc<Vec<gtk::Adjustment>> = {
        let mut adjs = Vec::with_capacity(10);
        for i in 0..10 {
            let band_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(2)
                .build();

            let freq_label = gtk::Label::new(Some(EQ_LABELS[i]));
            freq_label.add_css_class("dim-label");
            freq_label.add_css_class("caption");
            freq_label.set_width_chars(3);
            band_box.append(&freq_label);

            let adj = gtk::Adjustment::new(initial_gains[i], -12.0, 12.0, 0.5, 1.0, 0.0);
            let scale = big_gtk_kit::slider::build(
                gtk::Scale::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .adjustment(&adj)
                    .inverted(true)
                    .draw_value(false)
                    .height_request(160),
            );
            scale.add_mark(0.0, gtk::PositionType::Right, None);
            let frequency = match EQ_LABELS[i].strip_suffix('k') {
                Some(khz) => format!("{khz} kHz"),
                None => format!("{} Hz", EQ_LABELS[i]),
            };
            let band_name = i18n("Equalizer, {band}").replace("{band}", &frequency);
            scale.update_property(&[gtk::accessible::Property::Label(&band_name)]);
            band_box.append(&scale);

            let val_label = gtk::Label::builder()
                .label(format!("{:.0}", initial_gains[i]))
                .width_chars(3)
                .build();
            val_label.add_css_class("dim-label");
            val_label.add_css_class("caption");
            band_box.append(&val_label);

            {
                let gains = eq_gains.clone();
                let s = settings.clone();
                let m = mpv.clone();
                let gain_value_label = val_label;
                let updating = updating_from_preset.clone();
                let debounce = big_gtk_kit::timer::OnceTimer::new();
                let on_chg = on_change.clone();
                adj.connect_value_changed(move |adj| {
                    let value = adj.value();
                    gains.borrow_mut()[i] = value;
                    gain_value_label.set_label(&format!("{value:.0}"));

                    if updating.get() {
                        return;
                    }

                    let gains = gains.clone();
                    let s = s.clone();
                    let m = m.clone();
                    let on_chg2 = on_chg.clone();
                    debounce.arm(Duration::from_millis(150), move || {
                        let current = *gains.borrow();
                        commit_gains(&s, &current, m.as_deref(), on_chg2.as_ref());
                    });
                });
            }

            adjs.push(adj);
            sliders_box.append(&band_box);
        }
        Rc::new(adjs)
    };

    eq_area.append(&sliders_box);
    main_box.append(&eq_area);

    // Frequency range labels: Bass, Mids, Highs.
    let range_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .halign(gtk::Align::Center)
        .margin_start(28) // offset for dB scale column
        .build();
    for (label, bands) in &[
        (gettext_noop("Bass"), 3),
        (gettext_noop("Mids"), 4),
        (gettext_noop("Highs"), 3),
    ] {
        let band_range_label = gtk::Label::new(Some(&i18n(label)));
        band_range_label.add_css_class("dim-label");
        band_range_label.add_css_class("caption");
        band_range_label.set_hexpand(false);
        // ~width proportional to number of bands
        band_range_label.set_width_chars(*bands * 5);
        range_box.append(&band_range_label);
    }
    main_box.append(&range_box);

    // Preset combo handler.
    {
        let adjs = eq_adjs.clone();
        let gains = eq_gains.clone();
        let s = settings.clone();
        let m = mpv.clone();
        let updating = updating_from_preset.clone();
        let on_chg = on_change.clone();
        preset_combo.connect_selected_notify(move |combo| {
            let idx = combo.selected() as usize;
            let all_presets = presets();
            if let Some(preset) = all_presets.get(idx) {
                let _ = s.put_string(keys::EQ_PRESET, preset.id);
                show_gains(&adjs, &gains, &updating, preset.gains);
                commit_gains(&s, &preset.gains, m.as_deref(), on_chg.as_ref());
            }
        });
    }

    // Reset button handler.
    {
        let adjs = eq_adjs;
        let gains = eq_gains;
        let s = settings.clone();
        let m = mpv;
        let updating = updating_from_preset;
        let on_chg = on_change;
        let pc = preset_combo;
        reset_button.connect_clicked(move |_| {
            pc.set_selected(0);
            store_normal_equalizer(&s);
            let normal = presets()[0].gains;
            show_gains(&adjs, &gains, &updating, normal);
            commit_gains(&s, &normal, m.as_deref(), on_chg.as_ref());
        });
    }

    main_box
}

/// Move the sliders to `values` without each one saving on its own.
fn show_gains(
    adjustments: &[gtk::Adjustment],
    gains: &RefCell<[f64; 10]>,
    updating: &Cell<bool>,
    values: [f64; 10],
) {
    updating.set(true);
    *gains.borrow_mut() = values;
    for (adjustment, value) in adjustments.iter().zip(values) {
        adjustment.set_value(value);
    }
    updating.set(false);
}

/// Store the "Normal" preset, the equalizer's Reset and the video player's
/// "Back to Normal" alike. Applying it to the player is the caller's.
pub fn store_normal_equalizer(settings: &crate::settings::Settings) {
    let normal = &presets()[0];
    let _ = settings.put_string(keys::EQ_PRESET, normal.id);
    let _ = settings.put_string(keys::EQ_BANDS, &bands_text(&normal.gains));
}

/// `EQ_BANDS` text: one gain a band, one decimal, `;` between them.
fn bands_text(gains: &[f64; 10]) -> String {
    gains
        .iter()
        .map(|gain| format!("{gain:.1}"))
        .collect::<Vec<_>>()
        .join(";")
}

/// Save `gains`, play them, and tell the owner.
fn commit_gains(
    settings: &crate::settings::Settings,
    gains: &[f64; 10],
    mpv: Option<&MpvBackend>,
    on_change: Option<&Rc<dyn Fn()>>,
) {
    let _ = settings.put_string(keys::EQ_BANDS, &bands_text(gains));
    if let Some(mpv) = mpv {
        rebuild_filters(settings, gains, mpv);
    }
    if let Some(on_change) = on_change {
        on_change();
    }
}

#[cfg(test)]
mod tests {
    /// The text every saved `EQ_BANDS` has, which `parse_eq_bands` reads.
    #[test]
    fn normal_bands_keep_their_text() {
        assert_eq!(
            super::bands_text(&super::presets()[0].gains),
            "0.0;0.0;0.0;0.0;0.0;0.0;0.0;0.0;0.0;0.0"
        );
        assert_eq!(
            super::bands_text(&[-1.25, 0.0, 6.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 12.0]),
            "-1.2;0.0;6.0;0.0;0.0;0.0;0.0;0.0;0.0;12.0"
        );
    }

    /// Settings saved before the labels changed name their preset by these
    /// ids; a renamed id would drop every saved choice back to the first.
    #[test]
    fn preset_ids_keep_saved_choices() {
        let ids: Vec<&str> = super::presets().iter().map(|preset| preset.id).collect();
        assert_eq!(
            ids,
            [
                "flat",
                "bass boost",
                "treble boost",
                "pop",
                "rock",
                "jazz",
                "classical",
                "vocal",
                "electronic"
            ]
        );
    }
}
