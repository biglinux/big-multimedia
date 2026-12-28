//! What is read of the files of the video, off the main loop: what they hold,
//! when they were made and a picture of each.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use big_converter_ui::{Inspection, take_drops};
use big_media_convert::{Cancel, Crop, Error, Turn, VideoSource};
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
    with_picture: bool,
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
    is_picture_asked: bool,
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

    /// Read what is not known yet of `clips`, whose pictures are shown where
    /// `with_pictures`.
    pub(super) fn ask<'a>(&mut self, clips: impl Iterator<Item = &'a Clip>, with_pictures: bool) {
        let asked = clips.filter_map(|clip| {
            let is_new = !self.known.contains_key(&clip.id);
            let known = self.known.entry(clip.id).or_default();
            let lacks_picture = with_pictures && !known.is_picture_asked;
            known.is_picture_asked |= with_pictures;
            (is_new || lacks_picture).then(|| {
                let file = Asked {
                    path: clip.path.clone(),
                    source: clip.source.clone(),
                    with_picture: with_pictures,
                };
                (clip.id, file)
            })
        });
        let asked = asked.collect();
        self.inspection.add(asked);
    }

    /// Keep what was read of the clip `id`.
    pub(super) fn keep(&mut self, id: u64, read: FileRead) {
        let known = self.known.entry(id).or_default();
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
    let picture = || still_of(&source, LONGEST, &[], cancel);
    let picture = file.with_picture.then(picture).and_then(|picture| {
        picture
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
