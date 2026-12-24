//! Reading the waveform of the file on screen, and keeping those last read.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use big_media_convert::{AudioTrack, Cancel, Error, Peaks, peaks};

/// Sounds kept, of up to 256 KiB each.
const MOST_KEPT: usize = 16;

/// What was read, and whether it is all of it.
pub type Reading = Result<(Arc<Peaks>, bool), Error>;

/// A sound as it was when it was read.
#[derive(PartialEq)]
struct Sound {
    path: PathBuf,
    stream: u32,
    size: u64,
    modified: Option<SystemTime>,
}

impl Sound {
    fn of(path: &Path, stream: u32) -> std::io::Result<Self> {
        let file = std::fs::metadata(path)?;
        Ok(Self {
            path: path.to_owned(),
            stream,
            size: file.len(),
            modified: file.modified().ok(),
        })
    }
}

/// The sounds last read, the latest at the end.
type Kept = Arc<Mutex<Vec<(Sound, Arc<Peaks>)>>>;

/// Reads one sound at a time, the last one asked for.
#[derive(Default)]
pub struct Levels {
    kept: Kept,
    reading: Arc<Cancel>,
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
    kept: &Kept,
    cancel: &Cancel,
    so_far: impl FnMut(Peaks),
) -> Result<Arc<Peaks>, Error> {
    let sound = Sound::of(path, track.stream)?;
    let lock = || kept.lock().unwrap_or_else(PoisonError::into_inner);
    {
        let mut kept = lock();
        if let Some(place) = kept.iter().position(|(other, _)| *other == sound) {
            let found = kept.remove(place);
            let peaks = Arc::clone(&found.1);
            kept.push(found);
            return Ok(peaks);
        }
    }
    let peaks = Arc::new(peaks(path, track, cancel, so_far)?);
    let mut kept = lock();
    kept.retain(|(other, _)| (&other.path, other.stream) != (&sound.path, sound.stream));
    if kept.len() == MOST_KEPT {
        kept.remove(0);
    }
    kept.push((sound, Arc::clone(&peaks)));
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
