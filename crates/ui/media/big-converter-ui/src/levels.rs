//! Reading the levels of the sound on screen, and keeping those last read.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use big_media_convert::{AudioTrack, Cancel, Error, Peaks, audio_tracks, peaks};
use big_media_data::i18n::i18n;

use crate::kept::{Kept, Sound};

/// Sounds kept, of up to 256 KiB each.
const MOST_KEPT: usize = 16;

/// Reads one sound at a time, the last one asked for.
pub struct LevelReader {
    kept: Arc<Kept<Sound, Peaks>>,
    reading: Arc<Cancel>,
}

impl Default for LevelReader {
    fn default() -> Self {
        Self {
            kept: Arc::new(Kept::new(MOST_KEPT)),
            reading: Arc::default(),
        }
    }
}

impl LevelReader {
    /// Read `track` of the file at `path` in place of what was being read.
    /// `tell` gets what is known of it now and then, from another thread.
    pub fn read(
        &mut self,
        path: PathBuf,
        track: AudioTrack,
        tell: impl Fn(Result<Arc<Peaks>, Error>) + Send + 'static,
    ) {
        self.read_found(path, move |_, _| Ok(track), tell);
    }

    /// Read the sound at this `place` among those of the file at `path`, as
    /// [`Self::read`] does.
    pub fn read_nth(
        &mut self,
        path: PathBuf,
        place: usize,
        tell: impl Fn(Result<Arc<Peaks>, Error>) + Send + 'static,
    ) {
        let find = move |path: &Path, cancel: &Cancel| {
            let tracks = audio_tracks(path, cancel)?;
            tracks.into_iter().nth(place).ok_or_else(|| Error::Failed {
                message: i18n("This file has no supported audio track."),
                details: String::new(),
                lacks_room: false,
            })
        };
        self.read_found(path, find, tell);
    }

    fn read_found(
        &mut self,
        path: PathBuf,
        find: impl FnOnce(&Path, &Cancel) -> Result<AudioTrack, Error> + Send + 'static,
        tell: impl Fn(Result<Arc<Peaks>, Error>) + Send + 'static,
    ) {
        self.stop();
        let cancel = Arc::clone(&self.reading);
        let kept = Arc::clone(&self.kept);
        std::thread::spawn(move || {
            let read = find(&path, &cancel).and_then(|track| {
                read(&path, &track, &kept, &cancel, |so_far| {
                    tell(Ok(Arc::new(so_far)));
                })
            });
            // What replaced it has the screen.
            if !matches!(read, Err(Error::Cancelled)) {
                tell(read);
            }
        });
    }

    /// Stop reading.
    pub fn stop(&mut self) {
        self.reading.cancel();
        self.reading = Arc::default();
    }
}

impl Drop for LevelReader {
    fn drop(&mut self) {
        self.reading.cancel();
    }
}

fn read(
    path: &Path,
    track: &AudioTrack,
    kept: &Kept<Sound, Peaks>,
    cancel: &Cancel,
    so_far: impl FnMut(Peaks),
) -> Result<Arc<Peaks>, Error> {
    let sound = Sound::of(path, &track.stream.to_string())?;
    if let Some(peaks) = kept.find(&sound) {
        return Ok(peaks);
    }
    let peaks = Arc::new(peaks(path, track, cancel, so_far)?);
    kept.keep(sound, Arc::clone(&peaks));
    Ok(peaks)
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn a_sound_is_read_again_only_when_its_file_changed() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("song.wav");
        let make = |seconds: u32| {
            let made = Command::new("ffmpeg")
                .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i"])
                .arg(format!("sine=duration={seconds}"))
                .arg(&path)
                .status()
                .unwrap();
            assert!(made.success());
            audio_tracks(&path, &Cancel::default()).unwrap().remove(0)
        };
        let mut levels = LevelReader::default();
        let mut read = |track: AudioTrack| {
            let (sender, answers) = mpsc::channel();
            levels.read(path.clone(), track, move |reading| {
                sender.send(reading).unwrap();
            });
            answers.iter().last().unwrap().unwrap()
        };
        let track = make(1);
        let first = read(track.clone());
        assert!(Arc::ptr_eq(&first, &read(track)));
        let longer = read(make(2));
        assert!(longer.seconds() > 1.9);
    }
}
