//! The originals of videos that were converted, for a person who wants the space
//! they take.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use big_media_convert::ConvertedVideo;
use big_media_data::i18n::{i18n, ni18n};
use big_media_widgets::time::duration_hms;
use big_relm4_components::feedback::confirm::{confirm_destructive, confirm_suggested};
use big_relm4_components::text::file_size;

use crate::edits::Edits;
use crate::kept::{KeptEdit, KeptEdits};
use crate::plan::is_accepted;
use crate::queue::{EntryState, Queue, QueueEntry};
use crate::unfinished::Left;

/// An original that nothing in the queue needs any more.
pub struct Spare {
    name: String,
    /// The videos made of it.
    pub entries: Vec<QueueEntry>,
    /// What the new videos have of it, or do not.
    told: String,
    /// They have all that a person would look for.
    is_whole: bool,
}

/// The originals of `queue` whose every entry was converted and that nobody
/// asked to remove yet; `kept` are the edits that need theirs too.
pub fn spare(queue: &Queue, kept: &KeptEdits) -> Vec<Spare> {
    let mut spares: Vec<Spare> = Vec::new();
    let mut places: HashMap<PathBuf, usize> = HashMap::new();
    for entry in queue.iter() {
        let state = entry.state();
        let Some(made) = replaceable(&state) else {
            continue;
        };
        let lacks = lacks(&state, made);
        let place = *places.entry(state.path.clone()).or_insert(spares.len());
        if let Some(spare) = spares.get_mut(place) {
            if let Some(lacks) = lacks.filter(|_| spare.is_whole) {
                spare.told = lacks;
                spare.is_whole = false;
            }
            spare.entries.push(entry.clone());
            continue;
        }
        let size = file_size(made.sizes.iter().sum());
        spares.push(Spare {
            name: state.title(),
            entries: vec![entry.clone()],
            is_whole: lacks.is_none(),
            told: lacks.unwrap_or_else(|| {
                i18n("The new one has all of the video, in {size}").replace("{size}", &size)
            }),
        });
    }
    if spares.is_empty() {
        return spares;
    }
    for path in needed(queue, kept.list()) {
        if let Some(place) = places.get(&path) {
            spares[*place].entries.clear();
        }
    }
    spares.retain(|spare| !spare.entries.is_empty());
    spares
}

/// The files that the videos of `queue` and the edits in `kept` are made from,
/// but for what a new video replaces.
pub fn needed(queue: &Queue, kept: Vec<KeptEdit>) -> HashSet<PathBuf> {
    let mut over = HashSet::new();
    let mut files = HashSet::new();
    for entry in queue.iter() {
        let state = entry.state();
        let is_over = replaceable(&state).is_some();
        over.extend(state.kept.filter(|_| is_over));
        let video = Left::of(&state);
        // The file comes first; a song or what lies over it is no copy of it.
        files.extend(video.files().skip(usize::from(is_over)).map(Path::to_owned));
    }
    for edit in kept.iter().filter(|edit| !over.contains(&edit.id)) {
        files.extend(edit.video.files().map(Path::to_owned));
    }
    files
}

/// The entries of `converting` made from the same file as `entry`, just
/// converted, once none of them is at work.
pub fn over(converting: &[QueueEntry], entry: &QueueEntry) -> Vec<QueueEntry> {
    let path = entry.state().path.clone();
    let same = || converting.iter().filter(|one| one.state().path == path);
    if same().any(|one| one.state().work.is_some()) {
        return Vec::new();
    }
    let is_ready = |one: &&QueueEntry| replaceable(&one.state()).is_some();
    same().filter(is_ready).cloned().collect()
}

/// What was made of the video in `state`, while its original waits for a
/// person to decide. One made of several files is in the place of none.
fn replaceable(state: &EntryState) -> Option<&ConvertedVideo> {
    if state.joined.is_some() {
        return None;
    }
    let made = state.outcome.as_ref()?.as_ref().ok()?;
    let has_video = made.videos().next().is_some();
    (made.original.is_none() && has_video).then_some(made)
}

/// What a person would miss in `made`, of the video in `state`.
fn lacks(state: &EntryState, made: &ConvertedVideo) -> Option<String> {
    if !made.is_complete {
        return Some(i18n("Part of it may not have been read"));
    }
    if let Some(seconds) = state.only_seconds() {
        let told = i18n("The new one has only {length} of it");
        return Some(told.replace("{length}", &duration_hms(seconds)));
    }
    let edits = state.edits.as_ref();
    if edits.is_some_and(|edits| edits.crop.is_some()) {
        return Some(i18n("The new one has only a part of the picture"));
    }
    if edits.is_some_and(|edits| edits.sound_delay != 0.0) {
        return Some(i18n(
            "The new one has its sound moved, without one of its ends",
        ));
    }
    if state.music.is_some() {
        return Some(i18n("The new one has a song over the sound"));
    }
    let has_title = |edits: &Edits| !edits.titles.is_empty();
    if state.edits.as_ref().is_some_and(has_title) {
        return Some(i18n("The new one has a title over the picture"));
    }
    let has_on_top = |edits: &Edits| !edits.on_top.is_empty();
    if state.edits.as_ref().is_some_and(has_on_top) {
        return Some(i18n("The new one has something over the picture"));
    }
    let has_cover = |edits: &Edits| !edits.covers.is_empty();
    if state.edits.as_ref().is_some_and(has_cover) {
        return Some(i18n("The new one hides a part of the picture"));
    }
    let subtitles = state.source().map(|source| source.subtitles());
    let mut losses: Vec<_> = (made.losses.iter())
        .filter(|loss| !is_accepted(**loss))
        .map(|loss| loss.told(subtitles.unwrap_or_default()))
        .collect();
    losses.extend(state.smaller_picture());
    if !losses.is_empty() {
        return Some(losses.join("\n"));
    }
    (!made.replaces_source()).then(|| i18n("The new one could not be checked in full"))
}

/// Ask over `parent` which of `spares` leave, those with a whole new video
/// first, and give the chosen ones to `remove`.
pub fn ask(
    parent: &impl IsA<gtk::Widget>,
    spares: Vec<Spare>,
    permanently: bool,
    remove: impl FnOnce(Vec<QueueEntry>) + 'static,
) {
    let (heading, body) = if permanently {
        (
            i18n("Delete originals permanently?"),
            i18n("The new videos were checked. What is deleted cannot be recovered."),
        )
    } else {
        (
            i18n("Move originals to the Trash?"),
            i18n("The new videos were checked. The space is freed only when you empty the Trash."),
        )
    };
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let (whole, other): (Vec<_>, Vec<_>) = spares.into_iter().partition(|spare| spare.is_whole);
    let rows: Vec<_> = whole
        .into_iter()
        .chain(other)
        .map(|spare| {
            let check = gtk::CheckButton::builder()
                .active(spare.is_whole)
                .valign(gtk::Align::Center)
                .build();
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .title(&spare.name)
                .subtitle(&spare.told)
                .activatable_widget(&check)
                .build();
            row.add_prefix(&check);
            list.append(&row);
            (check, spare.entries)
        })
        .collect();
    let scrolled = gtk::ScrolledWindow::builder()
        .child(&list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(320)
        .build();

    let rows = Rc::new(rows);
    let ask = if permanently {
        confirm_destructive
    } else {
        confirm_suggested
    };
    let alert = ask(Some(parent), &heading, &body, "", &i18n("Cancel"), {
        let rows = Rc::clone(&rows);
        move |is_sure| {
            if is_sure {
                let chosen = rows.iter().filter(|(check, _)| check.is_active());
                remove(chosen.flat_map(|(_, entries)| entries.clone()).collect());
            }
        }
    });
    alert.set_extra_child(Some(&scrolled));
    let show_count = {
        let alert = alert.downgrade();
        let rows = Rc::downgrade(&rows);
        let shown = Cell::new(usize::MAX);
        move || {
            let (Some(alert), Some(rows)) = (alert.upgrade(), rows.upgrade()) else {
                return;
            };
            let count = rows.iter().filter(|(check, _)| check.is_active()).count();
            if shown.replace(count) == count {
                return;
            }
            let told = if permanently {
                ni18n(
                    "Delete {count} original",
                    "Delete {count} originals",
                    count as u64,
                )
            } else {
                ni18n(
                    "Move {count} original",
                    "Move {count} originals",
                    count as u64,
                )
            };
            alert.set_response_label("go", &told.replace("{count}", &count.to_string()));
            alert.set_response_enabled("go", count > 0);
        }
    };
    show_count();
    let show_count = Rc::new(show_count);
    for (check, _) in rows.iter() {
        let show_count = Rc::clone(&show_count);
        check.connect_active_notify(move |_| show_count());
    }
}
