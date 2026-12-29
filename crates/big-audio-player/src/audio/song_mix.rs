//! Which songs mix into the next, and over how long.

use std::path::Path;

use big_media_data::db::models::Track;
use big_media_runtime::player::mpv_backend::{LEAST_MIX_SECONDS, SONG_SECONDS};

/// The longest mix the preference offers.
pub const LONGEST_SECONDS: f64 = 12.0;

/// A person who asks for the next song hears it soon.
pub const LONGEST_SKIP_SECONDS: f64 = 2.0;

/// How long `song`, of `duration` seconds, mixes into `next` when the person
/// chose `chosen` seconds. A mix takes at most a third of either; [`None`]
/// for what is no song, and for surround, which a mix would make stereo. A
/// `next` of unknown length counts as a song.
#[must_use]
pub fn seconds(chosen: f64, song: &Track, duration: f64, next: &Track) -> Option<f64> {
    let is_song = |track: &Track, seconds: f64| {
        seconds < SONG_SECONDS
            && track.channels.is_none_or(|channels| channels <= 2)
            && !big_media_engines::url::is_stream_uri(&track.file_path)
    };
    if !is_song(song, duration) || !is_song(next, next.duration_secs) {
        return None;
    }
    let mut seconds = chosen.min(duration / 3.0);
    if next.duration_secs > 0.0 {
        seconds = seconds.min(next.duration_secs / 3.0);
    }
    (seconds >= LEAST_MIX_SECONDS).then_some(seconds)
}

/// Whether `next` comes right after `song` on their album, which plays as it
/// was made.
#[must_use]
pub fn follows_on_album(song: &Track, next: &Track) -> bool {
    let (Some(album), Some(number), Some(next_number)) =
        (&song.album, song.track_number, next.track_number)
    else {
        return false;
    };
    // The songs of a compilation differ in artist, and two albums in a folder
    // rarely share a name.
    let same_album = match (&song.album_artist, &next.album_artist) {
        (Some(artist), Some(next_artist)) => artist == next_artist,
        _ => Path::new(&song.file_path).parent() == Path::new(&next.file_path).parent(),
    };
    let disc = |track: &Track| track.disc_number.unwrap_or(1);
    let next_on_disc = disc(next) == disc(song) && next_number == number + 1;
    let first_of_next_disc = disc(next) == disc(song) + 1 && next_number == 1;
    !album.is_empty()
        && next.album.as_ref() == Some(album)
        && same_album
        && (next_on_disc || first_of_next_disc)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(seconds: f64) -> Track {
        Track {
            duration_secs: seconds,
            ..Track::new_external_path("/music/a.flac")
        }
    }

    fn on_album(disc: Option<i32>, number: i32) -> Track {
        Track {
            album: Some("Live".into()),
            album_artist: Some("Band".into()),
            disc_number: disc,
            track_number: Some(number),
            ..song(200.0)
        }
    }

    #[test]
    fn a_mix_takes_at_most_a_third_of_a_song() {
        let mix = |from: f64, to: f64| seconds(8.0, &song(from), from, &song(to));
        assert_eq!(mix(200.0, 200.0), Some(8.0));
        assert_eq!(mix(12.0, 200.0), Some(4.0));
        assert_eq!(mix(200.0, 9.0), Some(3.0));
        assert_eq!(mix(200.0, 0.0), Some(8.0));
        assert_eq!(mix(1.0, 200.0), None);
    }

    #[test]
    fn only_songs_mix() {
        assert_eq!(seconds(8.0, &song(1200.0), 1200.0, &song(200.0)), None);
        assert_eq!(seconds(8.0, &song(200.0), 200.0, &song(1200.0)), None);
        assert_eq!(seconds(0.0, &song(200.0), 200.0, &song(200.0)), None);
        let station = Track {
            file_path: "https://radio.example/live".into(),
            ..song(200.0)
        };
        assert_eq!(seconds(8.0, &song(200.0), 200.0, &station), None);
        let surround = Track {
            channels: Some(6),
            ..song(200.0)
        };
        assert_eq!(seconds(8.0, &song(200.0), 200.0, &surround), None);
        assert_eq!(seconds(8.0, &surround, 200.0, &song(200.0)), None);
    }

    #[test]
    fn an_album_plays_as_it_was_made() {
        let follows = |a: &Track, b: &Track| follows_on_album(a, b);
        assert!(follows(&on_album(None, 1), &on_album(None, 2)));
        assert!(follows(&on_album(Some(1), 9), &on_album(Some(2), 1)));
        assert!(!follows(&on_album(None, 1), &on_album(None, 3)));
        assert!(!follows(&on_album(Some(1), 1), &on_album(Some(2), 2)));
        assert!(!follows(&song(200.0), &song(200.0)));
        let other = Track {
            album_artist: Some("Other".into()),
            ..on_album(None, 2)
        };
        assert!(!follows(&on_album(None, 1), &other));

        // Without an album artist, a compilation is the folder it is in.
        let compiled = |folder: &str, artist: &str, number| Track {
            album_artist: None,
            artist: Some(artist.into()),
            file_path: format!("/music/{folder}/{number}.flac"),
            ..on_album(None, number)
        };
        let first = compiled("Hits", "One", 1);
        assert!(follows(&first, &compiled("Hits", "Two feat. One", 2)));
        assert!(!follows(&first, &compiled("Other hits", "One", 2)));
    }
}
