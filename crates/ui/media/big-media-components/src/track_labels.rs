// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! How a media track is named in a menu.
//!
//! Pure: no I/O and no translation. Callers pass the language already named
//! in the person's language and the words of [`TrackLabelText`](crate::track_labels::TrackLabelText).

/// Translated words [`name_tracks`] uses.
#[derive(Debug, Clone, Copy)]
pub struct TrackLabelText<'a> {
    /// Generic word for a track that says nothing of itself, typically `"Track"`.
    pub track: &'a str,
    /// Word for a track loaded from a file of its own, typically `"Imported"`.
    pub imported: &'a str,
}

/// What [`name_tracks`] reads of one track.
#[derive(Debug, Clone, Copy)]
pub struct TrackFacts<'a> {
    /// mpv's track id.
    pub id: i64,
    /// The title the file gives the track, often empty.
    pub title: &'a str,
    /// The language's name, `None` when the track has none or an unknown tag.
    pub language: Option<&'a str>,
    /// mpv's codec name, such as `ac3` or `subrip`.
    pub codec: &'a str,
    /// Loaded from a file of its own.
    pub imported: bool,
}

/// Each track's name and a short detail beside it, e.g. `("English, Commentary",
/// "AC-3")`: the language and title first, then "Imported" for a track loaded
/// from its own file, or its format where another track has the same name,
/// since only then does the format tell them apart.
///
/// With neither language nor title the name is `"<track> <id>"`, and two
/// tracks that would still read alike get `"<track> <id>"` in their detail.
#[must_use]
pub fn name_tracks(tracks: &[TrackFacts<'_>], text: TrackLabelText<'_>) -> Vec<(String, String)> {
    let names: Vec<String> = tracks.iter().map(|track| track_name(track, text)).collect();
    let labels: Vec<(String, String)> = tracks
        .iter()
        .zip(&names)
        .map(|(track, name)| {
            let detail = if track.imported {
                text.imported.to_owned()
            } else if names.iter().filter(|other| *other == name).count() > 1 {
                codec_name(track.codec)
            } else {
                String::new()
            };
            (name.clone(), detail)
        })
        .collect();
    tracks
        .iter()
        .zip(&labels)
        .map(|(track, label)| {
            if labels.iter().filter(|other| *other == label).count() < 2 {
                return label.clone();
            }
            let number = format!("{} {}", text.track, track.id);
            let detail = if label.1.is_empty() {
                number
            } else {
                format!("{}, {number}", label.1)
            };
            (label.0.clone(), detail)
        })
        .collect()
}

fn track_name(track: &TrackFacts<'_>, text: TrackLabelText<'_>) -> String {
    let title = track.title.trim();
    match (track.language, title.is_empty()) {
        (Some(language), false) if !title.eq_ignore_ascii_case(language) => {
            format!("{language}, {title}")
        }
        (Some(language), _) => language.to_owned(),
        (None, false) => title.to_owned(),
        (None, true) => format!("{} {}", text.track, track.id),
    }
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

    fn facts<'a>(
        title: &'a str,
        language: Option<&'a str>,
        codec: &'a str,
        imported: bool,
    ) -> TrackFacts<'a> {
        TrackFacts {
            id: 3,
            title,
            language,
            codec,
            imported,
        }
    }

    fn labels(tracks: &[TrackFacts<'_>]) -> Vec<(String, String)> {
        name_tracks(tracks, text())
    }

    fn label(name: &str, detail: &str) -> (String, String) {
        (name.to_owned(), detail.to_owned())
    }

    #[test]
    fn language_then_title() {
        assert_eq!(
            labels(&[
                facts("Commentary", Some("English"), "ac3", false),
                facts("english", Some("English"), "subrip", false),
                facts("", Some("Portuguese (BR)"), "aac", true),
                facts("Signs", None, "ass", false),
                facts("  ", None, "", false),
            ]),
            [
                label("English, Commentary", ""),
                label("English", ""),
                label("Portuguese (BR)", "Imported"),
                label("Signs", ""),
                label("Track 3", ""),
            ]
        );
    }

    #[test]
    fn format_tells_same_names_apart() {
        assert_eq!(
            labels(&[
                facts("", Some("English"), "ac3", false),
                facts("", Some("English"), "aac", false),
                facts("", Some("English"), "opus", true),
                facts("", Some("French"), "eac3", false),
            ]),
            [
                label("English", "AC-3"),
                label("English", "AAC"),
                label("English", "Imported"),
                label("French", ""),
            ]
        );
    }

    #[test]
    fn number_tells_identical_tracks_apart() {
        let mut forced = facts("", Some("English"), "hdmv_pgs_subtitle", false);
        forced.id = 4;
        let mut second_import = facts("", Some("English"), "subrip", true);
        second_import.id = 7;
        assert_eq!(
            labels(&[
                facts("", Some("English"), "hdmv_pgs_subtitle", false),
                forced,
                facts("", Some("English"), "subrip", true),
                second_import,
            ]),
            [
                label("English", "PGS, Track 3"),
                label("English", "PGS, Track 4"),
                label("English", "Imported, Track 3"),
                label("English", "Imported, Track 7"),
            ]
        );
    }
}
