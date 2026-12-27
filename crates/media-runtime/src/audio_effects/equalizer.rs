//! Binds equalizer dialog to app settings/mpv callbacks.

use adw::prelude::*;
use big_media_widgets::layout::secondary_window::{present_open, secondary_window};
use big_media_widgets::layout::toolbar_pane::{
    BigToolbarHeader, BigToolbarHeaderSpec, BigToolbarPane, BigToolbarPaneSpec,
};
use gtk::glib;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use crate::i18n::{gettext_noop, i18n};
use crate::player::mpv_backend::MpvBackend;
use crate::settings::keys;

use super::response_curve::ResponseCurve;
use super::{parse_eq_bands, rebuild_filters};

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
    preset_matching_gains(&parse_eq_bands(bands))
}

fn preset_matching_gains(gains: &[f64; 10]) -> Option<usize> {
    presets().iter().position(|preset| {
        preset
            .gains
            .iter()
            .zip(gains)
            .all(|(want, have)| (want - have).abs() < 0.05)
    })
}

const EQUALIZER_WINDOW_NAME: &str = "equalizer";

/// The equalizer in a window over `parent`; one already open comes forward.
pub fn present_equalizer_dialog(
    parent: &impl IsA<gtk::Window>,
    settings: &crate::settings::Settings,
    mpv: Option<Arc<MpvBackend>>,
) {
    if !present_open(parent, EQUALIZER_WINDOW_NAME) {
        present_equalizer_window(parent, &create_equalizer_content(settings, mpv, None));
    }
}

/// [`present_equalizer_dialog`] for a program that keeps the gains itself:
/// it starts at `gains`, in dB, and hands over each new curve. Gives the window
/// it opened, if none was.
pub fn present_equalizer(
    parent: &impl IsA<gtk::Window>,
    gains: [f64; 10],
    changed: impl Fn([f64; 10]) + 'static,
) -> Option<gtk::Window> {
    (!present_open(parent, EQUALIZER_WINDOW_NAME))
        .then(|| present_equalizer_window(parent, &equalizer_view(gains, changed)))
}

fn present_equalizer_window(parent: &impl IsA<gtk::Window>, main_box: &gtk::Box) -> gtk::Window {
    let dialog = secondary_window(|builder| {
        builder
            .title(i18n("Equalizer"))
            .default_width(680)
            .modal(false)
    });
    // Left to GTK, the first focus passes the profiles and lands on the curve.
    if let Some(profiles) = main_box.first_child() {
        let profiles = profiles.downgrade();
        dialog.connect_map(move |_| {
            if let Some(profiles) = profiles.upgrade() {
                profiles.child_focus(gtk::DirectionType::TabForward);
            }
        });
    }

    let toolbar_pane = BigToolbarPane::new(BigToolbarPaneSpec::new());
    let header = BigToolbarHeader::new(BigToolbarHeaderSpec::new());
    toolbar_pane.add_top_bar(header.root());
    toolbar_pane.set_content(main_box);
    let toolbar_view = toolbar_pane.into_root();
    dialog.set_content(Some(&toolbar_view));
    dialog.set_widget_name(EQUALIZER_WINDOW_NAME);
    dialog.set_transient_for(Some(parent));
    dialog.present();
    dialog.upcast()
}

/// The equalizer itself (preset pills over the response curve), to show in a
/// dialog or straight inside another view.
pub fn create_equalizer_content(
    settings: &crate::settings::Settings,
    mpv: Option<Arc<MpvBackend>>,
    on_change: Option<Rc<dyn Fn()>>,
) -> gtk::Box {
    let settings = settings.clone();
    // The stored text is clamped like every other reader of it: a
    // hand-edited value outside the sliders' range would otherwise reach mpv.
    let gains = parse_eq_bands(&settings.get_string(keys::EQ_BANDS));
    equalizer_view(gains, move |gains| {
        if let Some(preset) = preset_matching_gains(&gains) {
            let _ = settings.put_string(keys::EQ_PRESET, presets()[preset].id);
        }
        let _ = settings.put_string(keys::EQ_BANDS, &bands_text(&gains));
        if let Some(mpv) = &mpv {
            rebuild_filters(&settings, &gains, mpv);
        }
        if let Some(on_change) = &on_change {
            on_change();
        }
    })
}

/// Preset pills over the curve of `gains`; `changed` gets each new one, a drag
/// once it pauses.
fn equalizer_view(gains: [f64; 10], changed: impl Fn([f64; 10]) + 'static) -> gtk::Box {
    big_gtk_kit::css::install(PILLS_CSS, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    let main_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(16)
        .margin_bottom(24)
        .margin_start(24)
        .margin_end(24)
        .build();

    let bands = Rc::new(Bands {
        changed: Box::new(changed),
        gains: Cell::new(gains),
        custom: Cell::new(None),
        syncing: Cell::new(false),
        debounce: big_gtk_kit::timer::OnceTimer::new(),
    });

    let pill_box = adw::WrapBox::builder()
        .accessible_role(gtk::AccessibleRole::Group)
        .child_spacing(8)
        .line_spacing(8)
        .build();
    pill_box.update_property(&[gtk::accessible::Property::Label(&i18n("Profile"))]);
    let preset_pills: Vec<gtk::ToggleButton> = presets()
        .iter()
        .map(|preset| preset_pill(&i18n(preset.name)))
        .collect();
    let custom_pill = preset_pill(&i18n("Custom"));
    for pill in preset_pills.iter().chain([&custom_pill]) {
        if pill != &preset_pills[0] {
            pill.set_group(Some(&preset_pills[0]));
        }
        pill_box.append(pill);
    }
    main_box.append(&pill_box);

    let initial_gains = gains;
    let adjustments: Rc<[gtk::Adjustment; 10]> = Rc::new(std::array::from_fn(|band| {
        gtk::Adjustment::new(initial_gains[band], -12.0, 12.0, 0.5, 3.0, 0.0)
    }));
    bands.select_pill(&preset_pills, &custom_pill);
    let pills: Vec<gtk::ToggleButton> =
        preset_pills.iter().chain([&custom_pill]).cloned().collect();
    big_media_widgets::input::radio_group::make_radio_group(&pills);
    main_box.append(&ResponseCurve::new(&adjustments));

    let caption = gtk::Label::builder()
        .label(i18n(
            "Choose a profile or drag the points. The arrow keys move the focused point too.",
        ))
        .wrap(true)
        .xalign(0.0)
        .css_classes(["caption", "dim-label"])
        .build();
    main_box.append(&caption);

    // Weak: the pills hold the adjustments through their handlers.
    let pill_refs: Rc<[glib::WeakRef<gtk::ToggleButton>]> =
        preset_pills.iter().map(ObjectExt::downgrade).collect();
    let custom_ref = custom_pill.downgrade();
    for (band, adjustment) in adjustments.iter().enumerate() {
        let (bands, pill_refs, custom_ref) = (bands.clone(), pill_refs.clone(), custom_ref.clone());
        adjustment.connect_value_changed(move |adjustment| {
            let mut gains = bands.gains.get();
            gains[band] = adjustment.value();
            bands.gains.set(gains);
            if bands.syncing.get() {
                return;
            }
            let pills: Option<Vec<gtk::ToggleButton>> =
                pill_refs.iter().map(glib::WeakRef::upgrade).collect();
            if let (Some(pills), Some(custom)) = (pills, custom_ref.upgrade()) {
                bands.select_pill(&pills, &custom);
            }
            let pending = bands.clone();
            bands
                .debounce
                .arm(Duration::from_millis(150), move || pending.commit());
        });
    }

    for (pill, preset) in preset_pills.iter().zip(presets()) {
        let (bands, adjustments) = (bands.clone(), adjustments.clone());
        pill.connect_toggled(move |pill| {
            if !pill.is_active() || bands.syncing.get() {
                return;
            }
            bands.debounce.cancel();
            bands.show(&adjustments[..], preset.gains);
            bands.commit();
        });
    }
    custom_pill.connect_toggled(move |pill| {
        if !pill.is_active() || bands.syncing.get() {
            return;
        }
        if let Some(gains) = bands.custom.get() {
            bands.debounce.cancel();
            bands.show(&adjustments[..], gains);
            bands.commit();
        }
    });

    main_box
}

const PILLS_CSS: &str = "
.eq-preset { border-radius: 9999px; padding: 0 12px; min-height: 32px; }
.eq-preset:checked { background-color: var(--accent-bg-color); color: var(--accent-fg-color); }
";

/// A preset's pill: its name, after a check while it is the one chosen.
fn preset_pill(name: &str) -> gtk::ToggleButton {
    let check = gtk::Image::from_icon_name("object-select-symbolic");
    let content = gtk::Box::builder().spacing(4).build();
    content.append(&check);
    content.append(&gtk::Label::new(Some(name)));
    let pill = gtk::ToggleButton::builder()
        .child(&content)
        .css_classes(["eq-preset"])
        .accessible_role(gtk::AccessibleRole::Radio)
        .build();
    pill.update_property(&[gtk::accessible::Property::Label(name)]);
    pill.bind_property("active", &check, "visible")
        .sync_create()
        .build();
    pill
}

/// The band gains of one equalizer, and where they go when they change.
struct Bands {
    changed: Box<dyn Fn([f64; 10])>,
    gains: Cell<[f64; 10]>,
    /// The last curve set by hand, which "Custom" brings back.
    custom: Cell<Option<[f64; 10]>>,
    /// Set while the code, not the person, moves the bands or the pills.
    syncing: Cell<bool>,
    debounce: big_gtk_kit::timer::OnceTimer,
}

impl Bands {
    /// Choose the pill of the preset the gains match, else "Custom", which
    /// shows only once there is a curve set by hand.
    fn select_pill(&self, presets: &[gtk::ToggleButton], custom: &gtk::ToggleButton) {
        let gains = self.gains.get();
        self.syncing.set(true);
        if let Some(preset) = preset_matching_gains(&gains) {
            presets[preset].set_active(true);
        } else {
            self.custom.set(Some(gains));
            custom.set_active(true);
        }
        custom.set_visible(self.custom.get().is_some());
        self.syncing.set(false);
    }

    /// Move the sliders to `values` without each one saving on its own.
    fn show(&self, adjustments: &[gtk::Adjustment], values: [f64; 10]) {
        self.syncing.set(true);
        self.gains.set(values);
        for (adjustment, value) in adjustments.iter().zip(values) {
            adjustment.set_value(value);
        }
        self.syncing.set(false);
    }

    fn commit(&self) {
        (self.changed)(self.gains.get());
    }
}

/// Store the "Normal" preset, the equalizer's Reset and the video player's
/// "Back to Normal" alike. Applying it to the player is the caller's.
pub fn store_normal_equalizer(settings: &crate::settings::Settings) {
    let normal = &presets()[0];
    let _ = settings.put_string(keys::EQ_PRESET, normal.id);
    let _ = settings.put_string(keys::EQ_BANDS, &bands_text(&normal.gains));
}

/// `EQ_BANDS` text: one gain a band, one decimal, `;` between them.
#[must_use]
pub fn bands_text(gains: &[f64; 10]) -> String {
    gains
        .iter()
        .map(|gain| format!("{gain:.1}"))
        .collect::<Vec<_>>()
        .join(";")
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
