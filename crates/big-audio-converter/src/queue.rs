//! The files to convert, in order.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use big_converter_ui::Log;
use big_media_components::ffmpeg::labels::media_codec_display_name;
use big_media_components::text::short_decimal_text;
use big_media_convert::{AudioTrack, Cut, Entry, Outcome, Track};
use big_media_data::i18n::{i18n, language_name, ni18n};
use big_media_engines::media_files::extension;
use big_media_widgets::time::duration_hms;
use gtk::{gio, glib};

/// Files one batch may hold.
pub const MOST_FILES: usize = 10_000;

/// What a row shows of its file.
#[derive(Debug, Default)]
pub struct EntryState {
    /// The file, or the video the track is in.
    pub path: PathBuf,
    /// The track, for one of several in a video.
    pub track: Option<Track>,
    /// Marked parts, in the order they were marked.
    pub cuts: Vec<Cut>,
    /// In seconds; 0 when unknown.
    pub seconds: f64,
    /// What the file says of its sound; `None` until it was read.
    pub sound: Option<AudioTrack>,
    /// Its sound is the one drawn and heard.
    pub is_active: bool,
    /// It is being heard.
    pub is_playing: bool,
    /// How far its conversion got, while one runs.
    pub progress: Option<f64>,
    /// What the last conversion made of it.
    pub outcome: Option<Outcome>,
    /// What FFmpeg said during the last conversion.
    pub log: Rc<Log>,
    title: String,
    /// Codec, sample rate and language.
    kind: String,
}

mod imp {
    use std::cell::{Cell, RefCell};
    use std::sync::OnceLock;

    use super::{EntryState, ObjectImpl, ObjectSubclass, glib};

    #[derive(Debug, Default)]
    pub struct QueueEntry {
        pub(super) id: Cell<u64>,
        pub(super) state: RefCell<EntryState>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for QueueEntry {
        const NAME: &'static str = "BigAudioConverterQueueEntry";
        type Type = super::QueueEntry;
    }

    impl ObjectImpl for QueueEntry {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: OnceLock<Vec<glib::subclass::Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| vec![glib::subclass::Signal::builder("changed").build()])
        }
    }
}

glib::wrapper! {
    /// A file in the queue, or one audio track of a video.
    pub struct QueueEntry(ObjectSubclass<imp::QueueEntry>);
}

impl QueueEntry {
    fn new(id: u64, state: EntryState) -> Self {
        let entry: Self = glib::Object::new();
        entry.imp().id.set(id);
        entry.imp().state.replace(state);
        entry
    }

    /// Names the entry to the inspection of its file.
    #[must_use]
    pub fn id(&self) -> u64 {
        self.imp().id.get()
    }

    /// What the row shows.
    #[must_use]
    pub fn state(&self) -> std::cell::Ref<'_, EntryState> {
        self.imp().state.borrow()
    }

    /// Change what the row shows, and tell the row.
    pub fn update(&self, change: impl FnOnce(&mut EntryState)) {
        change(&mut self.imp().state.borrow_mut());
        self.emit_by_name::<()>("changed", &[]);
    }

    /// Run `changed` after each [`Self::update`].
    pub fn connect_changed(&self, changed: impl Fn(&Self) + 'static) -> glib::SignalHandlerId {
        self.connect_local("changed", false, move |values| {
            if let Some(entry) = values.first().and_then(|value| value.get().ok()) {
                changed(&entry);
            }
            None
        })
    }
}

impl EntryState {
    fn of_file(path: PathBuf) -> Self {
        let name = path.file_name().unwrap_or(path.as_os_str());
        Self {
            title: name.to_string_lossy().into_owned(),
            path,
            ..Self::default()
        }
    }

    /// The file's name, and the track's number for one of several.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    /// "0:06 · WAV · 48 kHz · Portuguese · 2 segments".
    #[must_use]
    pub fn subtitle(&self) -> String {
        if self.sound.is_none() {
            return i18n("Inspecting audio…");
        }
        let mut length = duration_hms(self.seconds);
        if length.is_empty() {
            length = i18n("Unknown duration");
        }
        let mut parts = vec![length, self.kind.clone()];
        if !self.cuts.is_empty() {
            let count = self.cuts.len();
            let segments = ni18n("{count} segment", "{count} segments", count as u64);
            parts.push(segments.replace("{count}", &count.to_string()));
        }
        parts.join(" · ")
    }

    fn learn(&mut self, track: &AudioTrack) {
        self.seconds = track.seconds.unwrap_or(0.0);
        // A track is told apart by its codec, a file by the type it was saved as.
        let kind = match extension(&self.path) {
            Some(extension) if self.track.is_none() => extension.to_uppercase(),
            _ => media_codec_display_name(&track.codec),
        };
        let rate = f64::from(track.sample_rate) / 1000.0;
        let mut parts = vec![kind, format!("{} kHz", short_decimal_text(rate, 3))];
        parts.extend(language_name(&track.language));
        self.kind = parts.join(" · ");
        self.sound = Some(track.clone());
    }

    fn entry(&self) -> Entry {
        Entry {
            path: self.path.clone(),
            track: self.track.clone(),
            cuts: self.cuts.clone(),
        }
    }
}

/// The entries and what is known of them all.
pub struct Queue {
    entries: gio::ListStore,
    /// Entries whose file is being read, by [`QueueEntry::id`].
    pending: HashMap<u64, QueueEntry>,
    /// How many entries each file has.
    files: HashMap<PathBuf, usize>,
    next_id: u64,
    seconds: f64,
}

impl Default for Queue {
    fn default() -> Self {
        Self {
            entries: gio::ListStore::new::<QueueEntry>(),
            pending: HashMap::new(),
            files: HashMap::new(),
            next_id: 0,
            seconds: 0.0,
        }
    }
}

impl Queue {
    /// The entries, for a list to show.
    #[must_use]
    pub fn model(&self) -> &gio::ListStore {
        &self.entries
    }

    /// The entries, in order.
    pub fn iter(&self) -> impl Iterator<Item = QueueEntry> + '_ {
        self.entries.iter::<QueueEntry>().filter_map(Result::ok)
    }

    /// How many entries there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.n_items() as usize
    }

    /// Whether there is nothing to convert.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether some file is still being read.
    #[must_use]
    pub fn is_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Length of all entries together, in seconds.
    #[must_use]
    pub fn seconds(&self) -> f64 {
        self.seconds
    }

    /// Put the files at `paths` at the end, but those already here. Gives what
    /// to inspect, and whether there was room for all.
    pub fn add(&mut self, paths: Vec<PathBuf>) -> (Vec<(u64, PathBuf)>, bool) {
        let mut added = Vec::new();
        let mut has_room = true;
        for path in paths {
            if self.files.contains_key(&path) {
                continue;
            }
            if self.len() + added.len() >= MOST_FILES {
                has_room = false;
                break;
            }
            self.files.insert(path.clone(), 1);
            added.push(self.make(EntryState::of_file(path)));
        }
        self.entries.extend_from_slice(&added);
        let mut to_inspect = Vec::with_capacity(added.len());
        for entry in added {
            to_inspect.push((entry.id(), entry.state().path.clone()));
            self.pending.insert(entry.id(), entry);
        }
        (to_inspect, has_room)
    }

    fn make(&mut self, state: EntryState) -> QueueEntry {
        self.next_id += 1;
        QueueEntry::new(self.next_id, state)
    }

    /// Show the `tracks` found in the file of entry `id`: one track is the
    /// file, more take its place, each with the parts marked in it.
    pub fn inspected(&mut self, id: u64, tracks: &[AudioTrack]) {
        let Some(entry) = self.pending.remove(&id) else {
            return;
        };
        if let [track] = tracks {
            entry.update(|state| state.learn(track));
            self.seconds += entry.state().seconds;
            return;
        }
        let Some(position) = self.entries.find(&entry) else {
            return;
        };
        let (path, cuts) = {
            let state = entry.state();
            (state.path.clone(), state.cuts.clone())
        };
        let stem = path.file_stem().unwrap_or(path.as_os_str());
        let made: Vec<_> = tracks
            .iter()
            .zip(1..)
            .map(|(track, number)| {
                let mut state = EntryState::of_file(path.clone());
                let name = i18n("Track {number}").replace("{number}", &number.to_string());
                state.title = format!("{} — {name}", state.title);
                state.track = Some(Track {
                    stream: track.stream,
                    of: tracks.len(),
                    name: format!("{}-track{number}", stem.to_string_lossy()),
                });
                state.cuts.clone_from(&cuts);
                state.learn(track);
                self.seconds += state.seconds;
                self.make(state)
            })
            .collect();
        self.entries.splice(position, 1, &made);
        self.files.insert(path, made.len());
    }

    /// Take the entry whose file could not be read out, and give it back.
    pub fn refused(&mut self, id: u64) -> Option<QueueEntry> {
        let entry = self.pending.get(&id)?.clone();
        self.remove(&entry);
        Some(entry)
    }

    /// Take `entry` out; whether it was here.
    pub fn remove(&mut self, entry: &QueueEntry) -> bool {
        let Some(position) = self.entries.find(entry) else {
            return false;
        };
        self.entries.remove(position);
        self.pending.remove(&entry.id());
        let state = entry.state();
        self.seconds -= state.seconds;
        if let Some(count) = self.files.get_mut(&state.path) {
            *count -= 1;
            if *count == 0 {
                self.files.remove(&state.path);
            }
        }
        if self.is_empty() {
            self.seconds = 0.0;
        }
        true
    }

    /// Take every entry of the file at `path` out.
    pub fn remove_file(&mut self, path: &Path) {
        for entry in self.of_file(path) {
            self.remove(&entry);
        }
    }

    /// Take everything out.
    pub fn clear(&mut self) {
        self.entries.remove_all();
        self.pending.clear();
        self.files.clear();
        self.seconds = 0.0;
    }

    /// Move `entry` to where `target` is.
    pub fn move_to(&self, entry: &QueueEntry, target: &QueueEntry) {
        let (Some(from), Some(to)) = (self.entries.find(entry), self.entries.find(target)) else {
            return;
        };
        if from != to {
            self.entries.remove(from);
            self.entries.insert(to, entry);
        }
    }

    /// The entries of the file at `path`.
    #[must_use]
    pub fn of_file(&self, path: &Path) -> Vec<QueueEntry> {
        if !self.files.contains_key(path) {
            return Vec::new();
        }
        self.iter()
            .filter(|entry| entry.state().path == path)
            .collect()
    }

    /// Whether `entry` is still here.
    #[must_use]
    pub fn contains(&self, entry: &QueueEntry) -> bool {
        self.entries.find(entry).is_some()
    }

    /// The nearest entry `step` places after `entry`, or before it when
    /// negative, that can be heard; `wraps` goes on from the other end.
    #[must_use]
    pub fn neighbor(&self, entry: &QueueEntry, step: i64, wraps: bool) -> Option<QueueEntry> {
        let count = i64::from(self.entries.n_items());
        let mut position = i64::from(self.entries.find(entry)?);
        for _ in 1..count {
            position += step;
            if wraps {
                position = position.rem_euclid(count);
            }
            let position = u32::try_from(position).ok()?;
            let found = self.entries.item(position).and_downcast::<QueueEntry>()?;
            if found.state().sound.is_some() {
                return Some(found);
            }
        }
        None
    }

    /// Whether there are files, all with one channel as far as is known.
    #[must_use]
    pub fn is_mono(&self) -> bool {
        let is_mono = |entry: QueueEntry| {
            let state = entry.state();
            state
                .sound
                .as_ref()
                .is_some_and(|sound| sound.channels == 1)
        };
        !self.is_empty() && self.iter().all(is_mono)
    }

    /// Whether some entry has marked parts.
    #[must_use]
    pub fn has_cuts(&self) -> bool {
        self.iter().any(|entry| !entry.state().cuts.is_empty())
    }
}

/// `entries` as the engine takes them.
#[must_use]
pub fn to_convert(entries: &[QueueEntry]) -> Vec<Entry> {
    entries.iter().map(|entry| entry.state().entry()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(stream: u32, language: &str) -> AudioTrack {
        AudioTrack {
            stream,
            codec: "flac".into(),
            sample_rate: 44_100,
            channels: 2,
            language: language.into(),
            title: String::new(),
            seconds: Some(61.0),
            later: 0.0,
        }
    }

    fn titles(queue: &Queue) -> Vec<String> {
        queue
            .iter()
            .map(|entry| entry.state().title().to_owned())
            .collect()
    }

    fn with(names: &[&str]) -> (Queue, Vec<(u64, PathBuf)>) {
        let mut queue = Queue::default();
        let (added, _) = queue.add(names.iter().map(PathBuf::from).collect());
        (queue, added)
    }

    #[test]
    fn a_file_is_queued_once() {
        let (mut queue, added) = with(&["/a.wav", "/b.wav", "/a.wav"]);
        assert_eq!(added.len(), 2);
        assert!(queue.add(vec!["/b.wav".into()]).0.is_empty());
        queue.remove_file(Path::new("/b.wav"));
        assert_eq!(queue.add(vec!["/b.wav".into()]).0.len(), 1);
    }

    #[test]
    fn a_video_becomes_its_tracks_in_place() {
        let (mut queue, added) = with(&["/a.wav", "/film.mkv", "/b.wav"]);
        let film = added[1].0;
        let cut = Cut {
            start: 1.0,
            stop: 2.0,
        };
        for entry in queue.of_file(Path::new("/film.mkv")) {
            entry.update(|state| state.cuts.push(cut));
        }
        queue.inspected(film, &[track(1, "und"), track(2, "xx-test")]);
        assert_eq!(
            titles(&queue),
            ["a.wav", "film.mkv — Track 1", "film.mkv — Track 2", "b.wav"]
        );
        let tracks = to_convert(&queue.of_file(Path::new("/film.mkv")));
        assert_eq!(tracks[1].cuts, [cut]);
        let second = Track {
            stream: 2,
            of: 2,
            name: "film-track2".into(),
        };
        assert_eq!(tracks[1].track.as_ref(), Some(&second));
        assert_eq!(queue.seconds(), 122.0);
        queue.remove_file(Path::new("/film.mkv"));
        assert_eq!(titles(&queue), ["a.wav", "b.wav"]);
        assert_eq!(queue.seconds(), 0.0);
    }

    #[test]
    fn a_file_shows_its_length_type_and_rate() {
        let (mut queue, added) = with(&["/a.WAV"]);
        assert!(queue.is_pending());
        queue.inspected(added[0].0, &[track(0, "")]);
        assert!(!queue.is_pending());
        let entry = queue.iter().next().unwrap();
        assert_eq!(entry.state().subtitle(), "1:01 · WAV · 44.1 kHz");
        assert_eq!(to_convert(&[entry])[0].track, None);
    }

    #[test]
    fn an_answer_for_a_removed_file_is_dropped() {
        let (mut queue, added) = with(&["/a.wav", "/b.wav"]);
        queue.remove_file(Path::new("/a.wav"));
        queue.inspected(added[0].0, &[track(0, ""), track(1, "")]);
        assert!(queue.refused(added[0].0).is_none());
        assert_eq!(titles(&queue), ["b.wav"]);
    }

    #[test]
    fn an_entry_moves_to_where_it_is_dropped() {
        let (queue, _) = with(&["/a", "/b", "/c"]);
        let entries: Vec<_> = queue.iter().collect();
        queue.move_to(&entries[0], &entries[2]);
        assert_eq!(titles(&queue), ["b", "c", "a"]);
        queue.move_to(&entries[0], &entries[1]);
        assert_eq!(titles(&queue), ["a", "b", "c"]);
    }

    #[test]
    fn the_queue_has_a_limit() {
        let mut queue = Queue::default();
        let paths = (0..=MOST_FILES).map(|number| PathBuf::from(format!("/{number}")));
        let (added, has_room) = queue.add(paths.collect());
        assert_eq!(added.len(), MOST_FILES);
        assert!(!has_room);
    }
}
