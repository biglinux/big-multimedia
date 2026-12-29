//! Pure row presentation decisions for the audio library tree.

use big_media_components::time::playback_time;
use big_media_data::db::models::Track;
use big_media_data::i18n::i18n;

use crate::audio::browser_node::{BrowserNode, BrowserNodeKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LibraryTreeAvatarPresentation {
    pub(super) text: String,
    pub(super) icon_name: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LibraryTreeRowPresentation {
    pub(super) label: String,
    pub(super) icon_name: String,
    pub(super) track_count_label: Option<String>,
    pub(super) avatar: Option<LibraryTreeAvatarPresentation>,
    pub(super) is_heading: bool,
    pub(super) is_file_leaf: bool,
    pub(super) add_button: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FileLeafPresentation {
    pub(super) duration_label: String,
    pub(super) artist_label: Option<String>,
    pub(super) avatar_text: String,
    pub(super) art_hash: Option<String>,
}

pub(super) fn library_tree_row_presentation(node: &BrowserNode) -> LibraryTreeRowPresentation {
    let kind = node.kind();
    if kind == BrowserNodeKind::Divider {
        return LibraryTreeRowPresentation {
            label: node.label(),
            icon_name: String::new(),
            track_count_label: None,
            avatar: None,
            is_heading: true,
            is_file_leaf: false,
            add_button: false,
        };
    }

    if kind == BrowserNodeKind::File {
        return LibraryTreeRowPresentation {
            label: node.label(),
            icon_name: node.icon_name(),
            track_count_label: None,
            avatar: None,
            is_heading: false,
            is_file_leaf: true,
            add_button: false,
        };
    }

    let is_album = kind == BrowserNodeKind::Album;
    let is_various_artists = kind == BrowserNodeKind::VariousArtists;
    let avatar = if is_album {
        Some(LibraryTreeAvatarPresentation {
            text: node.label(),
            icon_name: None,
        })
    } else if is_various_artists {
        Some(LibraryTreeAvatarPresentation {
            text: i18n("Various Artists"),
            icon_name: Some("system-users-symbolic"),
        })
    } else {
        None
    };
    let track_count = node.track_count();

    LibraryTreeRowPresentation {
        label: node.label(),
        icon_name: node.icon_name(),
        track_count_label: (track_count > 0).then(|| track_count.to_string()),
        avatar,
        is_heading: false,
        is_file_leaf: false,
        add_button: true,
    }
}

pub(super) fn file_leaf_presentation(track: &Track) -> FileLeafPresentation {
    let artist = track.display_artist();
    let artist_label = (!artist.is_empty()).then(|| artist.to_owned());
    FileLeafPresentation {
        duration_label: playback_time(track.duration_secs),
        avatar_text: artist_label
            .clone()
            .unwrap_or_else(|| track.display_title().into_owned()),
        artist_label,
        art_hash: track.art_hash.clone(),
    }
}
