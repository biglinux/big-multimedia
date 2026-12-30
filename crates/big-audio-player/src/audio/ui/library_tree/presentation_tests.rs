// SPDX-License-Identifier: GPL-3.0-or-later

use big_media_data::db::models::Track;
use big_media_data::i18n::i18n;

use super::presentation::{
    FileLeafPresentation, LibraryTreeAvatarPresentation, file_leaf_presentation,
    library_tree_row_presentation,
};
use crate::audio::browser_node::BrowserNode;

#[cfg(not(miri))]
#[test]
fn row_presentation_makes_dividers_inert_headings() {
    let divider_node = BrowserNode::divider("B");
    let presentation = library_tree_row_presentation(&divider_node);

    assert_eq!(presentation.label, "B");
    assert!(presentation.is_heading);
    assert!(!presentation.is_file_leaf);
    assert!(!presentation.add_button);
    assert_eq!(presentation.track_count_label, None);
    assert_eq!(presentation.avatar, None);
}

#[cfg(not(miri))]
#[test]
fn file_leaves_use_leaf_binder() {
    let file_node = BrowserNode::file_node("Song", "/music/song.flac");
    let presentation = library_tree_row_presentation(&file_node);

    assert_eq!(presentation.label, "Song");
    assert_eq!(presentation.icon_name, "audio-x-generic-symbolic");
    assert!(presentation.is_file_leaf);
    assert!(!presentation.add_button);
}

#[cfg(not(miri))]
#[test]
fn groups_show_count_badge_and_icon() {
    let artist_node = BrowserNode::artist("Alice", 7);
    let presentation = library_tree_row_presentation(&artist_node);

    assert_eq!(presentation.label, "Alice");
    assert_eq!(presentation.icon_name, "avatar-default-symbolic");
    assert_eq!(presentation.track_count_label, Some("7".to_string()));
    assert_eq!(presentation.avatar, None);
    assert!(presentation.add_button);

    let empty_genre_node = BrowserNode::genre("Ambient", 0);
    let empty_genre_presentation = library_tree_row_presentation(&empty_genre_node);
    assert_eq!(empty_genre_presentation.track_count_label, None);
    assert_eq!(empty_genre_presentation.avatar, None);
}

#[cfg(not(miri))]
#[test]
fn albums_and_various_show_avatar() {
    let album_node = BrowserNode::album("Debut", "Alice", 3);
    let album_presentation = library_tree_row_presentation(&album_node);

    assert_eq!(
        album_presentation.avatar,
        Some(LibraryTreeAvatarPresentation {
            text: "Debut".to_string(),
            icon_name: None,
        })
    );
    assert_eq!(album_presentation.track_count_label, Some("3".to_string()));

    let various_artists_node = BrowserNode::various_artists(4);
    let various_artists_presentation = library_tree_row_presentation(&various_artists_node);
    assert_eq!(
        various_artists_presentation.avatar,
        Some(LibraryTreeAvatarPresentation {
            text: i18n("Various Artists"),
            icon_name: Some("system-users-symbolic"),
        })
    );
}

#[test]
fn song_row_shows_its_tags() {
    let mut track = Track::new_external_path("/music/song.flac");
    track.title = Some("Instrumental".to_string());
    track.duration_secs = 130.0;
    let untagged = FileLeafPresentation {
        duration_label: "2:10".to_string(),
        artist_label: None,
        avatar_text: "Instrumental".to_string(),
        art_hash: None,
    };
    assert_eq!(file_leaf_presentation(&track), untagged);

    track.artist = Some("Alice".to_string());
    track.art_hash = Some("cover-hash".to_string());
    assert_eq!(
        file_leaf_presentation(&track),
        FileLeafPresentation {
            artist_label: Some("Alice".to_string()),
            avatar_text: "Alice".to_string(),
            art_hash: Some("cover-hash".to_string()),
            ..untagged
        }
    );
}
