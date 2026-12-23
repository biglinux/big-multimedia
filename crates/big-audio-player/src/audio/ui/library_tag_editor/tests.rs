// SPDX-License-Identifier: GPL-3.0-or-later

#[cfg(not(miri))]
use gtk::glib;

use crate::db::models::Track;
use crate::library::musicbrainz::MbMetadata;
use crate::library::tags::TagField;

#[cfg(not(miri))]
use super::TagEditorHandle;
use super::spec::{
    MusicBrainzFillPlan, changed_fields, musicbrainz_fill_plan, read_only_metadata_rows,
    should_apply_musicbrainz_result, should_offer_musicbrainz_lookup,
};

fn track_with_read_only_metadata() -> Track {
    let mut track =
        Track::new_external_path_with_title("/music/song.flac", Some("Song".to_string()));
    track.duration_secs = 125.0;
    track.bitrate = Some(192_000);
    track.sample_rate = Some(48_000);
    track.channels = Some(2);
    track.format = Some("FLAC".to_string());
    track.file_size = Some(1_536);
    track
}

#[test]
fn only_changed_fields_are_written() {
    let in_file = [
        "Song ",
        "Ana",
        "Mar",
        "",
        "Rock",
        "2004-05-01",
        "3/12",
        "1/2",
        "mine",
    ]
    .map(str::to_owned);
    let texts = [
        "Song ",
        " Bia ",
        "Mar",
        "",
        "",
        "2004-05-01",
        "3/12",
        "1/2",
        "mine",
    ];
    assert_eq!(
        changed_fields(&in_file, texts),
        [
            (TagField::Artist, "Bia".to_owned()),
            (TagField::Genre, String::new()),
        ]
    );
}

#[test]
fn lookup_needs_artist_and_empty_field() {
    assert!(should_offer_musicbrainz_lookup(true, false, true, true));
    assert!(should_offer_musicbrainz_lookup(true, true, false, true));
    assert!(should_offer_musicbrainz_lookup(true, true, true, false));
    assert!(!should_offer_musicbrainz_lookup(false, false, false, false));
    assert!(!should_offer_musicbrainz_lookup(true, true, true, true));
}

#[test]
fn read_only_rows_keep_values() {
    let rows = read_only_metadata_rows(&track_with_read_only_metadata());

    assert_eq!(
        rows.iter()
            .map(|row| (row.label, row.value.as_str(), row.is_file_path))
            .collect::<Vec<_>>(),
        vec![
            ("Duration", "2:05", false),
            ("Bitrate", "192 kbps", false),
            ("Sample Rate", "48000 Hz", false),
            ("Channels", "2", false),
            ("Format", "FLAC", false),
            ("File Size", "2 KB", false),
            ("File", "/music/song.flac", true),
        ]
    );
}

#[test]
fn musicbrainz_fill_plan_fills_only_empty_fields() {
    let metadata = MbMetadata {
        genre: Some("Rock".to_string()),
        year: Some(2026),
        track_number: Some(7),
    };

    assert_eq!(
        musicbrainz_fill_plan("", "1999", "", Some(&metadata)),
        MusicBrainzFillPlan {
            genre: Some("Rock".to_string()),
            year: None,
            track_number: Some("7".to_string()),
            lookup_button_label: "✓ Genre, Track #".to_string(),
        }
    );
}

#[test]
fn fill_plan_reports_empty_outcomes() {
    let metadata = MbMetadata {
        genre: Some("Rock".to_string()),
        year: Some(2026),
        track_number: Some(7),
    };

    assert_eq!(
        musicbrainz_fill_plan("", "", "", None),
        MusicBrainzFillPlan {
            genre: None,
            year: None,
            track_number: None,
            lookup_button_label: "Not found".to_string(),
        }
    );
    assert_eq!(
        musicbrainz_fill_plan("Pop", "1999", "2", Some(&metadata)),
        MusicBrainzFillPlan {
            genre: None,
            year: None,
            track_number: None,
            lookup_button_label: "No new data found".to_string(),
        }
    );
}

#[test]
fn musicbrainz_result_requires_all_live_editor_widgets() {
    assert!(should_apply_musicbrainz_result(true, true, true, true));
    assert!(!should_apply_musicbrainz_result(false, true, true, true));
    assert!(!should_apply_musicbrainz_result(true, false, true, true));
    assert!(!should_apply_musicbrainz_result(true, true, false, true));
    assert!(!should_apply_musicbrainz_result(true, true, true, false));
}

#[cfg(not(miri))]
#[test]
fn stale_editor_rejects_result() {
    let handle = TagEditorHandle {
        track_id: 42,
        lookup_button: glib::WeakRef::new(),
        genre_row: glib::WeakRef::new(),
        year_row: glib::WeakRef::new(),
        track_row: glib::WeakRef::new(),
    };

    assert_eq!(handle.track_id(), 42);
    assert!(!handle.apply_musicbrainz_result(Ok(None)));
}

#[cfg(not(miri))]
#[test]
#[ignore = "requires an isolated GTK session"]
fn save_waits_for_writable_changes() {
    use gtk::prelude::*;
    gtk::init().expect("isolated GTK session");
    adw::init().expect("libadwaita");
    let rows = super::EditRows::new();
    let save = gtk::Button::new();
    save.set_sensitive(false);
    super::connect_dirty_detection(&save, &rows);

    rows.row(TagField::Title).set_text("typed too early");
    assert!(!save.is_sensitive(), "the file was not read yet");

    let in_file = ["Old", "", "", "", "", "sometime", "3/12", "", ""].map(str::to_owned);
    for (row, text) in rows.rows.iter().zip(&in_file) {
        row.set_text(text);
    }
    rows.in_file.set(in_file).expect("read once");
    let track = rows.row(TagField::Track);
    track.set_text("1a");
    assert!(!save.is_sensitive() && track.has_css_class("error"));
    track.set_text("4/12");
    assert!(save.is_sensitive() && !track.has_css_class("error"));
    assert_eq!(
        rows.changes(),
        Some(vec![(TagField::Track, "4/12".to_owned())])
    );
    track.set_text("3/12");
    assert!(!save.is_sensitive(), "nothing differs from the file");
}
