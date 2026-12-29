//! The buttons the Buttons preferences place over the video: which show, and in
//! which zone of the header or the bottom bar and in which order, from the
//! `ui-zone-*` / `ui-show-*` settings.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use big_media_data::settings::Settings;
use big_media_widgets::input::zone_layout::{ZoneLayout, ZonePlacement, slot_key};
use big_media_widgets::layout::zone_applier::apply_zone_layout;

use crate::video::ui::appearance::layout::{BarLayout, CONTROLS, ZONE_KEYS};
use crate::video::ui::video_controls_bar::named_buttons::{BarNames, ButtonFace, NamePlace};
use crate::video::ui::video_controls_bar::{BarButtons, BarRows, CUT};

/// What the header names beside the icon: neither the glyphs alone nor the
/// platform say what these do.
const NAMED_IN_HEADER: &[&str] = &["pin", "open", "playlist"];

/// The zones of both bars and the buttons placed in them. The window
/// controls, the title and the status pills stay outside the zones.
#[derive(Clone)]
pub(super) struct OsdButtons {
    pub(super) header_start: gtk::Box,
    pub(super) header_end: gtk::Box,
    bottom_zones: [gtk::Box; 3],
    rows: BarRows,
    controls: HashMap<String, gtk::Widget>,
    /// Whether the window was asked to stay above the others, which the pin
    /// shows, and undoes, whatever the layout says. `None` in a session that
    /// has no way to keep it there.
    pinned: Rc<Cell<Option<bool>>>,
    /// A file is open. Without one the controls that act on it are hidden,
    /// whatever the layout says: on the welcome screen they did nothing.
    has_media: Rc<Cell<bool>>,
}

impl OsdButtons {
    pub(super) fn new(
        pin: &impl IsA<gtk::Widget>,
        open: &impl IsA<gtk::Widget>,
        videos: &impl IsA<gtk::Widget>,
        menu: &impl IsA<gtk::Widget>,
        bottom: BarButtons,
    ) -> Self {
        // The header bar's own spacing, so a zone reads as its siblings do.
        let zone = || gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let controls = [
            ("pin", pin.as_ref().clone()),
            ("open", open.as_ref().clone()),
            ("playlist", videos.as_ref().clone()),
            ("menu", menu.as_ref().clone()),
        ]
        .into_iter()
        .chain(bottom.controls)
        .map(|(id, widget)| (id.to_owned(), widget))
        .collect();
        Self {
            header_start: zone(),
            header_end: zone(),
            bottom_zones: bottom.zones,
            rows: bottom.rows,
            controls,
            pinned: Rc::default(),
            has_media: Rc::default(),
        }
    }

    /// The main menu button, which opens the settings panel.
    pub(super) fn menu(&self) -> Option<&gtk::Widget> {
        self.controls.get("menu")
    }

    /// The button `id`, while the settings and the open file have it shown.
    pub(super) fn shown(&self, id: &str) -> Option<&gtk::Widget> {
        self.controls
            .get(id)
            .filter(|button| button.is_visible() && button.parent().is_some())
    }

    /// Place and show the buttons as the settings say; a hidden button's
    /// action and accelerator stay.
    pub(super) fn apply_settings(&self, settings: &Settings) {
        let [start, center, end] = &self.bottom_zones;
        let zones = [&self.header_start, &self.header_end, start, center, end];
        let keys: Vec<String> = ZONE_KEYS
            .iter()
            .map(|(bar, placement, _)| slot_key(bar, *placement))
            .collect();
        let slots: Vec<(&str, &gtk::Box)> = keys.iter().map(String::as_str).zip(zones).collect();

        let defaults: Vec<(&str, String)> = CONTROLS
            .iter()
            .map(|control| (control.id, slot_key(control.bar, control.placement)))
            .collect();
        let fallback: Vec<(&str, &str)> = defaults
            .iter()
            .map(|(id, slot)| (*id, slot.as_str()))
            .collect();

        apply_zone_layout(
            &read_zones(settings),
            &self.controls,
            &slots,
            &fallback,
            &self.visibility(settings),
        );

        self.rows.set_layout(BarLayout::of(settings));
        self.write_names(BarNames::of(settings));
    }

    /// Put each button's name where `names` says, for the bar it stands in.
    fn write_names(&self, names: BarNames) {
        let is_named = |id: &str| match names {
            BarNames::Under | BarNames::Beside => NAMED_IN_HEADER.contains(&id),
            BarNames::Levels | BarNames::Nowhere => false,
        };
        let header = [&self.header_start, &self.header_end].map(|zone| (zone, true));
        let bottom = self.bottom_zones.each_ref().map(|zone| (zone, false));
        for (zone, in_header) in header.into_iter().chain(bottom) {
            if !in_header && names == BarNames::Beside {
                zone.add_css_class("names-beside");
            } else {
                zone.remove_css_class("names-beside");
            }
            // In the bottom bar as tall as the row, so the icons and the names
            // each share a line.
            let align = if in_header {
                gtk::Align::Center
            } else {
                gtk::Align::Fill
            };
            for (id, control) in &self.controls {
                if control.parent().as_ref() != Some(zone.upcast_ref()) {
                    continue;
                }
                control.set_valign(align);
                let place = match (in_header, is_named(id)) {
                    (true, true) => NamePlace::Beside,
                    (true, false) => NamePlace::Nowhere,
                    (false, _) => names.place_of(id),
                };
                for face in big_gtk_kit::widget_tree::subtree(control)
                    .filter_map(|widget| widget.downcast::<ButtonFace>().ok())
                {
                    face.set_always_level(names == BarNames::Levels);
                    face.set_name_place(place);
                    face.set_valign(align);
                    if let Some(button) = face.parent() {
                        button.set_valign(align);
                        if in_header && place == NamePlace::Beside {
                            button.add_css_class("named");
                        } else {
                            button.remove_css_class("named");
                        }
                    }
                }
            }
        }
    }

    /// Which buttons show: the `ui-show-*` flags, for what acts on the open
    /// file one being open, and for some what this computer can do. The Cut
    /// button has no flag of its own.
    fn visibility(&self, settings: &Settings) -> HashMap<String, bool> {
        let media = self.has_media.get();
        let pinned = self.pinned.get();
        CONTROLS
            .iter()
            .map(|control| {
                let usable = match control.id {
                    "pin" => pinned.is_some(),
                    "voice" => big_media_runtime::audio_effects::has_noise_reduction_backend(),
                    // The start screen has its own.
                    "open" | "prev" | "play" | "next" | "subtitle" | "audio-track" | "tv" => media,
                    _ => true,
                };
                let shown = (settings.get_bool(control.show) && usable)
                    || (control.id == "pin" && pinned == Some(true));
                (control.id.to_owned(), shown)
            })
            .chain([(CUT.to_owned(), media)])
            .collect()
    }

    /// The session can keep the window above the others, and was asked to or not.
    pub(super) fn set_pinned(&self, pinned: bool, settings: &Settings) {
        self.pinned.set(Some(pinned));
        self.apply_settings(settings);
    }

    /// Show what acts on the open file only while one is. Volume, speed,
    /// voice and fullscreen stay, as they hold for the next file too.
    pub(super) fn set_has_media(&self, open: bool, settings: &Settings) {
        self.has_media.set(open);
        self.apply_settings(settings);
    }
}

/// The `ui-zone-*` lists, each into its slot, with the Cut button, which the
/// Buttons preferences show but do not move, leading the bottom bar's end. Unknown
/// and repeated ids are left to [`apply_zone_layout`], which places a button
/// once, in the first zone that names it.
fn read_zones(settings: &Settings) -> ZoneLayout {
    let mut layout = ZoneLayout::default();
    for (bar, placement, key) in ZONE_KEYS {
        let saved = settings.get_string(*key);
        let ids = saved.split(',').map(|id| id.trim().to_owned());
        let cut = (*bar == "bottom" && *placement == ZonePlacement::End).then(|| CUT.to_owned());
        let ids = cut.into_iter().chain(ids).collect();
        layout.slots.insert(slot_key(bar, *placement), ids);
    }
    layout
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::ui::video_controls_bar::named_buttons::ButtonRow;
    use big_media_data::settings::keys;

    /// Both bars with a plain button for each control.
    fn buttons() -> OsdButtons {
        let [pin, open, switch, menu] = [(); 4].map(|()| gtk::Button::new());
        let row = || gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let zones = [(); 3].map(|()| row());
        let bottom = BarButtons {
            rows: BarRows::new(
                &row(),
                &row(),
                &ButtonRow::new(zones.clone()),
                &gtk::Button::new(),
                &gtk::Label::new(None),
            ),
            zones,
            controls: [
                "volume",
                "voice",
                "speed",
                "prev",
                "play",
                "next",
                CUT,
                "subtitle",
                "audio-track",
                "tv",
                "fullscreen",
            ]
            .map(|id| {
                let button = gtk::Button::new();
                ButtonFace::put_on(&button, "tv-symbolic", id);
                (id, button.upcast())
            }),
        };
        OsdButtons::new(&pin, &open, &switch, &menu, bottom)
    }

    impl OsdButtons {
        /// The ids in `zone`, in order.
        fn placed(&self, zone: &gtk::Box) -> Vec<&str> {
            big_gtk_kit::widget_tree::children(zone)
                .map(|child| {
                    let control = self.controls.iter().find(|(_, widget)| **widget == child);
                    control.unwrap().0.as_str()
                })
                .collect()
        }

        fn shows(&self, id: &str) -> bool {
            self.controls[id].is_visible()
        }
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn buttons_follow_layout_across_bars() {
        gtk::init().unwrap();
        let buttons = buttons();
        let [bottom_start, bottom_center, bottom_end] = buttons.bottom_zones.clone();
        let settings = Settings::memory_only();

        let default_places = || {
            assert_eq!(
                buttons.placed(&buttons.header_start),
                ["pin", "open", "playlist"]
            );
            assert_eq!(buttons.placed(&buttons.header_end), ["menu"]);
            assert_eq!(
                buttons.placed(&bottom_start),
                ["volume", "audio-track", "voice", "speed"]
            );
            assert_eq!(buttons.placed(&bottom_center), ["prev", "play", "next"]);
            assert_eq!(
                buttons.placed(&bottom_end),
                [CUT, "tv", "subtitle", "fullscreen"]
            );
        };
        buttons.apply_settings(&settings);
        default_places();
        settings.set_boolean(keys::UI_SHOW_PIN.0, true);
        buttons.apply_settings(&settings);
        assert!(
            !buttons.shows("pin"),
            "hidden until the session can keep it above"
        );
        assert!(["play", "open", CUT].iter().all(|id| !buttons.shows(id)));
        assert!(buttons.shows("volume") && buttons.shows("menu"));

        // A repeat keeps its first place; a button named nowhere goes to its
        // default one.
        settings.set_string(keys::UI_ZONE_TOP_LEFT.0, "volume, pin,volume,ghost");
        settings.set_string(keys::UI_ZONE_TOP_RIGHT.0, "playlist,,pin");
        settings.set_string(keys::UI_ZONE_BOTTOM_LEFT.0, "speed,voice,volume");
        settings.set_string(keys::UI_ZONE_BOTTOM_RIGHT.0, "menu,tv,fullscreen");
        settings.set_boolean(keys::UI_SHOW_OPEN.0, false);
        buttons.set_pinned(false, &settings);
        buttons.set_has_media(true, &settings);
        assert_eq!(
            buttons.placed(&buttons.header_start),
            ["volume", "pin", "open"]
        );
        assert_eq!(buttons.placed(&buttons.header_end), ["playlist"]);
        assert_eq!(
            buttons.placed(&bottom_start),
            ["audio-track", "speed", "voice"]
        );
        assert_eq!(
            buttons.placed(&bottom_end),
            [CUT, "menu", "tv", "fullscreen", "subtitle"]
        );
        assert!(!buttons.shows("open"));
        let named = |id: &str| {
            let face = buttons.controls[id].first_child();
            face.and_downcast::<ButtonFace>().unwrap().name_place()
        };
        assert_eq!(named("volume"), NamePlace::Nowhere, "moved to the header");
        assert_eq!(named("tv"), NamePlace::Under);
        settings.set_string(keys::UI_BAR_NAMES.0, "beside");
        buttons.apply_settings(&settings);
        assert_eq!(named("tv"), NamePlace::Beside);
        assert!(buttons.shows("pin") && buttons.shows("play") && buttons.shows(CUT));
        settings.set_string(keys::UI_BAR_NAMES.0, "levels");
        buttons.apply_settings(&settings);
        assert_eq!(named("speed"), NamePlace::Beside);
        assert_eq!(named("tv"), NamePlace::Nowhere);

        settings.reset_to_defaults();
        buttons.apply_settings(&settings);
        default_places();
        assert!(!buttons.shows("pin"));
        buttons.set_pinned(true, &settings);
        assert!(buttons.shows("pin"), "shown while the window stays above");
        assert!(buttons.shows("open"));
    }
}
