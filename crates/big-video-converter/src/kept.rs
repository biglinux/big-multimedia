//! What was put together in the editor, kept so that a person can go on with it
//! another day, converted or not.

use std::path::Path;

use big_converter_ui::SettingsFile;
use gtk::{gdk, glib};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::edits::{Edits, title};
use crate::joined::Joined;
use crate::pictures::{LONGEST, edited_still};
use crate::queue::EntryState;
use crate::unfinished::{Left, state_file};

/// The one changed longest ago goes when there are more.
const MOST: usize = 24;

/// A video as it was when it was edited last.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeptEdit {
    /// Names it among the others.
    pub id: u64,
    /// When it was changed last, in seconds since 1970.
    pub changed: i64,
    /// How long it is, where that was known.
    pub seconds: Option<f64>,
    pub(crate) video: Left,
}

impl KeptEdit {
    /// Its name: the one the person gave, else its opening title, else its first
    /// file and how many follow.
    #[must_use]
    pub fn title(&self) -> String {
        let opening = || {
            self.video.joined.as_ref()?;
            self.video.edits.as_ref()?.opening_title()
        };
        let name = self.video.name.clone().or_else(opening);
        name.unwrap_or_else(|| title(&self.video.path, self.files().count() - 1))
    }

    /// A picture of the file it begins with, as it is changed.
    pub async fn picture(&self) -> Option<gdk::Paintable> {
        let edits = self.video.edits.clone().unwrap_or(Edits::NONE);
        edited_still(self.video.path.clone(), &edits, LONGEST).await
    }

    /// Whether that picture fills the screen, a wide one.
    #[must_use]
    pub fn is_covering(&self) -> bool {
        let joined = self.video.joined.as_ref();
        joined.is_some_and(Joined::is_covering)
    }

    /// Its files, in order.
    pub fn files(&self) -> impl Iterator<Item = &Path> {
        let then = self.video.joined.iter().flat_map(|joined| &joined.then);
        std::iter::once(&*self.video.path).chain(then.map(|clip| &*clip.path))
    }
}

/// The one of `kept` that the next edit to be kept takes the place of.
#[must_use]
pub fn making_way(kept: &[KeptEdit]) -> Option<&KeptEdit> {
    kept.get(MOST - 1..)?.last()
}

/// The file with them, each under its name.
pub struct KeptEdits(Option<SettingsFile>);

impl KeptEdits {
    pub fn open() -> Self {
        Self(state_file("edits.json"))
    }

    /// The one changed last comes first.
    pub fn list(&self) -> Vec<KeptEdit> {
        let values = self.0.iter().flat_map(|file| file.values().values());
        let mut list: Vec<_> = values.filter_map(read).collect();
        list.sort_by_key(|edit| std::cmp::Reverse((edit.changed, edit.id)));
        list
    }

    /// Those that another window of the program, a process of its own, keeps in
    /// the file.
    pub fn of_others(&self) -> Vec<KeptEdit> {
        let Some(file) = &self.0 else {
            return Vec::new();
        };
        let others = file.on_disk().into_iter();
        let others = others.filter(|(id, _)| !file.values().contains_key(id));
        others.filter_map(|(_, value)| read(&value)).collect()
    }

    /// Keep what `state` is now in the place of what it was. Gives its name, or
    /// nothing where there is nothing to keep of it.
    pub fn keep(&mut self, state: &EntryState) -> Option<u64> {
        if !state.is_edited() {
            if let Some(id) = state.kept {
                self.forget(id);
            }
            return None;
        }
        let now = glib::real_time();
        let id = state.kept.unwrap_or(now.unsigned_abs());
        let edit = KeptEdit {
            id,
            changed: now / 1_000_000,
            seconds: state.lasts(),
            video: Left {
                kept: Some(id),
                ..Left::of(state)
            },
        };
        let others = self.list().into_iter().filter(|other| other.id != id);
        let oldest: Vec<_> = others.skip(MOST - 1).map(|other| other.id).collect();
        match serde_json::to_value(edit) {
            Ok(value) => self.save(|values| {
                for id in oldest {
                    values.remove(&id.to_string());
                }
                values.insert(id.to_string(), value);
            }),
            Err(error) => log::warn!("the edit was not kept: {error}"),
        }
        Some(id)
    }

    /// Nothing is left of the edit `id`; its files stay.
    pub fn forget(&mut self, id: u64) {
        self.save(|values| _ = values.remove(&id.to_string()));
    }

    /// Whether what was changed last is only in this window.
    pub fn is_failing(&self) -> bool {
        self.0.as_ref().is_none_or(SettingsFile::is_failing)
    }

    fn save(&mut self, change: impl FnOnce(&mut serde_json::Map<String, Value>)) {
        if let Some(file) = &mut self.0 {
            file.save(change);
        }
    }
}

fn read(value: &Value) -> Option<KeptEdit> {
    let read = KeptEdit::deserialize(value);
    read.inspect_err(|error| log::warn!("a kept edit is not understood: {error}"))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::Queue;

    /// The next start finds each as it was changed last, and the oldest makes
    /// room.
    #[test]
    fn edits_are_kept_from_day_to_day() {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("edits.json");
        let open = || KeptEdits(Some(SettingsFile::open(path.clone())));
        let mut kept = open();
        let mut queue = Queue::default();
        let _ = queue.add(vec!["/feast.mp4".into()], None);
        let entry = queue.iter().next().expect("a video");
        assert_eq!(kept.keep(&entry.state()), None, "nothing is changed in it");
        let turned = |quarters| {
            let mut edits = Edits::NONE;
            (0..quarters).for_each(|_| edits.turn_by_quarter(true));
            Some(edits)
        };
        entry.update(|state| state.edits = turned(1));
        let id = kept.keep(&entry.state());
        entry.update(|state| (state.edits, state.kept) = (turned(2), id));
        assert_eq!(kept.keep(&entry.state()), id);
        let names = |kept: &KeptEdits| -> Vec<_> { kept.list().iter().map(|one| one.id).collect() };
        assert_eq!(names(&kept), [id.expect("a name")]);
        assert_eq!(kept.list()[0].video.edits, turned(2));

        entry.update(|state| state.kept = None);
        let goes = |kept: &KeptEdits| making_way(&kept.list()).map(|edit| edit.id);
        assert_eq!(goes(&kept), None);
        for _ in 0..MOST {
            assert!(kept.keep(&entry.state()).is_some());
        }
        assert_eq!(kept.list().len(), MOST);
        let last = names(&kept);
        assert_eq!(goes(&kept).as_ref(), last.last());
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while names(&open()) != last {
            assert!(std::time::Instant::now() < end, "it was not saved");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        kept.forget(last[0]);
        assert_eq!(names(&kept), last[1..]);
    }
}
