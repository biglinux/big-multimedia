//! Changing a video of the list in the editor, and the ones begun there.

use std::path::PathBuf;

use adw::prelude::*;
use big_gtk_kit::notice::Kind;
use big_media_data::i18n::{i18n, ni18n};
use big_media_runtime::media::playlist::Gathered;
use gtk::gio;

use super::saving::SaveAct;
use super::showing::too_many;
use super::{Input, Window};
use crate::edits::{Begun, EditRequest, Edits, StartRequest};
use crate::kept::making_way;
use crate::queue::QueueEntry;
use crate::unfinished::Rest;

impl Window {
    /// Edit the video at `path`, added with `edits` where the list has none that
    /// began so and still is to be converted.
    pub(super) fn edit_from_outside(&mut self, path: PathBuf, edits: &Edits, position: f64) {
        let began_so = |entry: &QueueEntry| {
            let state = entry.state();
            state.path == path
                && state.made().is_none()
                && (*edits == Edits::NONE || state.first_edits.as_ref() == Some(edits))
        };
        let known = self.queue.iter().filter(began_so).last();
        let entry = known.or_else(|| {
            let found = Gathered {
                paths: vec![path.clone()],
                ..Gathered::default()
            };
            self.add(found, Some(edits));
            self.queue.iter().filter(began_so).last()
        });
        match entry {
            Some(entry) if self.may_edit() => self.edit(entry, position),
            // The list tells why it does not open.
            _ => self.root.present(),
        }
    }

    /// A list off screen shows what was edited and not saved, or goes.
    pub(super) fn editor_closed(&mut self) {
        let edited = self.editing.take();
        if self.root.is_visible() || self.is_at_work() {
            return;
        }
        let entry = edited.and_then(|(entry, _)| entry);
        if entry.is_some_and(|entry| entry.state().waits_edited()) {
            self.root.present();
        } else {
            self.close();
        }
    }

    pub(super) fn edit(&mut self, entry: QueueEntry, position: f64) {
        let app = self.root.application();
        let Some(app) = app.filter(|_| self.may_edit()) else {
            return;
        };
        let over = gio::Cancellable::new();
        let id = entry.id();
        let [input, save, home, closed] = std::array::from_fn(|_| self.input.clone());
        let request = EditRequest {
            video: entry.state().changes(),
            position,
            is_from_list: self.root.is_visible(),
            changed: Box::new(move |changed| {
                let _ = input.send(Input::Edited(id, Box::new(changed)));
            }),
            save: Box::new(move |window| {
                let _ = save.send(Input::Save(SaveAct::Open(window.clone())));
            }),
            home: Box::new(move || _ = home.send(Input::Start(Vec::new()))),
            closed: Box::new(move || _ = closed.send(Input::EditorClosed)),
            over: over.clone(),
        };
        self.editing = Some((Some(entry), over));
        (self.editor.edit)(&app, request);
        self.show_saving();
    }

    /// Offer the edits kept in the editor, or begin another with `files`.
    pub(super) fn start(&mut self, files: Vec<PathBuf>) {
        let app = self.root.application();
        let Some(app) = app.filter(|_| self.may_edit()) else {
            // The list tells why it does not open.
            self.root.present();
            return;
        };
        let over = gio::Cancellable::new();
        let [begun, forgotten, closed] = std::array::from_fn(|_| self.input.clone());
        let request = StartRequest {
            kept: self.kept.list(),
            files,
            is_from_list: self.root.is_visible(),
            begin: Box::new(move |begin| _ = begun.send(Input::Begin(begin))),
            forget: Box::new(move |id| _ = forgotten.send(Input::Forget(id))),
            closed: Box::new(move || _ = closed.send(Input::EditorClosed)),
            over: over.clone(),
        };
        self.editing = Some((None, over));
        (self.editor.start)(&app, request);
    }

    /// Edit what the person chose, which joins the list.
    pub(super) fn begin(&mut self, begun: Begun) {
        if !self.may_edit() {
            return;
        }
        let entry = match begun {
            Begun::Kept(id) => self.kept_entry(id),
            Begun::New(edited) => {
                let entry = self.queue.begin(*edited, &self.choices);
                if let Some(entry) = &entry {
                    self.keep_edit(entry);
                }
                entry
            }
        };
        if self.is_resumed {
            self.show_queue();
        } else {
            self.queue_changed();
        }
        if let Some(entry) = entry {
            self.edit(entry, 0.0);
        } else {
            self.root.present();
            self.say(Kind::Warn, &too_many(), None, &[]);
            self.start(Vec::new());
        }
    }

    /// The entry that goes on with the kept edit `id`.
    fn kept_entry(&mut self, id: u64) -> Option<QueueEntry> {
        let known = (self.queue.iter()).find(|entry| entry.state().kept == Some(id));
        if known.is_some() {
            return known;
        }
        let kept = self.kept.list();
        let kept = kept.into_iter().find(|kept| kept.id == id)?;
        let added = self.queue.resume(vec![kept.video]);
        let entry = self.queue.find(added.first()?.0);
        self.inspection.add(added);
        entry
    }

    /// Keep what `entry` is now for a person to go on with another day.
    pub(super) fn keep_edit(&mut self, entry: &QueueEntry) {
        let before = entry.state().kept;
        let kept = self.kept.keep(&entry.state());
        entry.update(|state| state.kept = kept);
        if kept != before {
            self.show_saving();
        }
    }

    /// Keep what the video `id` came to the editor with, its length known now.
    /// Without room it is kept once it changes: the editor tells first which
    /// edit leaves.
    pub(super) fn keep_begun(&mut self, id: u64) {
        let Some((Some(entry), _)) = &self.editing else {
            return;
        };
        let entry = entry.clone();
        let is_kept = entry.state().kept.is_some();
        if entry.id() == id
            && entry.state().is_edited()
            && (is_kept || making_way(&self.kept.list()).is_none())
        {
            self.keep_edit(&entry);
        }
    }

    /// The list takes no more changes from the editor.
    pub(super) fn stop_editing(&mut self) {
        if let Some((_, over)) = self.editing.take() {
            over.cancel();
        }
    }

    pub(super) fn stop_editing_of(&mut self, entry: &QueueEntry) {
        if matches!(&self.editing, Some((Some(edited), _)) if edited == entry) {
            self.stop_editing();
        }
    }

    /// Keep what was changed in the videos that were not converted, for when
    /// the window opens again.
    pub(super) fn keep_edited(&mut self) {
        self.unfinished.keep(&Rest::edited(&self.edited_but(&[])));
    }

    /// The videos that were changed and not converted, but for `others`.
    pub(super) fn edited_but(&self, others: &[QueueEntry]) -> Vec<QueueEntry> {
        let mut edited: Vec<_> = self.queue.iter().collect();
        edited.retain(|entry| entry.state().waits_edited() && !others.contains(entry));
        edited
    }

    /// Say which videos were changed before and are here without that.
    pub(super) fn offer_changes(&self) {
        let before = self.queue.changed_before(self.kept.list());
        let title = match &before[..] {
            [] => return,
            [(entry, _)] => {
                i18n("You changed “{name}” before").replace("{name}", &entry.state().title())
            }
            several => ni18n(
                "You changed {count} of these videos before",
                "You changed {count} of these videos before",
                several.len() as u64,
            )
            .replace("{count}", &several.len().to_string()),
        };
        let text = ni18n(
            "It is here as it is in the file.",
            "They are here as they are in the files.",
            before.len() as u64,
        );
        let again = gtk::Button::with_label(&i18n("Use My Changes"));
        let input = self.input.clone();
        again.connect_clicked(move |_| input.emit(Input::ChangeAgain));
        self.say(Kind::Accent, &title, Some(&text), &[again]);
    }
}
