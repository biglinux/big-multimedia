//! What is read of the files of the video, off the main loop: what they hold,
//! when they were made and a picture of each.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use big_converter_ui::{Inspection, take_drops};
use big_media_convert::{Cancel, Crop, Cut, Error, Turn, VideoSource};
use big_video_converter::{Edits, still, still_of};
use gtk::prelude::*;
use gtk::{gdk, glib};

use super::Input;
use super::film::Clip;
use super::taken::{changed, taken};

/// The longer side of the picture of a card, in pixels.
const LONGEST: u16 = 256;

/// Add the photos and videos dropped anywhere on `root`, which `layer` covers.
pub(super) fn add_dropped(
    root: &impl IsA<gtk::Widget>,
    layer: &gtk::Overlay,
    input: &relm4::Sender<Input>,
) {
    let input = input.clone();
    take_drops(
        root,
        layer,
        || true,
        move |files| {
            let paths = files.iter().filter_map(FileExt::path).collect();
            let _ = input.send(Input::Add(paths));
        },
    );
}

/// A file to read.
struct Asked {
    path: PathBuf,
    /// What it holds, where that is known.
    source: Option<Arc<VideoSource>>,
    /// The parts that stay, which its picture is of; `None` for no picture.
    pictured: Option<Vec<Cut>>,
}

/// What was read of one.
#[derive(Debug)]
pub(super) struct FileRead {
    pub(super) source: Arc<VideoSource>,
    picture: Option<gdk::Texture>,
    /// When it was made, if anything tells.
    made: Option<glib::DateTime>,
    /// That in seconds since 1970, or when it was last changed.
    order: i64,
}

type Changes = (Option<Crop>, Turn, bool);

#[derive(Default)]
struct Known {
    is_reading: bool,
    /// The parts that stay of which a picture was asked for.
    pictured: Option<Vec<Cut>>,
    picture: Option<gdk::Texture>,
    /// The picture with these changes.
    shown: Option<(Changes, gdk::Paintable)>,
    made: Option<glib::DateTime>,
    order: i64,
}

pub(super) struct Files {
    inspection: Inspection<Asked, Result<FileRead, Error>>,
    known: HashMap<u64, Known>,
}

impl Files {
    /// `report` runs on the reading threads.
    pub(super) fn new(
        report: impl Fn(u64, Result<FileRead, Error>) + Send + Sync + 'static,
    ) -> Self {
        Self {
            inspection: Inspection::new(read, report),
            known: HashMap::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        self.inspection.clear();
        self.known.clear();
    }

    /// Read what is not known yet of `clips`, each with the parts of it that
    /// stay, whose pictures are shown where `with_pictures`. One being read is
    /// left alone: ask again once it is.
    pub(super) fn ask<'a>(
        &mut self,
        clips: impl Iterator<Item = (&'a Clip, Vec<Cut>)>,
        with_pictures: bool,
    ) {
        let asked = clips.filter_map(|(clip, kept)| {
            let is_new = !self.known.contains_key(&clip.id);
            let known = self.known.entry(clip.id).or_default();
            let pictured = with_pictures.then_some(kept);
            let lacks_picture = pictured.is_some() && pictured != known.pictured;
            if known.is_reading || !(is_new || lacks_picture) {
                return None;
            }
            known.is_reading = true;
            known.pictured.clone_from(&pictured);
            let file = Asked {
                path: clip.path.clone(),
                source: clip.source.clone(),
                pictured,
            };
            Some((clip.id, file))
        });
        let asked = asked.collect();
        self.inspection.add(asked);
    }

    /// Keep what was read of the clip `id`.
    pub(super) fn keep(&mut self, id: u64, read: FileRead) {
        let known = self.known.entry(id).or_default();
        known.is_reading = false;
        if read.picture.is_some() {
            known.picture = read.picture;
            known.shown = None;
        }
        (known.made, known.order) = (read.made, read.order);
    }

    /// When the clip `id` was made, if anything tells.
    pub(super) fn made(&self, id: u64) -> Option<&glib::DateTime> {
        self.known.get(&id)?.made.as_ref()
    }

    /// What orders the clip `id` among others by when they were made.
    pub(super) fn order(&self, id: u64) -> i64 {
        self.known.get(&id).map_or(0, |known| known.order)
    }

    /// The picture of `clip` with its `edits`.
    pub(super) fn picture(&mut self, clip: &Clip, edits: &Edits) -> Option<gdk::Paintable> {
        let known = self.known.get_mut(&clip.id)?;
        let changes = (edits.crop, edits.turn, edits.is_mirrored);
        if let Some((shown, picture)) = &known.shown
            && *shown == changes
        {
            return Some(picture.clone());
        }
        let (texture, source) = (known.picture.as_ref()?, clip.source.as_ref()?);
        let turned = (edits.turn, edits.is_mirrored);
        let picture = still(texture, source.size(), edits.crop, turned)?;
        known.shown = Some((changes, picture.clone()));
        Some(picture)
    }
}

fn read(file: &Asked, cancel: &Cancel) -> Result<FileRead, Error> {
    let path: &Path = &file.path;
    let source = match &file.source {
        Some(source) => Arc::clone(source),
        None => Arc::new(VideoSource::open(path, cancel)?),
    };
    let made = taken(&source, path);
    let order = made
        .as_ref()
        .map_or_else(|| changed(path), glib::DateTime::to_unix);
    let pictured = file.pictured.as_ref();
    let picture = pictured.and_then(|kept| {
        still_of(&source, LONGEST, kept, cancel)
            .inspect_err(|problem| log::debug!("no picture of {}: {problem}", path.display()))
            .ok()
    });
    Ok(FileRead {
        source,
        picture,
        made,
        order,
    })
}

#[cfg(test)]
mod tests {
    use super::super::film::Film;
    use super::super::tests::make;
    use super::*;

    /// Whether `texture` is red, else blue.
    fn is_red(texture: &gdk::Texture) -> bool {
        let stride = texture.width() as usize * 4;
        let mut pixels = vec![0; stride * texture.height() as usize];
        texture.download(&mut pixels, stride);
        // Blue, green and red, in this order.
        pixels[2] > pixels[0]
    }

    #[test]
    #[cfg(not(miri))]
    fn a_picture_is_of_what_stays() {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("film.mkv");
        let colors = ["color=red:s=64x36:r=25:d=2", "color=blue:s=64x36:r=25:d=2"];
        make(|ffmpeg| {
            for color in colors {
                ffmpeg.args(["-f", "lavfi", "-i", color]);
            }
            ffmpeg.args(["-filter_complex", "concat", "-c:v", "mpeg4"]);
            ffmpeg.arg(&path)
        });
        let mut film = Film::default();
        film.expect(7, &path);
        let clip = film.expected(7).expect("the clip");
        let (sender, read) = std::sync::mpsc::channel();
        let mut files = Files::new(move |_, read| sender.send(read).expect("the test"));
        let ask = |files: &mut Files, kept: &[Cut]| {
            files.ask([(clip, kept.to_vec())].into_iter(), true);
        };

        let second = [Cut {
            start: 3.0,
            stop: 4.0,
        }];
        ask(&mut files, &[]);
        ask(&mut files, &second);
        let whole = read.recv().expect("an answer").expect("a video");
        assert!(is_red(whole.picture.as_ref().expect("a picture")));
        files.keep(7, whole);

        ask(&mut files, &second);
        let kept = read.recv().expect("an answer").expect("a video");
        assert!(!is_red(kept.picture.as_ref().expect("a picture")));
        files.keep(7, kept);

        ask(&mut files, &second);
        drop(files);
        assert!(read.recv().is_err(), "it is not read again");
    }
}
