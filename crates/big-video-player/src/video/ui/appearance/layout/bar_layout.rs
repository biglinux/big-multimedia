//! The two layouts of the bar: how it draws its buttons, where each one stands
//! and what goes with choosing one.

use big_media_data::settings::{Settings, keys};

use super::{CONTROLS, ZONE_KEYS};

/// How the bottom bar draws its buttons (`ui-bar-layout`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BarLayout {
    /// On discs, together around a larger play button.
    Modern,
    /// Plain icons, the side zones at the bar's ends.
    Classic,
}

/// Where the classic layout puts what the modern one, which the `ui-zone-*`
/// defaults hold, has elsewhere.
const CLASSIC_ZONES: [(keys::StringKey, &str); 2] = [
    (keys::UI_ZONE_BOTTOM_LEFT, "volume,speed,voice"),
    (
        keys::UI_ZONE_BOTTOM_RIGHT,
        "subtitle,audio-track,tv,fullscreen",
    ),
];

impl BarLayout {
    /// The values of `ui-bar-layout`, in the order Preferences lists them.
    pub(crate) const VALUES: &[&str] = &["modern", "classic"];

    pub(crate) fn of(settings: &Settings) -> Self {
        if settings.get_string(keys::UI_BAR_LAYOUT) == "classic" {
            Self::Classic
        } else {
            Self::Modern
        }
    }

    fn other(self) -> Self {
        match self {
            Self::Modern => Self::Classic,
            Self::Classic => Self::Modern,
        }
    }

    fn zone(self, key: keys::StringKey) -> &'static str {
        CLASSIC_ZONES
            .iter()
            .find(|(zone, _)| self == Self::Classic && zone.0 == key.0)
            .map_or_else(|| Settings::default_string(key.0), |(_, ids)| *ids)
    }

    fn names(self) -> &'static str {
        match self {
            Self::Modern => Settings::default_string(keys::UI_BAR_NAMES.0),
            Self::Classic => "levels",
        }
    }

    fn shows(self, key: keys::BoolKey) -> bool {
        key.0 != keys::UI_SHOW_PIN.0 || self == Self::Classic
    }

    fn has_own_places(self, settings: &Settings) -> bool {
        ZONE_KEYS
            .iter()
            .all(|(_, _, key)| settings.get_string(*key) == self.zone(*key))
    }

    fn put_places(self, settings: &Settings) {
        for (_, _, key) in ZONE_KEYS {
            let _ = settings.put_string(*key, self.zone(*key));
        }
    }

    /// After this layout was chosen, put its places and names where the other's
    /// were; what the person arranged stays.
    pub(super) fn replace_other(self, settings: &Settings) {
        let other = self.other();
        if other.has_own_places(settings) {
            self.put_places(settings);
        }
        if settings.get_string(keys::UI_BAR_NAMES) == other.names() {
            let _ = settings.put_string(keys::UI_BAR_NAMES, self.names());
        }
        if settings.get_bool(keys::UI_SHOW_PIN) == other.shows(keys::UI_SHOW_PIN) {
            let _ = settings.put_bool(keys::UI_SHOW_PIN, self.shows(keys::UI_SHOW_PIN));
        }
    }

    /// Every button shows and stands where this layout has it.
    pub(super) fn is_untouched(self, settings: &Settings) -> bool {
        self.has_own_places(settings)
            && CONTROLS
                .iter()
                .all(|control| settings.get_bool(control.show) == self.shows(control.show))
    }

    /// Undo every move and every hidden button.
    pub(super) fn restore(self, settings: &Settings) {
        self.put_places(settings);
        for control in CONTROLS {
            let _ = settings.put_bool(control.show, self.shows(control.show));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choose(layout: BarLayout, settings: &Settings) {
        let value = BarLayout::VALUES[usize::from(layout == BarLayout::Classic)];
        settings.put_string(keys::UI_BAR_LAYOUT, value);
        assert_eq!(BarLayout::of(settings), layout);
        layout.replace_other(settings);
    }

    /// The places are those of the versions before 2.2.0.
    #[test]
    fn layouts_swap_their_own_places() {
        let settings = Settings::memory_only();
        assert!(BarLayout::Modern.is_untouched(&settings));
        choose(BarLayout::Classic, &settings);
        for (key, ids) in [
            (keys::UI_ZONE_TOP_LEFT, "pin,open,playlist"),
            (keys::UI_ZONE_TOP_RIGHT, "menu"),
            (keys::UI_ZONE_BOTTOM_LEFT, "volume,speed,voice"),
            (keys::UI_ZONE_BOTTOM_CENTER, "prev,play,next"),
            (
                keys::UI_ZONE_BOTTOM_RIGHT,
                "subtitle,audio-track,tv,fullscreen",
            ),
            (keys::UI_BAR_NAMES, "levels"),
        ] {
            assert_eq!(settings.get_string(key), ids);
        }
        assert!(settings.get_bool(keys::UI_SHOW_PIN));
        assert!(BarLayout::Classic.is_untouched(&settings));
        choose(BarLayout::Modern, &settings);
        assert!(BarLayout::Modern.is_untouched(&settings));
        assert_eq!(settings.get_string(keys::UI_BAR_NAMES), "under");
    }

    #[test]
    fn moved_buttons_survive_change_of_layout() {
        let settings = Settings::memory_only();
        settings.put_string(keys::UI_ZONE_TOP_RIGHT, "menu,tv");
        settings.put_string(keys::UI_BAR_NAMES, "beside");
        settings.put_bool(keys::UI_SHOW_SPEED, false);
        choose(BarLayout::Classic, &settings);
        assert_eq!(settings.get_string(keys::UI_ZONE_TOP_RIGHT), "menu,tv");
        assert_eq!(settings.get_string(keys::UI_BAR_NAMES), "beside");
        assert!(!settings.get_bool(keys::UI_SHOW_SPEED));

        BarLayout::Classic.restore(&settings);
        assert!(BarLayout::Classic.is_untouched(&settings));
        assert!(settings.get_bool(keys::UI_SHOW_SPEED));
    }
}
