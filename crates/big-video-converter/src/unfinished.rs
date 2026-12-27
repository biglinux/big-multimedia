//! The videos a conversion has not come to, kept so that the next window can go
//! on with them where the program ended before it did.

use big_converter_ui::SettingsFile;
use big_media_engines::url::{media_path, path_text};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

use crate::edits::Edits;
use crate::own_choices::OwnChoices;
use crate::queue::{EntryState, QueueEntry};

/// A video still to convert.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Left {
    path: String,
    /// What was changed in it before it came to the queue.
    pub edits: Option<Edits>,
    /// What was chosen for it alone.
    pub own: OwnChoices,
    /// It is encoded though it already is as wanted.
    pub is_forced: bool,
}

impl Left {
    fn of(state: &EntryState) -> Self {
        Self {
            path: path_text(&state.path).into_owned(),
            edits: state.edits.clone(),
            own: state.own.clone(),
            is_forced: state.is_forced,
        }
    }

    /// Its file.
    pub fn path(&self) -> PathBuf {
        media_path(&self.path).into_owned()
    }
}

/// What there was of a conversion when the program ended.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rest {
    /// How many videos were ready.
    pub ready: usize,
    pub left: Vec<Left>,
    /// The conversion was over, and this is what it came to.
    pub outcome: Option<String>,
    /// There was none: the videos are here for what was changed in them.
    pub is_edited: bool,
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

/// The file with it.
pub struct Unfinished(Option<SettingsFile>);

impl Unfinished {
    pub fn open() -> Self {
        let folder = big_os_kit::settings::state_home_checked();
        let file = folder.map(|folder| folder.join("big-video-converter/unfinished.json"));
        Self(file.map(SettingsFile::open))
    }

    /// What the last conversion left, if anything.
    pub fn rest(&self) -> Option<Rest> {
        let values = self.0.as_ref()?.values();
        let rest = serde_json::from_value::<Rest>(Value::Object(values.clone()));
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
            Ok(Value::Object(kept)) => self.save(kept),
            Ok(_) => {}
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
