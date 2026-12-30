//! Keeping a second mpv where the video of the editor is, while it plays and
//! while it does not.

use std::path::Path;
use std::time::{Duration, Instant};

use big_media_runtime::player::mpv_backend::{MpvBackend, TargetSource};

/// Seconds that one may be away from where it belongs while it plays.
const APART: f64 = 0.25;
/// And while it does not.
const APART_AT_REST: f64 = 0.01;
/// mpv takes this long to go where it is sent.
const SENT: Duration = Duration::from_millis(600);

/// Where one mpv was sent, and what it does.
#[derive(Default)]
pub(super) struct InStep {
    is_loaded: bool,
    is_playing: bool,
    /// When it was last sent elsewhere.
    sent: Option<Instant>,
    /// Where it was sent while it does not play.
    rests_at: Option<f64>,
}

impl InStep {
    /// Have `mpv` open the file at `path`, not playing yet.
    pub(super) fn load(&mut self, path: &Path, mpv: &MpvBackend) {
        *self = Self::default();
        mpv.pause();
        let path = big_media_engines::url::path_text(path);
        mpv.load_file(&path, TargetSource::Person);
    }

    /// mpv has the file.
    pub(super) fn loaded(&mut self) {
        self.is_loaded = true;
    }

    pub(super) fn is_loaded(&self) -> bool {
        self.is_loaded
    }

    /// Stop where it is.
    pub(super) fn stop(&mut self, mpv: &MpvBackend) {
        if self.is_playing {
            mpv.pause();
            self.is_playing = false;
        }
    }

    /// Show the picture at `place`, in seconds.
    pub(super) fn rest_at(&mut self, place: f64, mpv: &MpvBackend) {
        if !self.is_loaded {
            return;
        }
        self.stop(mpv);
        let is_there = |at: f64| (at - place).abs() < APART_AT_REST;
        if !self.rests_at.is_some_and(is_there) {
            self.rests_at = Some(place);
            mpv.seek_absolute(place);
        }
    }

    /// Play from `place` on. One that `repeats` starts again after so many
    /// seconds.
    pub(super) fn play_at(&mut self, place: f64, repeats: Option<f64>, mpv: &MpvBackend) {
        if !self.is_loaded {
            return;
        }
        let apart = (mpv.get_position() - place).abs();
        let is_there = apart < APART || repeats.is_some_and(|lasts| lasts - apart < APART);
        let is_on_its_way = self.sent.is_some_and(|sent| sent.elapsed() < SENT);
        if !self.is_playing || (!is_there && !is_on_its_way) {
            if !is_there {
                self.sent = Some(Instant::now());
                mpv.seek_absolute(place);
            }
            mpv.play();
            self.is_playing = true;
            self.rests_at = None;
        }
    }
}
