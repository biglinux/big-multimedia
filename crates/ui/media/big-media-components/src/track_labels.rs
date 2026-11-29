// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! How a media track is named in a menu.
//!
//! Pure: no I/O and no translation. Callers pass the language already named
//! in the person's language and the words of [`TrackLabelText`].

/// Translated words [`track_label`] uses.
#[derive(Debug, Clone, Copy)]
pub struct TrackLabelText<'a> {
    /// Generic word for a track that says nothing of itself, typically `"Track"`.
    pub track: &'a str,
    /// Word for a track loaded from a file of its own, typically `"Imported"`.
    pub imported: &'a str,
}

/// A track's name and a short detail beside it, e.g. `("English, Commentary",
/// "AC-3")`: the language and title first, then whether it was imported or
/// its format, which tells two tracks in one language apart.
///
/// `language` is the language's name, `None` when the track has none or an
/// unknown tag. With neither language nor title the name is `"<track> <id>"`.
#[must_use]
pub fn track_label(
    id: i64,
    title: &str,
    language: Option<&str>,
    codec: &str,
    imported: bool,
    text: TrackLabelText<'_>,
) -> (String, String) {
    let title = title.trim();
    let name = match (language, title.is_empty()) {
        (Some(language), false) if !title.eq_ignore_ascii_case(language) => {
            format!("{language}, {title}")
        }
        (Some(language), _) => language.to_owned(),
        (None, false) => title.to_owned(),
        (None, true) => format!("{} {id}", text.track),
    };
    let detail = if imported {
        text.imported.to_owned()
    } else {
        codec_name(codec)
    };
    (name, detail)
}

/// The format as people know it: "AC-3" for mpv's `ac3`, "SRT" for `subrip`.
fn codec_name(codec: &str) -> String {
    match codec {
        "subrip" => "SRT",
        "ass" | "ssa" => "ASS",
        "webvtt" => "WebVTT",
        "mov_text" => "MP4",
        "hdmv_pgs_subtitle" => "PGS",
        "dvd_subtitle" | "dvdsub" => "DVD",
        "dvb_subtitle" => "DVB",
        "ac3" => "AC-3",
        "eac3" => "E-AC-3",
        "truehd" => "TrueHD",
        "dts" => "DTS",
        "opus" => "Opus",
        "vorbis" => "Vorbis",
        other => return other.to_ascii_uppercase(),
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text() -> TrackLabelText<'static> {
        TrackLabelText {
            track: "Track",
            imported: "Imported",
        }
    }

    #[test]
    fn language_then_title() {
        let label = |title, language, codec, imported| {
            track_label(3, title, language, codec, imported, text())
        };
        assert_eq!(
            label("Commentary", Some("English"), "ac3", false),
            ("English, Commentary".to_owned(), "AC-3".to_owned())
        );
        assert_eq!(
            label("english", Some("English"), "subrip", false),
            ("English".to_owned(), "SRT".to_owned())
        );
        assert_eq!(
            label("", Some("Portuguese (BR)"), "aac", true),
            ("Portuguese (BR)".to_owned(), "Imported".to_owned())
        );
        assert_eq!(
            label("Signs", None, "ass", false),
            ("Signs".to_owned(), "ASS".to_owned())
        );
        assert_eq!(
            label("  ", None, "", false),
            ("Track 3".to_owned(), String::new())
        );
    }
}
