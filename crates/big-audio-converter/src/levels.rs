//! Reading the waveform of the file on screen, and keeping those last read.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use big_converter_ui::{Kept, Sound};
use big_media_convert::{AudioTrack, Cancel, Error, Peaks, peaks};

/// Sounds kept, of up to 256 KiB each.
const MOST_KEPT: usize = 16;

/// What was read, and whether it is all of it.
pub type Reading = Result<(Arc<Peaks>, bool), Error>;

/// Reads one sound at a time, the last one asked for.
pub struct Levels {
    kept: Arc<Kept<Sound, Peaks>>,
    reading: Arc<Cancel>,
}

impl Default for Levels {
    fn default() -> Self {
        Self {
            kept: Arc::new(Kept::new(MOST_KEPT)),
            reading: Arc::default(),
        }
    }
}

impl Levels {
    /// Read `track` of the file at `path` in place of what was being read.
    /// `tell` gets what is known of it now and then, from another thread.
    pub fn read(
        &mut self,
        path: PathBuf,
        track: AudioTrack,
        tell: impl Fn(Reading) + Send + 'static,
    ) {
        self.stop();
        let cancel = Arc::clone(&self.reading);
        let kept = Arc::clone(&self.kept);
        std::thread::spawn(move || {
            let read = read(&path, &track, &kept, &cancel, |so_far| {
                tell(Ok((Arc::new(so_far), false)));
            });
            // What replaced it has the screen.
            if !matches!(read, Err(Error::Cancelled)) {
                tell(read.map(|peaks| (peaks, true)));
            }
        });
    }

    /// Stop reading.
    pub fn stop(&mut self) {
        self.reading.cancel();
        self.reading = Arc::default();
    }
}

impl Drop for Levels {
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

    use big_media_convert::audio_tracks;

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
        let (sender, answers) = mpsc::channel();
        let mut levels = Levels::default();
        let mut read = |track: AudioTrack| {
            let sender = sender.clone();
            levels.read(path.clone(), track, move |reading| {
                sender.send(reading).unwrap();
            });
            loop {
                let (peaks, is_all) = answers.recv().unwrap().unwrap();
                if is_all {
                    break peaks;
                }
            }
        };
        let track = make(1);
        let first = read(track.clone());
        assert!(Arc::ptr_eq(&first, &read(track)));
        let longer = read(make(2));
        assert!(longer.seconds() > 1.9);
    }
}
