//! Saving the video in the editor from there, while the list goes on without
//! being seen.

use std::sync::Arc;

use big_converter_ui::{KeepAwake, notify, notify_when_away, tell};
use big_gtk_kit::hover_card::CardEvent;
use big_media_convert::{Cancel, ConvertedVideo, Error, VideoCard, VideoEntry};
use big_media_data::i18n::i18n;
use gtk::glib;
use gtk::prelude::*;
use relm4::ComponentSender;

use super::{Heard, Input, Window, too_little_room};
use crate::app::{ABOUT, SHOW_ACTION, SHOW_EDITOR_ACTION};
use crate::edits::{News, Saving as State};
use crate::kept::{KeptEdit, making_way};
use crate::pages::OpenPage;
use crate::queue::QueueEntry;
use crate::save_dialog::{Options, SaveDialog};
use crate::sidebar::{Event, Page};
use crate::to_drive::{self, Copying, Drive};

/// What the dialog over the editor asks for.
#[derive(Debug)]
pub enum SaveAct {
    /// To open over this window, the editor's.
    Open(gtk::Window),
    /// Something was done in its options or a page of them.
    Option(Event),
    /// The name was typed on.
    Typed,
    /// Save the video as it says.
    Save,
    /// The editor comes forward with it.
    Show,
    /// The drives there are now.
    Drives(Vec<Drive>),
    /// Copy the new video to this one.
    Copy(Drive),
    /// Stop copying it.
    StopCopy,
    /// It was closed.
    Closed,
}

/// The dialog, and the video on its way.
#[derive(Default)]
pub struct Saving {
    pub dialog: Option<SaveDialog>,
    /// The editor's.
    window: glib::WeakRef<gtk::Window>,
    /// The video being saved, and what it was asked to be.
    running: Option<(QueueEntry, VideoEntry)>,
    /// The one saved last, until the person was told.
    ready: Option<(QueueEntry, ConvertedVideo)>,
    /// The copy to a drive, on its way or the last one told of.
    copying: Option<Copying>,
}

impl Saving {
    /// Whether this is what is being converted.
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// Whether a new video is on its way to a drive.
    pub fn is_copying(&self) -> bool {
        self.copying.as_ref().is_some_and(Copying::is_running)
    }

    pub fn stop_copy(&self) {
        if let Some(copying) = &self.copying {
            copying.stop();
        }
    }

    /// Whether the video of `entry` is on its way.
    pub fn is_of(&self, entry: &QueueEntry) -> bool {
        self.running.as_ref().is_some_and(|(one, _)| one == entry)
    }

    /// The video the open dialog is of.
    pub fn asked(&self) -> Option<&QueueEntry> {
        self.dialog.as_ref().map(|dialog| &dialog.entry)
    }
}

impl Window {
    pub(super) fn act_on_saving(&mut self, act: SaveAct, sender: &ComponentSender<Self>) {
        match act {
            SaveAct::Open(window) => {
                self.saving.window.set(Some(&window));
                self.open_save_dialog();
            }
            SaveAct::Show => {
                if let Some(window) = self.saving.window.upgrade() {
                    window.present();
                    self.open_save_dialog();
                } else {
                    self.root.present();
                }
            }
            SaveAct::Option(Event::Card(event)) => self.move_card(event),
            SaveAct::Option(_) if self.batch.is_some() => {}
            SaveAct::Option(Event::Open(Page::Picture)) => {
                self.name_cards(sender, Heard::CardsToSave);
            }
            SaveAct::Option(Event::Open(page)) => self.open_save_page(page, &[]),
            SaveAct::Option(event) => _ = self.input.send(Input::Sidebar(event)),
            SaveAct::Typed => self.show_saving(),
            SaveAct::Save => self.save_video(sender),
            SaveAct::Drives(drives) => {
                if let Some(copying) = &mut self.saving.copying {
                    copying.drives_are(&drives);
                }
                if let Some(dialog) = &mut self.saving.dialog {
                    let to_drive = &mut dialog.made.to_drive;
                    to_drive.offer(drives, self.saving.copying.as_ref());
                }
            }
            SaveAct::Copy(drive) => self.copy_to(drive, sender),
            SaveAct::StopCopy => {
                self.saving.stop_copy();
                self.show_saving();
            }
            SaveAct::Closed => {
                self.saving.copying.take_if(|copying| !copying.is_running());
                let dialog = self.saving.dialog.take();
                // While it is copied, the editor's button leads back to the copy.
                if dialog.is_some_and(|dialog| dialog.is_ready()) && !self.saving.is_copying() {
                    self.saving.ready = None;
                }
                self.show_queue();
            }
        }
    }

    fn move_card(&mut self, event: CardEvent) {
        if let Some(dialog) = &mut self.saving.dialog {
            dialog.asking.sidebar.handle(event);
        }
    }

    /// Open the dialog for the video in the editor, or let it be.
    fn open_save_dialog(&mut self) {
        let entry = self.editing.as_ref().and_then(|(entry, _)| entry.clone());
        let is_open = self.saving.dialog.as_ref().is_some_and(SaveDialog::is_open);
        let (Some(entry), Some(window), false) = (entry, self.saving.window.upgrade(), is_open)
        else {
            return;
        };
        self.saving.dialog = Some(SaveDialog::new(
            &window,
            &self.root,
            &entry,
            &self.widgets.foot.places,
            &self.shared,
            &self.input,
        ));
        self.show_choices();
        self.show_queue();
    }

    pub(super) fn open_save_page(&mut self, page: Page, cards: &[(VideoCard, String)]) {
        let Some(window) = self.saving.window.upgrade() else {
            return;
        };
        let (input, choices) = (self.input.clone(), &self.choices);
        if let Some(dialog) = &mut self.saving.dialog {
            dialog.asking.open(&window, |place| {
                OpenPage::new(page, place, choices, cards, move |event| {
                    let _ = input.send(Input::Save(SaveAct::Option(event)));
                })
            });
        }
    }

    fn copy_to(&mut self, drive: Drive, sender: &ComponentSender<Self>) {
        let Some((_, video)) = &self.saving.ready else {
            return;
        };
        if self.saving.is_copying() {
            return;
        }
        let (video, folder) = (video.clone(), drive.folder.clone());
        let cancel = Arc::new(Cancel::default());
        let awake = KeepAwake::new(&self.front(), &i18n("Copying a video"));
        self.saving.copying = Some(Copying::new(drive, Arc::clone(&cancel), awake));
        self.show_saving();
        sender.spawn_command(move |out| {
            let report = |fraction| _ = out.send(Heard::Copying(fraction));
            let result = to_drive::copy(&video, &folder, &cancel, &report);
            let _ = out.send(Heard::Copied(result));
        });
    }

    pub(super) fn copy_got_to(&mut self, fraction: f64) {
        if let Some(copying) = &mut self.saving.copying {
            copying.got_to(fraction);
        }
        self.show_saving();
    }

    /// The copy is over. A person who closed the dialog meanwhile is told, and a
    /// window that was only kept for it goes.
    pub(super) fn copied(&mut self, result: Result<(), Error>) {
        let Some(copying) = &mut self.saving.copying else {
            return;
        };
        copying.end(result);
        if self.closes_when_done {
            if self.batch.is_none() {
                self.close();
            }
            return;
        }
        let editor = self.saving.window.upgrade();
        let window = editor.unwrap_or_else(|| self.root.clone().upcast());
        let is_told = self
            .saving
            .dialog
            .as_ref()
            .is_some_and(SaveDialog::is_ready);
        if copying.is_done() {
            let say = if is_told { notify_when_away } else { notify };
            say(&window, &copying.done(), ABOUT.app_icon, SHOW_EDITOR_ACTION);
        }
        let failure = copying.failure().filter(|_| !is_told).map(Error::to_string);
        if !is_told {
            self.saving.copying = None;
            self.saving.ready = None;
        }
        self.show_saving();
        if let Some(failure) = failure {
            if self.editing.is_none() {
                self.root.present();
            }
            tell(&window, &i18n("The video was not copied"), &failure);
        } else if self.editing.is_none() && self.batch.is_none() && !self.root.is_visible() {
            self.close();
        }
    }

    fn save_video(&mut self, sender: &ComponentSender<Self>) {
        let Some(dialog) = self.saving.dialog.as_ref().filter(|_| self.batch.is_none()) else {
            return;
        };
        let entry = dialog.entry.clone();
        let Ok(name) = dialog.asking.name(&entry.state(), &self.choices) else {
            return;
        };
        entry.update(|state| state.name = name);
        self.keep_edit(&entry);
        self.saving.ready = None;
        let asked = entry.state().asked(&self.choices);
        self.saving.running = Some((entry.clone(), asked));
        self.run(vec![entry], false, sender);
    }

    /// The video on its way, if there is one, is over. Gives its entry.
    pub(super) fn saving_over(&mut self) -> Option<QueueEntry> {
        let (entry, asked) = self.saving.running.take()?;
        let made = entry.state().made().cloned();
        if let Some(made) = made {
            self.saving.ready = Some((entry.clone(), made));
            // The video changed while it was being saved: it needs saving again.
            if entry.state().asked(&self.choices) != asked {
                entry.update(|state| state.plan(&self.choices));
            }
        }
        Some(entry)
    }

    /// Tell a person who is elsewhere how the saving of `saved` went, while the
    /// editor is open.
    pub(super) fn tell_of_saving(
        &mut self,
        saved: &QueueEntry,
        title: Option<&str>,
        went_well: bool,
    ) {
        let is_edited = matches!(&self.editing, Some((Some(entry), _)) if entry == saved);
        if let Some(window) = self.saving.window.upgrade().filter(|_| is_edited) {
            if !went_well {
                self.open_save_dialog();
            }
            if let Some(title) = title {
                notify_when_away(&window, title, ABOUT.app_icon, SHOW_EDITOR_ACTION);
            }
        } else {
            if let Some(title) = title {
                notify_when_away(&self.root, title, ABOUT.app_icon, SHOW_ACTION);
            }
            if !went_well {
                self.root.present();
            }
        }
    }

    /// Bring the open dialog and the editor up to date.
    pub(super) fn show_saving(&self) {
        let work = self.batch.as_ref().map(big_converter_ui::Batch::work);
        let running = work.filter(|_| self.saving.is_running());
        let ready = |entry: &QueueEntry| {
            let ready = self.saving.ready.as_ref();
            ready.filter(|(one, _)| one == entry).map(|(_, made)| made)
        };
        if let Some((Some(entry), _)) = &self.editing {
            let saving = match running.filter(|_| self.saving.is_of(entry)) {
                Some(work) => State::Running(work.fraction),
                None if ready(entry).is_some() => State::Ready,
                None => State::No,
            };
            let state = entry.state();
            let making_way = match state.kept {
                Some(_) => None,
                None => making_way(&self.kept.list()).map(KeptEdit::title),
            };
            (self.editor.tell)(News {
                name: state.name.clone(),
                saving,
                is_unkept: self.is_unkept,
                making_way,
            });
        }
        let Some(dialog) = &self.saving.dialog else {
            return;
        };
        if let Some(work) = running.filter(|_| self.saving.is_of(&dialog.entry)) {
            dialog.follow(work);
        } else if let Some(made) = ready(&dialog.entry) {
            dialog.offer(made, self.saving.copying.as_ref());
        } else {
            dialog.ask(&Options {
                choices: &self.choices,
                lacking: &self.lacking.as_ref().map_or_default(too_little_room),
                is_estimating: self.estimates.is_running(),
                is_busy: self.batch.is_some(),
            });
        }
    }

    /// The window the person acts in: the editor's, while it has the dialog.
    pub(super) fn front(&self) -> gtk::Window {
        let editor = self.saving.dialog.as_ref();
        let editor = editor.and_then(|_| self.saving.window.upgrade());
        editor
            .filter(|_| !self.root.is_active())
            .unwrap_or_else(|| self.root.clone().upcast())
    }

    /// Whether the editor may change a video: while the list converts none,
    /// or only one that was saved from there.
    pub(super) fn may_edit(&self) -> bool {
        self.batch.is_none() || self.saving.is_running()
    }
}
