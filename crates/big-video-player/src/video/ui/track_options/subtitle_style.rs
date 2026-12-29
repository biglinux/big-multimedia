//! How subtitle text looks: kept in the `sub-*` settings, applied to mpv,
//! and offered as a few named styles.

use big_media_data::i18n::gettext_noop;
use big_media_data::settings::{Settings, keys};
use big_media_runtime::player::mpv_backend::MpvBackend;

/// Font size mpv calls 100%: the setting's own default.
pub(super) const NORMAL_SIZE: i32 = 36;
/// mpv's scaled pixels from the bottom of the video, the setting's default.
pub(super) const NORMAL_MARGIN: i32 = 22;

/// What sits behind the letters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Backdrop {
    /// A line around each letter, and a shadow under it.
    Outline,
    /// One box behind all lines, colored by the shadow color, as wide as
    /// the shadow distance around the text.
    Box,
}

impl Backdrop {
    fn mpv_name(self) -> &'static str {
        match self {
            Self::Outline => "outline-and-shadow",
            Self::Box => "background-box",
        }
    }

    /// mpv's `opaque-box` draws a box too, so it reads as one.
    fn from_mpv_name(name: &str) -> Self {
        match name {
            "background-box" | "opaque-box" => Self::Box,
            _ => Self::Outline,
        }
    }
}

/// The look the style gallery sets as a whole; font, size and position stay
/// the person's own.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Look {
    pub bold: bool,
    /// Colors in mpv's `#AARRGGBB` form.
    pub color: String,
    pub backdrop: Backdrop,
    pub outline_size: f64,
    pub outline_color: String,
    pub shadow_offset: f64,
    pub shadow_color: String,
}

/// The stored subtitle style.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SubtitleStyle {
    /// Empty for mpv's default font.
    pub font: String,
    /// mpv's scaled pixels, [`NORMAL_SIZE`] at 100%.
    pub size: i32,
    pub look: Look,
}

/// A named look in the gallery.
pub(super) struct NamedLook {
    /// Translation msgid.
    pub name: &'static str,
    pub look: Look,
}

pub(super) fn named_looks() -> [NamedLook; 5] {
    let outline = |color: &str, outline_size: f64, shadow_offset: f64| Look {
        bold: false,
        color: color.to_owned(),
        backdrop: Backdrop::Outline,
        outline_size,
        outline_color: "#FF000000".to_owned(),
        shadow_offset,
        shadow_color: "#C0000000".to_owned(),
    };
    let boxed = |bold: bool, color: &str, box_color: &str| Look {
        bold,
        color: color.to_owned(),
        backdrop: Backdrop::Box,
        outline_size: 0.0,
        outline_color: "#FF000000".to_owned(),
        shadow_offset: 4.0,
        shadow_color: box_color.to_owned(),
    };
    [
        NamedLook {
            name: gettext_noop("Classic"),
            look: Look {
                shadow_color: "#80000000".to_owned(),
                ..outline("#FFFFFFFF", 2.5, 0.0)
            },
        },
        NamedLook {
            name: gettext_noop("Yellow"),
            look: outline("#FFFFE14D", 2.5, 0.0),
        },
        NamedLook {
            name: gettext_noop("Dark Background"),
            look: boxed(false, "#FFFFFFFF", "#C0000000"),
        },
        NamedLook {
            name: gettext_noop("With Shadow"),
            look: outline("#FFFFFFFF", 1.0, 2.5),
        },
        NamedLook {
            name: gettext_noop("High Contrast"),
            look: boxed(true, "#FFFFE14D", "#FF000000"),
        },
    ]
}

/// The gallery entry `look` is, if any.
pub(super) fn matching_look(look: &Look) -> Option<usize> {
    named_looks()
        .iter()
        .position(|named| same_look(&named.look, look))
}

fn same_look(a: &Look, b: &Look) -> bool {
    let near = |x: f64, y: f64| (x - y).abs() < 0.05;
    let same_box_or_outline = match a.backdrop {
        // The outline color and size do not show behind a box.
        Backdrop::Box => true,
        Backdrop::Outline => {
            near(a.outline_size, b.outline_size)
                && a.outline_color.eq_ignore_ascii_case(&b.outline_color)
        }
    };
    a.bold == b.bold
        && a.backdrop == b.backdrop
        && a.color.eq_ignore_ascii_case(&b.color)
        && near(a.shadow_offset, b.shadow_offset)
        && a.shadow_color.eq_ignore_ascii_case(&b.shadow_color)
        && same_box_or_outline
}

impl SubtitleStyle {
    pub(super) fn load(settings: &Settings) -> Self {
        Self {
            font: settings.get_string(keys::SUB_FONT),
            size: settings.get_int(keys::SUBTITLE_FONT_SIZE),
            look: Look {
                bold: settings.get_bool(keys::SUB_BOLD),
                color: settings.get_string(keys::SUB_COLOR),
                backdrop: Backdrop::from_mpv_name(&settings.get_string(keys::SUB_BORDER_STYLE)),
                outline_size: settings.get_double(keys::SUB_BORDER_SIZE),
                outline_color: settings.get_string(keys::SUB_BORDER_COLOR),
                shadow_offset: settings.get_double(keys::SUB_SHADOW_OFFSET),
                shadow_color: settings.get_string(keys::SUB_SHADOW_COLOR),
            },
        }
    }

    pub(super) fn store(&self, settings: &Settings) {
        let look = &self.look;
        let _ = settings.put_string(keys::SUB_FONT, &self.font);
        let _ = settings.put_int(keys::SUBTITLE_FONT_SIZE, self.size);
        let _ = settings.put_bool(keys::SUB_BOLD, look.bold);
        let _ = settings.put_string(keys::SUB_COLOR, &look.color);
        let _ = settings.put_string(keys::SUB_BORDER_STYLE, look.backdrop.mpv_name());
        let _ = settings.put_double(keys::SUB_BORDER_SIZE, look.outline_size);
        let _ = settings.put_string(keys::SUB_BORDER_COLOR, &look.outline_color);
        let _ = settings.put_double(keys::SUB_SHADOW_OFFSET, look.shadow_offset);
        let _ = settings.put_string(keys::SUB_SHADOW_COLOR, &look.shadow_color);
    }

    pub(super) fn apply(&self, mpv: &MpvBackend) {
        let look = &self.look;
        mpv.set_sub_font(&self.font);
        mpv.set_sub_font_size(i64::from(self.size));
        mpv.set_sub_bold(look.bold);
        mpv.set_sub_color(&look.color);
        mpv.set_sub_border_style(look.backdrop.mpv_name());
        mpv.set_sub_border_size(look.outline_size);
        mpv.set_sub_border_color(&look.outline_color);
        mpv.set_sub_shadow_offset(look.shadow_offset);
        mpv.set_sub_shadow_color(&look.shadow_color);
    }
}

/// Hand the stored style to a freshly started player.
pub(crate) fn apply_saved(mpv: &MpvBackend, settings: &Settings) {
    SubtitleStyle::load(settings).apply(mpv);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_default_is_classic() {
        let settings = Settings::memory_only();
        let style = SubtitleStyle::load(&settings);
        assert_eq!(matching_look(&style.look), Some(0));
        assert_eq!(style.size, NORMAL_SIZE);
        assert_eq!(settings.get_int(keys::SUB_MARGIN_Y), NORMAL_MARGIN);
    }

    #[test]
    fn style_survives_store_and_load() {
        let settings = Settings::memory_only();
        let mut style = SubtitleStyle::load(&settings);
        style.font = "Noto Serif".to_owned();
        style.size = 47;
        style.look = named_looks()[4].look.clone();
        style.store(&settings);
        assert_eq!(SubtitleStyle::load(&settings), style);
    }

    #[test]
    fn every_named_look_matches_itself_only() {
        for (index, named) in named_looks().iter().enumerate() {
            assert_eq!(matching_look(&named.look), Some(index), "{}", named.name);
        }
    }

    #[test]
    fn changed_value_is_custom() {
        let mut look = named_looks()[0].look.clone();
        look.outline_size = 4.0;
        assert_eq!(matching_look(&look), None);
        let mut boxed = named_looks()[2].look.clone();
        // Hidden behind the box: still the same style.
        boxed.outline_color = "#FF1A3A6B".to_owned();
        assert_eq!(matching_look(&boxed), Some(2));
    }

    #[test]
    fn old_opaque_box_reads_as_box() {
        assert_eq!(Backdrop::from_mpv_name("opaque-box"), Backdrop::Box);
        assert_eq!(Backdrop::from_mpv_name(""), Backdrop::Outline);
    }
}
