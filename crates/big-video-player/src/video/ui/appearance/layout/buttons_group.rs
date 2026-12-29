// SPDX-License-Identifier: GPL-3.0-or-later
//! The Buttons group of the Appearance preferences: the bar's layout, the names
//! of its buttons, their size, and the shared
//! `big_media_widgets::input::zone_layout_editor::BigZoneLayoutEditor`.
//! The video player owns only the SPEC (its 14 controls + the
//! top/bottom bars) and the SETTINGS mapping; the editor widget is shared.
//!
//! The runtime applier (`video_controls_bar::zones`) reads
//! the same `ui-zone-*` / `ui-show-*` keys.

use std::rc::Rc;

use adw::prelude::*;

use big_media_widgets::input::zone_layout::{
    BarDecoration, BarSpec, FixedControl, ZoneControl, ZoneLayout, ZoneLayoutSpec, ZonePlacement,
    slot_key,
};
use big_media_widgets::input::zone_layout_editor::BigZoneLayoutEditor;
use big_player_ui::preference_rows::{add_combo_row, add_spin_int_row, add_switch_row};
use big_relm4_components::layout::preferences::BigPreferencesGroupSpec;

use crate::video::ui::video_controls_bar::named_buttons::BarNames;
use big_media_data::i18n::{gettext_noop, i18n, pi18n};
use big_media_data::settings::{Settings, keys};

use super::bar_layout::BarLayout;
use super::layout_page::notify;

/// One control the Buttons group places, and where it goes when no
/// `ui-zone-*` setting names it.
pub(crate) struct OsdControl {
    pub(crate) id: &'static str,
    /// Its name in the editor, as a msgid.
    pub(crate) label: &'static str,
    pub(crate) icon: &'static str,
    pub(crate) bar: &'static str,
    pub(crate) placement: ZonePlacement,
    pub(crate) show: keys::BoolKey,
}

/// The 14 video controls, in the order of the `ui-zone-*` defaults in
/// `big_media_data::settings::keys`.
pub(crate) const CONTROLS: &[OsdControl] = &[
    OsdControl {
        id: "pin",
        label: gettext_noop("Keep Above"),
        icon: "view-pin-symbolic",
        bar: "top",
        placement: ZonePlacement::Start,
        show: keys::UI_SHOW_PIN,
    },
    OsdControl {
        id: "open",
        label: gettext_noop("Open"),
        icon: "document-open-symbolic",
        bar: "top",
        placement: ZonePlacement::Start,
        show: keys::UI_SHOW_OPEN,
    },
    OsdControl {
        id: "playlist",
        label: gettext_noop("Videos"),
        icon: "view-list-symbolic",
        bar: "top",
        placement: ZonePlacement::Start,
        show: keys::UI_SHOW_PLAYLIST,
    },
    OsdControl {
        id: "menu",
        label: gettext_noop("Main Menu"),
        icon: "open-menu-symbolic",
        bar: "top",
        placement: ZonePlacement::End,
        show: keys::UI_SHOW_MENU,
    },
    OsdControl {
        id: "volume",
        label: gettext_noop("Volume"),
        icon: "audio-volume-high-symbolic",
        bar: "bottom",
        placement: ZonePlacement::Start,
        show: keys::UI_SHOW_VOLUME,
    },
    OsdControl {
        id: "audio-track",
        label: gettext_noop("Audio Track"),
        icon: "audio-x-generic-symbolic",
        bar: "bottom",
        placement: ZonePlacement::Start,
        show: keys::UI_SHOW_AUDIO_TRACK,
    },
    OsdControl {
        id: "voice",
        label: gettext_noop("Voice"),
        icon: "avatar-default-symbolic",
        bar: "bottom",
        placement: ZonePlacement::Start,
        show: keys::UI_SHOW_VOICE,
    },
    OsdControl {
        id: "speed",
        label: gettext_noop("Speed"),
        icon: "power-profile-performance-symbolic",
        bar: "bottom",
        placement: ZonePlacement::Start,
        show: keys::UI_SHOW_SPEED,
    },
    OsdControl {
        id: "prev",
        label: gettext_noop("Previous"),
        icon: "media-skip-backward-symbolic",
        bar: "bottom",
        placement: ZonePlacement::Center,
        show: keys::UI_SHOW_PREV,
    },
    OsdControl {
        id: "play",
        label: gettext_noop("Play / Pause"),
        icon: "media-playback-start-symbolic",
        bar: "bottom",
        placement: ZonePlacement::Center,
        show: keys::UI_SHOW_PLAY,
    },
    OsdControl {
        id: "next",
        label: gettext_noop("Next"),
        icon: "media-skip-forward-symbolic",
        bar: "bottom",
        placement: ZonePlacement::Center,
        show: keys::UI_SHOW_NEXT,
    },
    OsdControl {
        id: "tv",
        label: gettext_noop("Watch on TV"),
        icon: "tv-symbolic",
        bar: "bottom",
        placement: ZonePlacement::End,
        show: keys::UI_SHOW_TV,
    },
    OsdControl {
        id: "subtitle",
        label: gettext_noop("Subtitles"),
        icon: "media-view-subtitles-symbolic",
        bar: "bottom",
        placement: ZonePlacement::End,
        show: keys::UI_SHOW_SUBTITLE,
    },
    OsdControl {
        id: "fullscreen",
        label: gettext_noop("Fullscreen"),
        icon: "view-fullscreen-symbolic",
        bar: "bottom",
        placement: ZonePlacement::End,
        show: keys::UI_SHOW_FULLSCREEN,
    },
];

/// `(bar, placement, the `ui-zone-*` key)`: maps the editor's slots to the
/// settings keys the runtime controls bar reads.
pub(crate) const ZONE_KEYS: &[(&str, ZonePlacement, keys::StringKey)] = &[
    ("top", ZonePlacement::Start, keys::UI_ZONE_TOP_LEFT),
    ("top", ZonePlacement::End, keys::UI_ZONE_TOP_RIGHT),
    ("bottom", ZonePlacement::Start, keys::UI_ZONE_BOTTOM_LEFT),
    ("bottom", ZonePlacement::Center, keys::UI_ZONE_BOTTOM_CENTER),
    ("bottom", ZonePlacement::End, keys::UI_ZONE_BOTTOM_RIGHT),
];

/// Build the editor spec: the 14 controls + a top bar drawn as the window
/// header (its zones around the title, window controls at the end) and a
/// bottom bar (transport, with a seek slider above it).
fn build_spec() -> ZoneLayoutSpec {
    let controls = CONTROLS
        .iter()
        .map(|control| {
            ZoneControl::new(
                control.id,
                i18n(control.label),
                control.icon,
                slot_key(control.bar, control.placement),
            )
        })
        .collect();
    let bars = vec![
        BarSpec::new("top", vec![ZonePlacement::Start, ZonePlacement::End])
            .with_label(i18n("Top Bar"))
            .with_decoration(BarDecoration {
                title: Some(i18n("Video Title")),
                seek_slider: false,
                window_controls: true,
                fixed: Vec::new(),
            }),
        BarSpec::new("bottom", ZonePlacement::ALL.to_vec())
            .with_label(i18n("Bottom Bar"))
            .with_decoration(BarDecoration {
                title: None,
                seek_slider: true,
                window_controls: false,
                // The controls bar leads its end zone with the Cut button.
                fixed: vec![FixedControl {
                    placement: ZonePlacement::End,
                    label: i18n("Cut Video"),
                    icon: "edit-cut-symbolic".to_owned(),
                }],
            }),
    ];
    ZoneLayoutSpec::new(controls, bars)
}

/// Read the current layout from settings (typed `get_string`/`get_bool`).
fn read_layout(settings: &Settings, spec: &ZoneLayoutSpec) -> ZoneLayout {
    let mut layout = ZoneLayout::from_csv_zones(spec, |bar, placement| {
        ZONE_KEYS
            .iter()
            .find(|(b, p, _)| *b == bar && *p == placement)
            .map_or_else(String::new, |(_, _, key)| settings.get_string(*key))
    });
    for control in CONTROLS {
        layout.set_visible(control.id, settings.get_bool(control.show));
    }
    layout
}

/// Persist a layout change to settings (`ui-zone-*` CSV + `ui-show-*` flags).
fn write_layout(settings: &Settings, layout: &ZoneLayout) {
    for (bar, placement, key) in ZONE_KEYS {
        let _ = settings.put_string(*key, &layout.zone_csv(bar, *placement));
    }
    for control in CONTROLS {
        let _ = settings.put_bool(control.show, layout.is_visible(control.id));
    }
}

/// Everything about the buttons of both bars, in one group.
pub(super) fn build_buttons_group(
    settings: &Settings,
    on_changed: &Rc<dyn Fn()>,
) -> adw::PreferencesGroup {
    let group = BigPreferencesGroupSpec::new(i18n("Buttons")).build();
    let layout = add_combo_row(
        &group,
        &i18n("Button Layout"),
        &i18n("Classic puts the buttons at the ends of the bar, as in earlier versions"),
        &[
            &pi18n("button layout", "Modern"),
            &pi18n("button layout", "Classic"),
        ],
        BarLayout::VALUES,
        keys::UI_BAR_LAYOUT,
        settings,
        |_| {},
    );
    let names = add_combo_row(
        &group,
        &i18n("Button Names"),
        &i18n("Where the window is too narrow for every name, only the icons show"),
        &[
            &i18n("Under the Icon"),
            &i18n("Beside the Icon"),
            &i18n("Only Volume, Speed and Voice"),
            &i18n("Icons Only"),
        ],
        BarNames::VALUES,
        keys::UI_BAR_NAMES,
        settings,
        {
            let on_changed = on_changed.clone();
            move |_| on_changed()
        },
    );
    let (arrange, show_places) = build_arrange_row(settings, on_changed);
    group.add(&arrange);
    add_size_rows(&group, settings, on_changed);

    let settings = settings.clone();
    let on_changed = on_changed.clone();
    let names = names.downgrade();
    // After the row's own handler, which saves the choice.
    layout.connect_selected_notify(move |_| {
        BarLayout::of(&settings).replace_other(&settings);
        let chosen = settings.get_string(keys::UI_BAR_NAMES);
        let at = BarNames::VALUES.iter().position(|value| *value == chosen);
        if let (Some(names), Some(at)) = (names.upgrade(), at.and_then(|at| u32::try_from(at).ok()))
        {
            names.set_selected(at);
        }
        show_places();
        on_changed();
    });
    group
}

/// The row that opens on the drawing of both bars, and what redraws it from the
/// settings.
fn build_arrange_row(
    settings: &Settings,
    on_changed: &Rc<dyn Fn()>,
) -> (adw::ExpanderRow, Rc<dyn Fn()>) {
    let row = adw::ExpanderRow::builder()
        .title(i18n("Arrange Buttons"))
        .subtitle(i18n("Move, hide or show each button"))
        .build();
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    content.append(
        &gtk::Label::builder()
            .label(i18n(
                "Drag buttons between zones, or move the focused one with Alt+Left and Alt+Right. Click a button to show or hide it.",
            ))
            .css_classes(["dimmed"])
            .wrap(true)
            .xalign(0.0)
            .build(),
    );
    let drawing = adw::Bin::new();
    content.append(&drawing);
    let restore = gtk::Button::builder()
        .label(i18n("Restore Places"))
        .halign(gtk::Align::Start)
        .build();
    content.append(&restore);
    row.add_row(
        &gtk::ListBoxRow::builder()
            .activatable(false)
            .focusable(false)
            .child(&content)
            .build(),
    );

    let show_places: Rc<dyn Fn()> = Rc::new({
        let settings = settings.clone();
        let on_changed = on_changed.clone();
        let drawing = drawing.downgrade();
        let restore = restore.downgrade();
        move || {
            let (Some(drawing), Some(button)) = (drawing.upgrade(), restore.upgrade()) else {
                return;
            };
            let spec = build_spec();
            let editor = BigZoneLayoutEditor::new(&spec, &read_layout(&settings, &spec));
            editor.connect_changed({
                let settings = settings.clone();
                let on_changed = on_changed.clone();
                let restore = restore.clone();
                move |layout| {
                    write_layout(&settings, layout);
                    if let Some(button) = restore.upgrade() {
                        button.set_sensitive(!BarLayout::of(&settings).is_untouched(&settings));
                    }
                    on_changed();
                }
            });
            // The editor's gestures keep its state alive.
            drawing.set_child(Some(editor.root()));
            button.set_sensitive(!BarLayout::of(&settings).is_untouched(&settings));
        }
    });
    show_places();
    restore.connect_clicked({
        let settings = settings.clone();
        let on_changed = on_changed.clone();
        let show_places = show_places.clone();
        move |_| {
            BarLayout::of(&settings).restore(&settings);
            show_places();
            on_changed();
        }
    });
    (row, show_places)
}

fn add_size_rows(group: &adw::PreferencesGroup, settings: &Settings, on_changed: &Rc<dyn Fn()>) {
    let custom_size = add_switch_row(
        group,
        &i18n("Custom Button Size"),
        "",
        keys::UI_BUTTON_CUSTOM,
        settings,
        notify(on_changed),
    );
    let button_size_row = add_spin_int_row(
        group,
        &i18n("Button Size"),
        "",
        keys::UI_BUTTON_SIZE,
        24.0,
        64.0,
        2.0,
        settings,
        notify(on_changed),
    );
    let button_radius_row = add_spin_int_row(
        group,
        &i18n("Button Border Radius"),
        "",
        keys::UI_BUTTON_RADIUS,
        0.0,
        32.0,
        1.0,
        settings,
        notify(on_changed),
    );
    // The size rows apply only to a custom size.
    for row in [&button_size_row, &button_radius_row] {
        custom_size
            .bind_property("active", row, "visible")
            .sync_create()
            .build();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_places_match_the_zone_defaults() {
        let settings = Settings::memory_only();
        for (bar, placement, key) in ZONE_KEYS {
            let expected: Vec<&str> = CONTROLS
                .iter()
                .filter(|control| control.bar == *bar && control.placement == *placement)
                .map(|control| control.id)
                .collect();
            let saved = settings.get_string(*key);
            assert_eq!(saved.split(',').collect::<Vec<_>>(), expected, "{}", key.0);
        }
    }
}
