#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub id: i64,
    pub file_path: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub track_number: Option<i32>,
    pub disc_number: Option<i32>,
    pub year: Option<i32>,
    pub genre: Option<String>,
    pub duration_secs: f64,
    pub file_size: Option<i64>,
    pub bitrate: Option<i32>,
    pub sample_rate: Option<i32>,
    pub channels: Option<i32>,
    pub format: Option<String>,
    pub art_hash: Option<String>,
    pub date_added: i64,
    pub last_played: Option<i64>,
    pub play_count: i32,
    pub rating: i32,
    pub modified_at: Option<i64>,
}

impl Track {
    /// Merge a file probe as [`Self::with_file_metadata`] does; whether that
    /// changed the track.
    pub fn apply_file_metadata(&mut self, metadata: &Self) -> bool {
        let updated = self.with_file_metadata(metadata);
        updated.map(|updated| *self = updated).is_some()
    }

    /// The track with what a probe read from its file, keeping its library
    /// identity and listening history. `None` when that changes nothing, or the
    /// probe is of another path.
    #[must_use]
    pub fn with_file_metadata(&self, metadata: &Self) -> Option<Self> {
        if self.file_path != metadata.file_path {
            return None;
        }
        let updated = Self {
            id: self.id,
            date_added: self.date_added,
            last_played: self.last_played,
            play_count: self.play_count,
            rating: self.rating,
            duration_secs: if metadata.duration_secs.is_finite() && metadata.duration_secs > 0.0 {
                metadata.duration_secs
            } else {
                self.duration_secs
            },
            ..metadata.clone()
        };
        (*self != updated).then_some(updated)
    }

    #[must_use]
    pub fn new_external_path(file_path: impl Into<String>) -> Self {
        Self::new_external_path_with_title(file_path, None)
    }

    #[must_use]
    pub fn new_external_path_with_title(
        file_path: impl Into<String>,
        title: Option<String>,
    ) -> Self {
        Self {
            id: 0,
            file_path: file_path.into(),
            title,
            artist: None,
            album: None,
            album_artist: None,
            track_number: None,
            disc_number: None,
            year: None,
            genre: None,
            duration_secs: 0.0,
            file_size: None,
            bitrate: None,
            sample_rate: None,
            channels: None,
            format: None,
            art_hash: None,
            date_added: 0,
            last_played: None,
            play_count: 0,
            rating: 0,
            modified_at: None,
        }
    }

    #[must_use]
    pub fn new_podcast_episode(
        id: i64,
        audio_url: impl Into<String>,
        episode_title: impl Into<String>,
        podcast_title: impl Into<String>,
        track_number: i32,
    ) -> Self {
        Self {
            id,
            artist: Some(podcast_title.into()),
            track_number: Some(track_number),
            genre: Some("Podcast".to_string()),
            ..Self::new_external_path_with_title(audio_url, Some(episode_title.into()))
        }
    }

    /// Whether the track has a library row, which ratings and playlists need.
    /// Files opened from outside have the id 0, podcast episodes negative ones.
    #[must_use]
    pub fn in_library(&self) -> bool {
        self.id > 0
    }

    #[must_use]
    pub fn display_title(&self) -> std::borrow::Cow<'_, str> {
        if let Some(title) = &self.title {
            return title.into();
        }
        match big_media_engines::url::media_path(&self.file_path) {
            std::borrow::Cow::Borrowed(path) => path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or(&self.file_path)
                .into(),
            // A name in an older encoding, kept as a `file://` URI.
            std::borrow::Cow::Owned(path) => path.file_stem().map_or_else(
                || self.file_path.as_str().into(),
                |stem| stem.to_string_lossy().into_owned().into(),
            ),
        }
    }

    #[must_use]
    pub fn display_artist(&self) -> &str {
        self.artist.as_deref().unwrap_or("")
    }

    #[must_use]
    pub fn display_album(&self) -> &str {
        self.album.as_deref().unwrap_or("")
    }
}

// The playback-queue primitive lives in the GTK-free engines leaf; `Track` is
// local to this crate, so the `QueueEntry` impl belongs here (orphan rule).
impl big_media_engines::queue::QueueEntry for Track {
    /// The same song is the same title by the same artist, whichever file or
    /// album holds it. A file missing either tag, and a stream (a podcast
    /// episode), is only itself.
    fn queue_key(&self) -> std::borrow::Cow<'_, str> {
        let tag = |value: &Option<String>| {
            value
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_lowercase)
        };
        match (tag(&self.title), tag(&self.artist)) {
            (Some(title), Some(artist))
                if !big_media_engines::url::is_stream_uri(&self.file_path) =>
            {
                std::borrow::Cow::Owned(format!("{title}\u{1f}{artist}"))
            }
            _ => std::borrow::Cow::Borrowed(&self.file_path),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Playlist {
    pub id: i64,
    pub name: String,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct WatchFolder {
    pub id: i64,
    pub path: String,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub struct RadioStation {
    pub id: i64,
    pub name: String,
    pub url: String,
    pub favicon: String,
    pub group_name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Oracle: a real queue held one song from five albums, which a person
    /// calls duplicates; files with no title are different songs.
    #[test]
    fn same_song_is_one_entry() {
        use big_media_engines::queue::QueueEntry;
        let studio = make_track(
            Some("Aluga-se"),
            Some("Camisa de Vênus"),
            Some("1983"),
            180.0,
            "/a/01.mp3",
        );
        let live = make_track(
            Some("aluga-se "),
            Some("camisa de vênus"),
            Some("Ao Vivo"),
            240.0,
            "/b/07.mp3",
        );
        let other = make_track(
            Some("Aluga-se"),
            Some("Raul Seixas"),
            None,
            200.0,
            "/c/03.mp3",
        );
        let untagged = make_track(None, None, None, 60.0, "/d/x.mp3");
        let untagged_too = make_track(None, None, None, 60.0, "/d/y.mp3");
        let no_artist = make_track(Some("Track 01"), None, None, 60.0, "/e/01.mp3");
        let no_artist_too = make_track(Some("Track 01"), None, None, 60.0, "/f/01.mp3");
        let episode = make_track(Some("Trailer"), Some("Show"), None, 60.0, "https://a/1.mp3");
        let episode_too = make_track(Some("Trailer"), Some("Show"), None, 60.0, "https://a/2.mp3");
        assert_eq!(studio.queue_key(), live.queue_key());
        assert_ne!(studio.queue_key(), other.queue_key());
        assert_ne!(untagged.queue_key(), untagged_too.queue_key());
        assert_ne!(no_artist.queue_key(), no_artist_too.queue_key());
        assert_ne!(episode.queue_key(), episode_too.queue_key());
    }

    fn make_track(
        title: Option<&str>,
        artist: Option<&str>,
        album: Option<&str>,
        duration: f64,
        file_path: &str,
    ) -> Track {
        Track {
            id: 1,
            file_path: file_path.to_string(),
            title: title.map(String::from),
            artist: artist.map(String::from),
            album: album.map(String::from),
            album_artist: None,
            track_number: None,
            disc_number: None,
            year: None,
            genre: None,
            duration_secs: duration,
            file_size: None,
            bitrate: None,
            sample_rate: None,
            channels: None,
            format: None,
            art_hash: None,
            date_added: 0,
            last_played: None,
            play_count: 0,
            rating: 0,
            modified_at: None,
        }
    }

    #[test]
    fn display_title_returns_title_when_present() {
        let t = make_track(Some("My Song"), None, None, 0.0, "/music/file.mp3");
        assert_eq!(t.display_title(), "My Song");
    }

    #[test]
    fn display_title_falls_back_to_file_stem() {
        let t = make_track(None, None, None, 0.0, "/music/cool_track.flac");
        assert_eq!(t.display_title(), "cool_track");
    }

    #[test]
    fn display_title_falls_back_to_full_path() {
        let t = make_track(None, None, None, 0.0, "");
        assert_eq!(t.display_title(), "");
    }

    #[test]
    fn display_title_empty_title_treated_as_some() {
        let t = make_track(Some(""), None, None, 0.0, "/music/fallback.mp3");
        assert_eq!(t.display_title(), "");
    }

    #[test]
    fn display_artist_returns_artist() {
        let t = make_track(None, Some("The Band"), None, 0.0, "x.mp3");
        assert_eq!(t.display_artist(), "The Band");
    }

    #[test]
    fn display_artist_empty_when_none() {
        let t = make_track(None, None, None, 0.0, "x.mp3");
        assert_eq!(t.display_artist(), "");
    }

    #[test]
    fn display_album_returns_album() {
        let t = make_track(None, None, Some("Greatest Hits"), 0.0, "x.mp3");
        assert_eq!(t.display_album(), "Greatest Hits");
    }

    #[test]
    fn display_album_empty_when_none() {
        let t = make_track(None, None, None, 0.0, "x.mp3");
        assert_eq!(t.display_album(), "");
    }

    #[test]
    fn new_external_path_defaults_blank_metadata() {
        let t = Track::new_external_path("/tmp/song.mp3");
        assert_eq!(t.id, 0);
        assert_eq!(t.file_path, "/tmp/song.mp3");
        assert!(t.title.is_none());
        assert_eq!(t.duration_secs, 0.0);
    }

    #[test]
    fn file_metadata_keeps_identity_and_duration() {
        let mut track = Track::new_external_path("song.flac");
        track.id = 42;
        track.rating = 5;
        track.play_count = 9;
        track.date_added = 100;
        track.last_played = Some(200);
        track.duration_secs = 120.0;
        let mut probe = Track::new_external_path("song.flac");
        probe.title = Some("Tagged title".into());
        assert!(track.apply_file_metadata(&probe));
        assert_eq!((track.id, track.rating, track.play_count), (42, 5, 9));
        assert_eq!((track.date_added, track.last_played), (100, Some(200)));
        assert_eq!(track.duration_secs, 120.0);
        assert_eq!(track.title, probe.title);
        let before = track.clone();
        probe.file_path = "previous.flac".into();
        probe.title = Some("Wrong title".into());
        assert!(!track.apply_file_metadata(&probe));
        assert_eq!(track, before);
    }

    #[test]
    fn new_podcast_episode_sets_expected_fields() {
        let t = Track::new_podcast_episode(-2, "https://x/ep.mp3", "Episode", "Feed", 2);
        assert_eq!(t.id, -2);
        assert_eq!(t.title.as_deref(), Some("Episode"));
        assert_eq!(t.artist.as_deref(), Some("Feed"));
        assert_eq!(t.track_number, Some(2));
        assert_eq!(t.genre.as_deref(), Some("Podcast"));
    }
}
