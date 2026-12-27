//! The photos and videos there are in a folder and those below it.

use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use big_media_engines::media_files::{IMAGE_EXTENSIONS, extension, is_video_file};
use big_media_engines::url::path_text;
use big_media_runtime::media::playlist_scan::each_file;
use gtk::glib;

use super::taken::about;

/// A photo or a video.
#[derive(Clone, Debug)]
pub(super) struct Found {
    pub(super) path: PathBuf,
    pub(super) is_video: bool,
    /// About when it was made, in seconds since 1970.
    at: i64,
    /// The day of that here, as one number: 20241224.
    pub(super) day: i32,
}

impl Found {
    fn new(path: PathBuf) -> Option<Self> {
        let is_video = is_video_file(&path_text(&path));
        if !is_video && !is_photo(&path) {
            return None;
        }
        let at = about(&path);
        let day = glib::DateTime::from_unix_local(at).map_or(0, |time| {
            let (year, month, day) = time.ymd();
            year * 10_000 + month * 100 + day
        });
        Some(Self {
            path,
            is_video,
            at,
            day,
        })
    }

    /// When it was made, to say the day of it.
    pub(super) fn time(&self) -> Option<glib::DateTime> {
        glib::DateTime::from_unix_local(self.at).ok()
    }

    /// Whether it has the name WhatsApp gives, on the phone or on a computer.
    pub(super) fn is_from_whatsapp(&self) -> bool {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let is_numbered = |(_, number): (&str, &str)| {
            let digits = number.bytes().take_while(u8::is_ascii_digit);
            digits.count() == 4
        };
        name.starts_with("WhatsApp ") || name.split_once("-WA").is_some_and(is_numbered)
    }
}

/// Those in `folder`, the newest first; what was found so far once `stop` is
/// set.
pub(super) fn find_in(folder: &Path, stop: &AtomicBool) -> Vec<Found> {
    let mut all = Vec::new();
    let _ = each_file(folder, &mut |path| {
        all.extend(Found::new(path));
        if stop.load(Ordering::Relaxed) {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    sort(&mut all);
    all
}

/// The newest first. Names of one time go on counting up.
pub(super) fn sort(found: &mut [Found]) {
    found.sort_unstable_by(|one, other| (other.at, &other.path).cmp(&(one.at, &one.path)));
}

fn is_photo(path: &Path) -> bool {
    // An SVG is drawn, not photographed: FFmpeg cannot read it.
    extension(path)
        .is_some_and(|suffix| suffix != "svg" && IMAGE_EXTENSIONS.contains(&suffix.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_files_come_first() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("trip/.thumbnails")).unwrap();
        for name in [
            "IMG-20241224-WA0003.jpg",
            "trip/VID_20241225_100000.mp4",
            "trip/IMG_20241224_091502.HEIC",
            "trip/.thumbnails/IMG_20241226_091502.jpg",
            "WhatsApp Image 2024-12-23 at 20.41.05.jpeg",
            "logo.svg",
            "song.mp3",
            "notes-WAIT.txt",
        ] {
            std::fs::write(dir.path().join(name), "").unwrap();
        }
        let found = find_in(dir.path(), &AtomicBool::new(false));
        let told: Vec<_> = found
            .iter()
            .map(|file| {
                let name = file.path.file_stem().unwrap().to_str().unwrap();
                (name, file.day, file.is_video, file.is_from_whatsapp())
            })
            .collect();
        assert_eq!(
            told,
            [
                ("VID_20241225_100000", 20_241_225, true, false),
                ("IMG_20241224_091502", 20_241_224, false, false),
                ("IMG-20241224-WA0003", 20_241_224, false, true),
                (
                    "WhatsApp Image 2024-12-23 at 20.41.05",
                    20_241_223,
                    false,
                    true
                ),
            ]
        );
    }
}
