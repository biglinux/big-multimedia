//! The videos a conversion has not come to, kept so that the next window can go
//! on with them where the program ended before it did.

use std::path::{Path, PathBuf};

use big_converter_ui::SettingsFile;
use big_media_convert::Music;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::edits::Edits;
use crate::joined::Joined;
use crate::own_choices::OwnChoices;
use crate::queue::{EntryState, QueueEntry};

/// Paths a person can read in the file, whatever their bytes are.
pub(crate) mod path_as_text {
    use std::path::{Path, PathBuf};

    use big_media_engines::url::{media_path, path_text};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub(crate) fn serialize<S: Serializer>(path: &Path, to: S) -> Result<S::Ok, S::Error> {
        path_text(path).serialize(to)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<PathBuf, D::Error> {
        let text = String::deserialize(from)?;
        Ok(media_path(&text).into_owned())
    }
}

/// A video still to convert.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Left {
    /// The file it begins with.
    #[serde(with = "path_as_text")]
    pub path: PathBuf,
    /// What was changed in it before it came to the queue.
    pub edits: Option<Edits>,
    /// What more it shows.
    pub joined: Option<Joined>,
    /// The song heard through all of it.
    pub music: Option<Music>,
    /// What was chosen for it alone.
    pub own: OwnChoices,
    /// It is encoded though it already is as wanted.
    pub is_forced: bool,
    /// Names it among the edits kept.
    pub kept: Option<u64>,
    /// What the person called the new video.
    pub name: Option<String>,
}

impl Left {
    pub(crate) fn of(state: &EntryState) -> Self {
        Self {
            path: state.path.clone(),
            edits: state.edits.clone(),
            joined: state.joined.clone(),
            music: state.music.clone(),
            own: state.own.clone(),
            is_forced: state.is_forced,
            kept: state.kept,
            name: state.name.clone(),
        }
    }

    /// The files it is made from.
    pub(crate) fn files(&self) -> impl Iterator<Item = &Path> {
        let then = self.joined.iter().flat_map(|joined| &joined.then);
        let paths = std::iter::once(&self.path)
            .chain(then.clone().map(|clip| &clip.path))
            .map(PathBuf::as_path);
        let edits = self.edits.iter().chain(then.map(|clip| &clip.edits));
        let on_top = edits.flat_map(|edits| &edits.on_top);
        paths
            .chain(on_top.filter_map(|one| one.kind.file()))
            .chain(self.music.iter().map(|music| music.path.as_path()))
    }
}

/// What there was of a conversion when the program ended.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rest {
    /// How many videos were ready.
    pub ready: usize,
    #[serde(deserialize_with = "understood")]
    pub left: Vec<Left>,
    /// The conversion was over, and this is what it came to.
    pub outcome: Option<String>,
    /// There was none: the videos are here for what was changed in them.
    pub is_edited: bool,
}

/// Those that are understood, as another version may have kept the others.
fn understood<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<Left>, D::Error> {
    let kept = Vec::<Value>::deserialize(from)?.into_iter();
    let read = kept.filter_map(|video| {
        let read = Left::deserialize(video);
        read.inspect_err(|error| log::warn!("a video left is not understood: {error}"))
            .ok()
    });
    Ok(read.collect())
}

impl Rest {
    pub fn new(ready: usize, left: &[QueueEntry], outcome: Option<String>) -> Self {
        Self {
            ready,
            left: left.iter().map(|entry| Left::of(&entry.state())).collect(),
            outcome,
            is_edited: false,
        }
    }

    /// The videos of `edited`, before their conversion.
    pub fn edited(edited: &[QueueEntry]) -> Self {
        Self {
            is_edited: true,
            ..Self::new(0, edited, None)
        }
    }
}

/// The file `name` of what the converter keeps from one day to the next.
pub(crate) fn state_file(name: &str) -> Option<SettingsFile> {
    let folder = big_os_kit::settings::state_home_checked()?;
    let path = folder.join("big-video-converter").join(name);
    Some(SettingsFile::open(path))
}

/// All of it is under one key, as windows of two processes keep one or the
/// other and no mix of both.
const REST: &str = "rest";

/// The file with it.
pub struct Unfinished(Option<SettingsFile>);

impl Unfinished {
    pub fn open() -> Self {
        Self(state_file("unfinished.json"))
    }

    /// What the last conversion left, if anything.
    pub fn rest(&self) -> Option<Rest> {
        let rest = Rest::deserialize(self.0.as_ref()?.values().get(REST)?);
        let rest = rest.inspect_err(|error| log::warn!("the videos left are unknown: {error}"));
        rest.ok().filter(|rest| !rest.left.is_empty())
    }

    /// Keep `rest` for the next window, in the place of what was kept.
    pub fn keep(&mut self, rest: &Rest) {
        if rest.left.is_empty() {
            self.forget();
            return;
        }
        match serde_json::to_value(rest) {
            Ok(rest) => self.save(serde_json::Map::from_iter([(REST.to_owned(), rest)])),
            Err(error) => log::warn!("the videos left were not saved: {error}"),
        }
    }

    /// Nothing is left.
    pub fn forget(&mut self) {
        self.save(serde_json::Map::new());
    }

    fn save(&mut self, kept: serde_json::Map<String, Value>) {
        if let Some(file) = self.0.as_mut().filter(|file| *file.values() != kept) {
            file.save(|values| *values = kept);
        }
    }
}
