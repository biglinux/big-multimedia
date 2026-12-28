//! The videos to convert, in order.

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use big_converter_ui::Log;
use big_media_convert::{
    ConvertedVideo, Crop, Error, Estimate, Loss, Music, Original, Outlook, Pace, VideoEntry,
    VideoSource,
};
use big_media_data::i18n::i18n;
use gtk::{gio, glib};

use crate::choices::Choices;
use crate::edits::{Edited, Edits, change_sound, lay_over, title};
use crate::estimates::MOST_ESTIMATED;
use crate::joined::Joined;
use crate::kept::KeptEdit;
use crate::own_choices::OwnChoices;
use crate::plan::{Fate, Plan, is_accepted, original_stays, smaller_picture};
use crate::unfinished::Left;

/// An entry by its [`QueueEntry::id`], and its files.
pub type ToRead = (u64, Vec<PathBuf>);

/// Files one batch may hold.
pub const MOST_FILES: usize = 10_000;

/// What became of a video.
pub type Outcome = Result<ConvertedVideo, Error>;

/// The picture of a video without its black borders, where it has some.
pub type Inside = Result<Option<Crop>, Error>;

/// Where a video is in the conversion that runs.
#[derive(Debug)]
pub enum Work {
    /// Others come first.
    Waiting,
    /// It is being converted, and got so far.
    Running(Pace),
}

/// What a row shows of its video.
#[derive(Debug, Default)]
pub struct EntryState {
    /// Absolute path; that of the file it begins with, where it has several.
    pub path: PathBuf,
    /// What was changed in it before it came here.
    pub edits: Option<Edits>,
    /// What more the new video shows.
    pub joined: Option<Joined>,
    /// The song heard through all of it.
    pub music: Option<Music>,
    /// The `edits` it came with.
    pub first_edits: Option<Edits>,
    /// What was chosen for it alone.
    pub own: OwnChoices,
    /// `None` until its borders were looked for.
    pub inside: Option<Inside>,
    /// They are being looked for, or were.
    pub looks_for_borders: Cell<bool>,
    /// A picture that already is as wanted is encoded too.
    pub is_forced: bool,
    /// Names it among the edits kept.
    pub kept: Option<u64>,
    /// What the person called the new video, without an extension.
    pub name: Option<String>,
    /// What its files hold, in order; none until they were read.
    sources: Vec<Arc<VideoSource>>,
    /// What the choices make of it.
    pub plan: Option<Plan>,
    /// Told by the plan, and what the engine is asked with.
    outlook: Option<Outlook>,
    /// What encoding a little of it told, and what it was asked to become then.
    estimate: Option<(VideoEntry, Result<Estimate, Error>)>,
    /// The additional options take only a stretch of it.
    has_stretch: bool,
    /// Originals leave after the conversion.
    pub removes_original: bool,
    /// Why this one would not, in words.
    keeps_original: Option<String>,
    /// Where it is while a conversion with it runs.
    pub work: Option<Work>,
    /// What the last conversion made of it.
    pub outcome: Option<Outcome>,
    /// How long that took.
    pub took: Option<Duration>,
    /// Pictures the last conversion encoded in each second, as last told.
    pub frames_per_second: Option<f64>,
    /// What FFmpeg said during the last conversion.
    pub log: Rc<Log>,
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
        const NAME: &'static str = "BigVideoConverterQueueEntry";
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
    /// A video in the queue.
    pub struct QueueEntry(ObjectSubclass<imp::QueueEntry>);
}

impl QueueEntry {
    fn new(id: u64, path: PathBuf, edits: Option<Edits>) -> Self {
        let entry: Self = glib::Object::new();
        entry.imp().id.set(id);
        entry.imp().state.replace(EntryState {
            path,
            first_edits: edits.clone(),
            edits,
            ..EntryState::default()
        });
        entry
    }

    /// Names the entry to the inspection of its file and to the window's
    /// actions.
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
    /// What the person called it, or the file's name and how many more there are.
    #[must_use]
    pub fn title(&self) -> String {
        let more = self.joined.as_ref().map_or(0, |joined| joined.then.len());
        let name = self.name.clone().or_else(|| self.opening_title());
        name.unwrap_or_else(|| title(&self.path, more))
    }

    /// What the new video is called without a name of its own.
    #[must_use]
    pub fn own_name(&self) -> String {
        self.opening_title().unwrap_or_else(|| {
            let stem = self.path.file_stem().unwrap_or_default();
            stem.to_string_lossy().into_owned()
        })
    }

    /// The words a video of several files opens with, which name it.
    fn opening_title(&self) -> Option<String> {
        self.joined.as_ref()?;
        self.edits.as_ref()?.opening_title()
    }

    /// What the new video is called, without what tells it from other files.
    #[must_use]
    pub fn name_or_own(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.own_name())
    }

    /// What the file it begins with holds; `None` until it was read.
    #[must_use]
    pub fn source(&self) -> Option<&Arc<VideoSource>> {
        self.sources.first()
    }

    /// The bytes of all its files, as far as they were read.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.sources.iter().map(|source| source.bytes()).sum()
    }

    /// How long its file lasts or, where it has several, what it shows of them.
    #[must_use]
    pub fn seconds(&self) -> Option<f64> {
        if self.joined.is_some() {
            self.outlook.as_ref()?.seconds
        } else {
            self.source()?.seconds()
        }
    }

    /// How long the new video is, as far as that is known.
    #[must_use]
    pub fn lasts(&self) -> Option<f64> {
        let outlook = self.outlook.as_ref();
        outlook
            .and_then(|outlook| outlook.seconds)
            .or_else(|| self.source()?.seconds())
    }

    /// Its files, in order.
    pub fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        let then = self.joined.iter().flat_map(|joined| &joined.then);
        std::iter::once(&self.path).chain(then.map(|then| &then.path))
    }

    /// The video as `choices` and its own changes ask for it.
    #[must_use]
    pub fn asked(&self, choices: &Choices) -> VideoEntry {
        let output = self.own.over(choices).output(self.is_forced);
        let mut video = VideoEntry::new(self.path.clone(), output);
        let name = self.name.clone().or_else(|| self.opening_title());
        video.output.name = name.map(PathBuf::from);
        let edits = &self.edits.clone().unwrap_or(Edits::NONE);
        edits.apply(&mut video.clip);
        if let Some(joined) = &self.joined {
            joined.apply(&mut video, edits, &self.sources);
        }
        video.music.clone_from(&self.music);
        let inside = self.inside.as_ref().and_then(|inside| inside.as_ref().ok());
        self.own.apply(&mut video, inside.copied().flatten());
        let then = self.joined.iter().flat_map(|joined| &joined.then);
        let all = std::iter::once(edits).chain(then.map(|then| &then.edits));
        change_sound(&mut video, all.clone());
        lay_over(&mut video, self.source().map(Arc::as_ref), all);
        if let Some(outlook) = &self.outlook {
            video.accepted = accepted(outlook);
        }
        video
    }

    /// All that is changed in its picture, sound and length, whether it came so
    /// or was asked for here.
    #[must_use]
    pub fn changes(&self) -> Edited {
        let mut edits = self.edits.clone().unwrap_or(Edits::NONE);
        if self.joined.is_none() {
            (edits.turn, edits.is_mirrored) = self.own.turned(self.edits.as_ref());
            if let Some(left_out) = &self.own.left_out {
                edits.left_out.clone_from(left_out);
            }
            if self.own.is_trimmed
                && let Some(Ok(inside)) = self.inside
            {
                edits.crop = edits.crop.or(inside);
            }
        }
        Edited {
            path: self.path.clone(),
            edits,
            joined: self.joined.clone(),
            music: self.music.clone(),
            sources: self.sources.clone(),
        }
    }

    /// Take `changed` in the place of [`Self::changes`].
    fn change(&mut self, changed: Edited) {
        self.own.turn = None;
        self.own.is_trimmed = false;
        self.own.left_out = None;
        if self.path != changed.path {
            // What was found in the other file.
            self.inside = None;
            self.looks_for_borders.set(false);
            self.path = changed.path;
        }
        self.edits = Some(changed.edits).filter(|edits| *edits != Edits::NONE);
        self.joined = changed.joined;
        self.music = changed.music;
        if !changed.sources.is_empty() {
            self.sources = changed.sources;
        }
    }

    /// Whether a person changed something in it outside the list.
    #[must_use]
    pub fn is_edited(&self) -> bool {
        self.edits.is_some() || self.joined.is_some() || self.music.is_some()
    }

    /// What the last conversion made of it, if it went well.
    #[must_use]
    pub fn made(&self) -> Option<&ConvertedVideo> {
        self.outcome.as_ref()?.as_ref().ok()
    }

    /// Whether what a person changed in it is still to be converted.
    #[must_use]
    pub fn waits_edited(&self) -> bool {
        self.is_edited() && self.made().is_none()
    }

    /// Work out what `choices` make of it, forgetting what was made of it.
    pub fn plan(&mut self, choices: &Choices) {
        self.outcome = None;
        let Some(source) = self.source().cloned() else {
            return;
        };
        let asked = self.asked(choices);
        let outlook = asked.outlook(&self.sources);
        let sized = sized(asked.clone());
        self.estimate = self.estimate.take().filter(|(of, _)| *of == sized);
        let is_changed = self.edits.as_ref().is_some_and(Edits::has_changes)
            || self.music.is_some()
            || self.own != OwnChoices::default();
        let mut plan = Plan::new(&source, &asked, is_changed, &outlook, self.estimate());
        if let Some(Err(problem)) = &self.inside
            && self.is_trimmed()
        {
            let told = i18n("Its black borders could not be found: {problem}");
            let told = told.replace("{problem}", &problem.to_string());
            plan.warnings.push(told);
        }
        self.removes_original = choices.removes_originals;
        let is_made = |outlook: &&Outlook| !outlook.is_same || self.is_forced;
        self.keeps_original = outlook.as_ref().ok().filter(is_made).and_then(|outlook| {
            let mut asked = asked;
            asked.accepted = accepted(outlook);
            let stays = asked.reason_to_stay(&outlook.losses, &source).is_some();
            stays.then(|| original_stays(&asked, outlook, &source))
        });
        self.plan = Some(plan);
        self.outlook = outlook.ok();
        self.has_stretch = choices.options.has_stretch();
    }

    /// Take what `estimate` says of it, asked for as `of`.
    pub fn estimated(
        &mut self,
        of: VideoEntry,
        estimate: Result<Estimate, Error>,
        choices: &Choices,
    ) {
        self.estimate = Some((of, estimate));
        self.plan(choices);
    }

    /// About what it takes as it is asked for, once a little of it was encoded.
    #[must_use]
    pub fn estimate(&self) -> Option<&Result<Estimate, Error>> {
        self.estimate.as_ref().map(|(_, estimate)| estimate)
    }

    /// Whether Convert encodes its picture, whose size and time only an
    /// estimate tells.
    #[must_use]
    pub fn is_encoded(&self) -> bool {
        let outlook = self.outlook.as_ref();
        let has_new_picture = outlook.is_some_and(|outlook| outlook.picture.is_some());
        self.fate() == Some(Fate::Converts) && has_new_picture
    }

    /// About how many seconds encoding its picture takes, once that can be told.
    #[must_use]
    pub fn takes(&self) -> Option<f64> {
        if !self.is_encoded() {
            return (self.fate() != Some(Fate::Stays)).then_some(0.0);
        }
        self.estimate()?
            .as_ref()
            .ok()
            .map(|estimate| estimate.takes)
    }

    fn is_trimmed(&self) -> bool {
        self.own.is_trimmed && self.joined.is_none()
    }

    /// Whether its borders go, once they are found.
    #[must_use]
    pub fn waits_for_borders(&self) -> bool {
        self.is_trimmed() && self.inside.is_none()
    }

    /// What Convert does with it now; `None` until its file was read, and once
    /// a conversion with it is over.
    #[must_use]
    pub fn fate(&self) -> Option<Fate> {
        let plan = self.plan.as_ref().filter(|_| self.outcome.is_none());
        plan.map(|plan| plan.fate)
    }

    /// Its conversion is over. One that was cancelled may start again.
    pub fn finish(&mut self, outcome: Outcome) {
        if let Some(Work::Running(pace)) = self.work.take() {
            self.took = Some(pace.elapsed());
        }
        self.outcome = Some(outcome).filter(|outcome| *outcome != Err(Error::Cancelled));
    }

    /// Whether it was not converted for want of room.
    #[must_use]
    pub fn lacked_room(&self) -> bool {
        let outcome = self.outcome.as_ref();
        outcome.is_some_and(|outcome| match outcome {
            Err(Error::Failed { lacks_room, .. }) => *lacks_room,
            Ok(_) | Err(Error::Cancelled) => false,
        })
    }

    /// What became of its file once it was converted, where it was to leave.
    #[must_use]
    pub fn original(&self) -> Option<&Original> {
        self.outcome.as_ref()?.as_ref().ok()?.original.as_ref()
    }

    /// Whether its file left once it was converted.
    #[must_use]
    pub fn is_gone(&self) -> bool {
        self.original().is_some_and(|original| !original.is_kept)
    }

    /// How much smaller the new picture is, in words.
    #[must_use]
    pub fn smaller_picture(&self) -> Option<String> {
        let mut size = self.outlook.as_ref()?.picture?.size;
        if let Some(Ok(estimate)) = self.estimate() {
            size = estimate.smaller.unwrap_or(size);
        }
        smaller_picture(self.source()?, size)
    }

    /// How long the new video lasts, when it is not all of the video.
    #[must_use]
    pub fn only_seconds(&self) -> Option<f64> {
        let outlook = self.outlook.as_ref()?;
        let has_cuts = |edits: &Edits| !edits.cuts.is_empty();
        let is_cut = self.has_stretch || self.edits.as_ref().is_some_and(has_cuts);
        outlook.seconds.filter(|_| is_cut)
    }

    /// What becomes of it, where it can become what was asked.
    #[must_use]
    pub fn outlook(&self) -> Option<&Outlook> {
        self.outlook.as_ref()
    }

    /// Why its original stays though the others leave.
    #[must_use]
    pub fn stays(&self) -> Option<&String> {
        let stays = self.keeps_original.as_ref();
        stays.filter(|_| self.removes_original)
    }

    /// How many subtitles become files.
    #[must_use]
    pub fn subtitle_files(&self) -> usize {
        self.outlook
            .as_ref()
            .map_or(0, |outlook| outlook.subtitle_files)
    }

    /// About the bytes of the new video and the seconds it takes to make,
    /// once both can be told.
    #[must_use]
    pub fn comes_to(&self) -> Option<(u64, f64)> {
        let outlook = self.outlook.as_ref()?;
        let estimate = self.estimate().and_then(|estimate| estimate.as_ref().ok());
        let bytes = outlook.bytes.or(estimate.map(|estimate| estimate.bytes))?;
        let has_new_picture = outlook.picture.is_some();
        Some((
            bytes,
            if has_new_picture {
                estimate?.takes
            } else {
                0.0
            },
        ))
    }

    /// About the size of the new video, where its picture is copied.
    #[must_use]
    pub fn copied_bytes(&self) -> Option<u64> {
        self.outlook.as_ref()?.bytes
    }
}

/// What the window agrees to lose for the person.
fn accepted(outlook: &Outlook) -> BTreeSet<Loss> {
    let losses = outlook.losses.iter().copied();
    losses.filter(|loss| is_accepted(*loss)).collect()
}

/// `video` without what changes neither the size nor the time of its conversion.
fn sized(mut video: VideoEntry) -> VideoEntry {
    video.output.folder = None;
    video.output.name = None;
    video.accepted.clear();
    video
}

/// The entries and what is known of them all.
pub struct Queue {
    entries: gio::ListStore,
    /// Entries whose files are being read, by [`QueueEntry::id`].
    pending: HashMap<u64, QueueEntry>,
    /// The files that are a video of the list by themselves.
    files: HashSet<PathBuf>,
    next_id: u64,
}

impl Default for Queue {
    fn default() -> Self {
        Self {
            entries: gio::ListStore::new::<QueueEntry>(),
            pending: HashMap::new(),
            files: HashSet::new(),
            next_id: 0,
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

    /// Whether it holds no video.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether something of a video that Convert takes is not known yet.
    #[must_use]
    pub fn is_pending(&self) -> bool {
        !self.pending.is_empty() || self.iter().any(|entry| entry.state().waits_for_borders())
    }

    /// Put the files at `paths` at the end, but those already here: changed as
    /// `edits` say, or at all when nothing says. Gives what to inspect, and
    /// whether there was room for all.
    pub fn add(&mut self, paths: Vec<PathBuf>, edits: Option<&Edits>) -> (Vec<ToRead>, bool) {
        let edits = edits.filter(|edits| **edits != Edits::NONE);
        let mut added = Vec::new();
        let mut has_room = true;
        for path in paths {
            let is_new = self.files.insert(path.clone());
            if !is_new && (edits.is_none() || self.holds(&path, edits)) {
                continue;
            }
            if self.len() + added.len() >= MOST_FILES {
                if is_new {
                    self.files.remove(&path);
                }
                has_room = false;
                break;
            }
            self.next_id += 1;
            added.push(QueueEntry::new(self.next_id, path, edits.cloned()));
        }
        (self.extend(added), has_room)
    }

    /// Put `edited`, a video that was put together outside, at the end; one
    /// with nothing changed only where it is not here yet. Gives its entry, or
    /// nothing where there is no room.
    pub fn begin(&mut self, edited: Edited, choices: &Choices) -> Option<QueueEntry> {
        let is_known = |entry: &QueueEntry| {
            let state = entry.state();
            state.outcome.is_none() && state.changes().is_same(&edited)
        };
        if let Some(entry) = self.iter().find(is_known) {
            return Some(entry);
        }
        if self.len() >= MOST_FILES {
            return None;
        }
        self.next_id += 1;
        if edited.joined.is_none() {
            self.files.insert(edited.path.clone());
        }
        let entry = QueueEntry::new(self.next_id, edited.path.clone(), None);
        self.entries.append(&entry);
        self.change(&entry, edited, choices);
        Some(entry)
    }

    /// Put `left`, of an earlier day, at the end, as far as there is room. Gives
    /// what to inspect.
    pub fn resume(&mut self, left: Vec<Left>) -> Vec<ToRead> {
        let room = MOST_FILES - self.len();
        let entries = left.into_iter().take(room).map(|left| {
            self.next_id += 1;
            if left.joined.is_none() {
                self.files.insert(left.path.clone());
            }
            let entry = QueueEntry::new(self.next_id, left.path, left.edits);
            entry.update(|state| {
                state.joined = left.joined;
                state.music = left.music;
                state.own = left.own;
                state.is_forced = left.is_forced;
                state.kept = left.kept;
                state.name = left.name;
            });
            entry
        });
        let entries = entries.collect();
        self.extend(entries)
    }

    /// Those that came here as they are in their files, though one of `kept`
    /// says how the same video was changed before; each with the first that does.
    pub fn changed_before(&self, kept: Vec<KeptEdit>) -> Vec<(QueueEntry, KeptEdit)> {
        let mut by_path = HashMap::new();
        for edit in kept {
            if edit.video.joined.is_none() {
                by_path.entry(edit.video.path.clone()).or_insert(edit);
            }
        }
        let untouched = self.iter().filter(|entry| {
            let state = entry.state();
            state.kept.is_none()
                && !state.is_edited()
                && state.own == OwnChoices::default()
                && state.outcome.is_none()
                && state.work.is_none()
        });
        let found = untouched.filter_map(|entry| {
            let edit = by_path.remove(&entry.state().path)?;
            Some((entry, edit))
        });
        found.collect()
    }

    /// The video of `entry` as it was changed in `edit`.
    pub fn change_again(entry: &QueueEntry, edit: KeptEdit, choices: &Choices) {
        let video = edit.video;
        entry.update(|state| {
            state.edits = video.edits;
            state.music = video.music;
            state.own = video.own;
            state.kept = Some(edit.id);
            state.name = video.name;
            state.plan(choices);
        });
    }

    fn extend(&mut self, added: Vec<QueueEntry>) -> Vec<ToRead> {
        self.entries.extend_from_slice(&added);
        let to_inspect = added.into_iter().map(|entry| {
            let named = (entry.id(), entry.state().paths().cloned().collect());
            self.pending.insert(entry.id(), entry);
            named
        });
        to_inspect.collect()
    }

    fn holds(&self, path: &Path, edits: Option<&Edits>) -> bool {
        self.iter().any(|entry| {
            let state = entry.state();
            state.path == path
                && state.joined.is_none()
                && state.music.is_none()
                && state.edits.as_ref() == edits
        })
    }

    /// The entry `id` holds `sources`, of which `choices` make something.
    pub fn inspected(&mut self, id: u64, sources: Vec<VideoSource>, choices: &Choices) {
        if let Some(entry) = self.pending.remove(&id) {
            entry.update(|state| {
                state.sources = sources.into_iter().map(Arc::new).collect();
                state.plan(choices);
            });
        }
    }

    /// Take `changed` in the place of what `entry` was.
    pub fn change(&mut self, entry: &QueueEntry, changed: Edited, choices: &Choices) {
        if !changed.sources.is_empty() {
            self.pending.remove(&entry.id());
        }
        let own_file = |entry: &QueueEntry| {
            let state = entry.state();
            state.joined.is_none().then(|| state.path.clone())
        };
        let before = own_file(entry);
        entry.update(|state| {
            state.change(changed);
            state.plan(choices);
        });
        if own_file(entry) != before {
            self.files = self.iter().filter_map(|entry| own_file(&entry)).collect();
        }
    }

    /// Take the entry whose file could not be read out, and give it back.
    pub fn refused(&mut self, id: u64) -> Option<QueueEntry> {
        let entry = self.pending.get(&id)?.clone();
        self.remove(&entry);
        Some(entry)
    }

    /// Take `entry` out.
    pub fn remove(&mut self, entry: &QueueEntry) {
        if let Some(position) = self.entries.find(entry) {
            self.entries.remove(position);
            self.pending.remove(&entry.id());
            let state = entry.state();
            let is_alone = |other: &QueueEntry| {
                let other = other.state();
                other.joined.is_none() && other.path == state.path
            };
            if state.joined.is_none() && !self.iter().any(|other| is_alone(&other)) {
                self.files.remove(&state.path);
            }
        }
    }

    /// Take everything out.
    pub fn clear(&mut self) {
        self.entries.remove_all();
        self.pending.clear();
        self.files.clear();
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

    /// Work out what `choices` make of every video. One whose file left with
    /// its conversion leaves the queue.
    pub fn plan(&mut self, choices: &Choices) {
        let gone: Vec<_> = self
            .iter()
            .filter(|entry| entry.state().is_gone())
            .collect();
        for entry in &gone {
            self.remove(entry);
        }
        for entry in self.iter() {
            entry.update(|state| state.plan(choices));
        }
    }

    /// The entry with this [`QueueEntry::id`].
    #[must_use]
    pub fn find(&self, id: u64) -> Option<QueueEntry> {
        self.iter().find(|entry| entry.id() == id)
    }

    /// The videos to estimate and how `choices` ask for them: `awaited`, then
    /// the first that are encoded.
    #[must_use]
    pub fn to_estimate(
        &self,
        choices: &Choices,
        awaited: Option<&QueueEntry>,
    ) -> Vec<(QueueEntry, VideoEntry)> {
        let others = self.iter().filter(|entry| Some(entry) != awaited);
        let encoded =
            (awaited.cloned().into_iter().chain(others)).filter(|entry| entry.state().is_encoded());
        let unknown = encoded
            .take(MOST_ESTIMATED)
            .filter(|entry| entry.state().estimate().is_none());
        unknown
            .map(|entry| {
                let video = sized(entry.state().asked(choices));
                (entry, video)
            })
            .collect()
    }

    /// The videos but `entry` that were read and not converted.
    #[must_use]
    pub fn others_to_convert(&self, entry: &QueueEntry) -> Vec<QueueEntry> {
        let others = self.iter().filter(|other| other != entry);
        others
            .filter(|other| other.state().fate().is_some())
            .collect()
    }

    /// What Convert takes: the videos it does something with or, where none
    /// was converted and every one stays as it is, those, to be encoded all the
    /// same.
    #[must_use]
    pub fn to_convert(&self) -> ToConvert {
        let with = |wanted: &dyn Fn(Fate) -> bool| -> Vec<_> {
            self.iter()
                .filter(|entry| entry.state().fate().is_some_and(wanted))
                .collect()
        };
        let entries = with(&|fate| matches!(fate, Fate::Converts | Fate::IsCopied));
        if !entries.is_empty() {
            return ToConvert {
                entries,
                is_forced: false,
            };
        }
        let is_done = |entry: QueueEntry| entry.state().made().is_some();
        let entries = if self.iter().any(is_done) {
            Vec::new()
        } else {
            with(&|fate| fate == Fate::Stays)
        };
        ToConvert {
            is_forced: !entries.is_empty(),
            entries,
        }
    }
}

/// What Convert takes from the queue.
pub struct ToConvert {
    /// The videos, in order.
    pub entries: Vec<QueueEntry>,
    /// They already are as wanted.
    pub is_forced: bool,
}

#[cfg(test)]
mod tests {
    use big_media_convert::{Cut, Fill};

    use super::*;
    use crate::joined::{JoinedClip, Shape};

    fn titles(queue: &Queue) -> Vec<String> {
        queue.iter().map(|entry| entry.state().title()).collect()
    }

    fn with(names: &[&str]) -> (Queue, Vec<ToRead>) {
        let mut queue = Queue::default();
        let (added, _) = queue.add(names.iter().map(PathBuf::from).collect(), None);
        (queue, added)
    }

    #[test]
    fn a_video_is_queued_once() {
        let (mut queue, added) = with(&["/a.mp4", "/b.mp4", "/a.mp4"]);
        assert_eq!(added.len(), 2);
        assert!(queue.is_pending());
        let refused = queue.refused(added[1].0).unwrap();
        assert_eq!(refused.state().title(), "b.mp4");
        assert!(queue.refused(added[1].0).is_none());
        assert_eq!(queue.add(vec!["/b.mp4".into()], None).0.len(), 1);
    }

    /// One recording gives several new videos, each with parts of its own.
    #[test]
    fn a_video_is_queued_once_for_each_edit() {
        let (mut queue, _) = with(&["/a.mp4"]);
        let kept = |stop| Edits {
            cuts: vec![Cut { start: 0.0, stop }],
            ..Edits::NONE
        };
        let mut add = |edits: Option<Edits>| {
            let (added, _) = queue.add(vec!["/a.mp4".into()], edits.as_ref());
            added.len()
        };
        assert_eq!([add(Some(kept(1.0))), add(Some(kept(2.0)))], [1, 1]);
        assert_eq!([add(Some(kept(1.0))), add(None)], [0, 0]);
        assert_eq!(add(Some(Edits::NONE)), 0, "the whole video is here");
        let first = queue.iter().next().expect("the whole video");
        queue.remove(&first);
        let (added, _) = queue.add(vec!["/a.mp4".into()], None);
        assert!(added.is_empty(), "its parts are still here");
    }

    /// What a video is joined to is another video, whose files may be converted by
    /// themselves too.
    #[test]
    fn a_video_joined_to_others_leaves_its_place() {
        let (mut queue, _) = with(&["/a.mp4"]);
        let entry = queue.iter().next().expect("a video");
        let changed = Edited {
            joined: Some(Joined {
                shape: Shape::Wide,
                fill: Fill::Whole,
                then: vec![JoinedClip {
                    path: "/b.jpg".into(),
                    edits: Edits::NONE,
                    fill: Fill::Whole,
                }],
            }),
            ..entry.state().changes()
        };
        let choices = Choices::default();
        queue.change(&entry, changed.clone(), &choices);
        assert!(entry.state().is_edited());
        let mut add = |path: &str| queue.add(vec![path.into()], None).0.len();
        assert_eq!([add("/a.mp4"), add("/a.mp4")], [1, 0]);
        let turned = Edited {
            path: "/b.jpg".into(),
            joined: None,
            ..changed
        };
        queue.change(&entry, turned, &choices);
        assert_eq!(titles(&queue), ["b.jpg", "a.mp4"]);
        assert!(queue.add(vec!["/b.jpg".into()], None).0.is_empty());
    }

    /// What was left out in the list goes to the editor, and what comes back from
    /// there is what stays behind.
    #[test]
    fn left_out_tracks_go_and_come_back() {
        let (mut queue, _) = with(&["/a.mkv"]);
        let entry = queue.iter().next().expect("a video");
        let choices = Choices::default();
        entry.update(|state| state.own.left_out = Some([1, 3].into()));
        let left_out = || entry.state().asked(&choices).clip.left_out;
        assert_eq!(left_out(), [1, 3].into());
        let mut changed = entry.state().changes();
        assert_eq!(changed.edits.left_out, [1, 3].into());
        changed.edits.left_out = [2, 3].into();
        queue.change(&entry, changed, &choices);
        assert_eq!(left_out(), [2, 3].into());
    }

    #[test]
    fn a_video_moves_to_where_it_is_dropped() {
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
        let (added, has_room) = queue.add(paths.collect(), None);
        assert_eq!(added.len(), MOST_FILES);
        assert!(!has_room);
    }
}
