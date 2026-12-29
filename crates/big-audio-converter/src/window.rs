//! The window: the queue, the options and what happens between them.

mod choices;
mod conversion;
mod listening;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use big_audio_effects::equalizer::EQ_BAND_COUNT;
use big_converter_ui::{
    Batch, Details, Inspection, KeepAwake, LevelReader, Ordering, Refusals, Search, SearchNews,
    SettingsFile, ask_to_delete, enable_action, least_window, not_deleted, show_file_information,
    tell,
};
use big_gtk_kit::file_dialog::{FileRequest, local_path, present, present_multiple};
use big_media_app::desktop::reveal_in_file_manager;
use big_media_app::files::file_name;
use big_media_convert::{
    AudioTrack, Channels, Converted, Cut, Error, Outcome, Peaks, audio_tracks,
};
use big_media_data::i18n::{i18n, ni18n};
use big_media_engines::media_files::{AUDIO_EXTENSIONS, VIDEO_EXTENSIONS};
use big_media_runtime::app::close_after_writes;
use big_media_runtime::media::playlist::{Gathered, SCAN_LIMIT, gather, is_media_file};
use big_media_widgets::time::duration_hms;
use big_relm4_components::feedback::announce::announce_from_window;
use big_relm4_components::feedback::confirm::confirm_destructive;
use gtk::{gio, glib};
use relm4::{Component, ComponentParts, ComponentSender};

use crate::choices::Choices;
use crate::conversion_details;
use crate::layout::{Widgets, add_actions, build};
use crate::pauses::PauseFinder;
use crate::player_bar::BarEvent;
use crate::preview::{Preview, Signal};
use crate::queue::{Queue, QueueEntry};
use crate::queue_view::{Shared, actions};
use crate::sidebar::{Event, Session};

/// What the window acts on.
#[derive(Debug)]
pub enum Input {
    /// Files handed over by another program, and the parts marked in them.
    Open {
        /// The local files.
        paths: Vec<PathBuf>,
        /// The parts to keep, and whether they go into one file.
        marked: Option<(Vec<Cut>, bool)>,
        /// Some file is not on this computer.
        has_remote: bool,
    },
    /// Ask for files.
    ChooseFiles,
    /// Ask for a folder with files.
    ChooseSourceFolder,
    /// The entry with this id, and what to do with it.
    Entry(EntryAct, u64),
    /// Put the first where the second is.
    Move(QueueEntry, QueueEntry),
    /// Take everything out of the queue, asking first when parts are marked.
    AskToClear,
    /// Take everything out of the queue.
    Clear,
    /// A choice was made in the sidebar.
    Sidebar(Event),
    /// Something was done on the player's panel.
    Bar(BarEvent),
    /// For [`Preview::handle`].
    Preview(Signal),
    /// The equalizer's gains, in dB.
    Equalizer([f64; EQ_BAND_COUNT]),
    /// The parts of the entry with this id.
    Parts(u64, Vec<Cut>),
    /// Take this part of the entry with this id away.
    RemovePart(u64, Cut),
    /// The file after the one heard plays next.
    PlaysNext(bool),
    /// The menu opens: name the outputs the sound can go to.
    ListOutputs,
    /// Send the sound to the output of this name.
    Output(String),
    /// Ask for the folder to save in.
    ChooseFolder,
    /// Where to save; `None` is beside each source.
    Folder(Option<PathBuf>),
    /// Sources leave once they are converted.
    RemovesOriginals(bool),
    /// Deleting does not go through the Trash.
    SkipsTrash(bool),
    /// Ask before every option goes back to its first value.
    AskToReset,
    /// Every option goes back to its first value.
    Reset,
    /// Convert the queue.
    Convert,
    /// Stop the conversion.
    Cancel,
    /// The banner's button.
    FollowUp,
    /// The file at this path goes, as the person confirmed.
    DeleteFile(PathBuf),
    /// The person closed the window. A conversion goes on without it.
    Close,
    /// The person asked the program to end.
    Quit,
    /// Stop converting, then close.
    StopAndQuit,
}

/// What may be asked of one entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryAct {
    /// Take it out of the queue.
    Remove,
    /// Show its source in the file manager.
    ShowSource,
    /// Show what was made of it in the file manager.
    ShowOutput,
    /// Tell how its conversion goes, or went.
    ShowDetails,
    /// Tell all about its file.
    Describe,
    /// Ask before its file is deleted.
    Delete,
    /// Show its waveform.
    Show,
    /// Hear it, or pause it.
    Play,
}

/// What other threads tell the window.
#[derive(Debug)]
pub enum Heard {
    /// The files that were handed over, and the parts another program marked in
    /// them.
    Found(Gathered, Option<(Vec<Cut>, bool)>),
    /// The file of the entry with this id was read.
    Inspected(u64, Result<Vec<AudioTrack>, Error>),
    /// The waveform of the entry with this id.
    Levels(u64, Result<Arc<Peaks>, Error>),
    /// What a search for pauses told.
    Pauses(Search, SearchNews),
    /// The conversion got further.
    Progress,
    /// The conversion is over.
    Finished(Vec<Outcome>),
    /// A file was deleted, or was not.
    Deleted(PathBuf, Result<(), String>),
}

/// What the banner's button does.
enum FollowUp {
    Show(PathBuf),
    TryAgain(Vec<QueueEntry>),
}

/// The window's state.
pub struct Window {
    root: adw::ApplicationWindow,
    widgets: Widgets,
    choices: Choices,
    file: SettingsFile,
    /// The marked parts are taken out. Not saved: marks do not outlive the
    /// window, and the next one's would be cut out unasked.
    removes_cuts: bool,
    joins_files: bool,
    /// The parts go into one file in the order of the source, as another
    /// program or Remove Pauses asked: so it is until the person chooses,
    /// without being saved.
    is_one_piece: bool,
    queue: Queue,
    inspection: Inspection<PathBuf, Result<Vec<AudioTrack>, Error>>,
    shared: Rc<Shared>,
    /// The entry whose sound is drawn and heard.
    active: Option<QueueEntry>,
    levels: LevelReader,
    pauses: PauseFinder,
    preview: Preview,
    /// Only what the marked parts leave is heard.
    hears_parts: bool,
    /// The source is heard without the changes.
    hears_original: bool,
    equalizer: glib::WeakRef<gtk::Window>,
    batch: Option<Batch<Converted>>,
    /// The entries it converts, in the order of its job.
    converting: Vec<QueueEntry>,
    awake: Option<KeepAwake>,
    follow_up: Option<FollowUp>,
    refusals: Refusals,
    closes_when_done: bool,
    /// Open details, and the entry they are of.
    details: Option<(QueueEntry, Details)>,
}

impl Component for Window {
    type CommandOutput = Heard;
    type Input = Input;
    type Output = ();
    type Init = ();
    type Root = adw::ApplicationWindow;
    type Widgets = ();

    fn init_root() -> Self::Root {
        least_window("Big Audio Converter")
    }

    fn init((): (), root: Self::Root, sender: ComponentSender<Self>) -> ComponentParts<Self> {
        let path = big_os_kit::settings::config_home().join("audio-converter/config.json");
        let file = SettingsFile::open(path);
        let choices = Choices::read(file.values());
        root.set_default_size(choices.window_size.0, choices.window_size.1);
        root.set_maximized(choices.is_maximized);

        let moved = sender.input_sender().clone();
        let removed = moved.clone();
        let shared = Rc::new(Shared {
            skips_trash: Cell::new(choices.skips_trash),
            ordering: Rc::new(Ordering {
                is_open: Cell::new(true),
                moved: Box::new(move |entry, target| {
                    let _ = moved.send(Input::Move(entry, target));
                }),
                removed: Box::new(move |entry| {
                    let _ = removed.send(Input::Entry(EntryAct::Remove, entry.id()));
                }),
            }),
        });
        let queue = Queue::default();
        add_actions(&root, &choices, sender.input_sender());
        let widgets = build(&root, &queue, &shared, &choices, sender.input_sender());
        let heard = sender.command_sender().clone();
        let input = sender.input_sender().clone();
        let preview = Preview::new(move |signal| _ = input.send(Input::Preview(signal)));
        root.connect_close_request({
            let input = sender.input_sender().clone();
            move |_| {
                let _ = input.send(Input::Close);
                glib::Propagation::Stop
            }
        });

        let mut model = Self {
            root,
            widgets,
            choices,
            removes_cuts: false,
            joins_files: false,
            is_one_piece: false,
            queue,
            inspection: Inspection::new(
                |path: &PathBuf, cancel| audio_tracks(path, cancel),
                move |id, tracks| {
                    let _ = heard.send(Heard::Inspected(id, tracks));
                },
            ),
            shared,
            active: None,
            levels: LevelReader::default(),
            pauses: PauseFinder::default(),
            preview,
            hears_parts: false,
            hears_original: false,
            equalizer: glib::WeakRef::new(),
            batch: None,
            converting: Vec::new(),
            awake: None,
            follow_up: None,
            refusals: Refusals::default(),
            closes_when_done: false,
            details: None,
            file,
        };
        if model.file.was_unreadable {
            model.toast(&i18n("Settings could not be read and were reset"));
        }
        model.show_choices();
        model.show_queue();
        model.show_active();
        ComponentParts { model, widgets: () }
    }

    fn update(&mut self, input: Input, sender: ComponentSender<Self>, _: &Self::Root) {
        match input {
            Input::Open {
                paths,
                marked,
                has_remote,
            } => {
                if has_remote {
                    tell(
                        &self.root,
                        &i18n("Local files only"),
                        &i18n("Some selected files are remote. Download them before adding them."),
                    );
                }
                sender.spawn_oneshot_command(move || {
                    Heard::Found(gather(paths, is_media_file), marked)
                });
            }
            Input::ChooseFiles => self.choose_files(&sender),
            Input::ChooseSourceFolder => {
                let request = FileRequest::select_folder().titled(i18n("Add a Folder"));
                let input = sender.input_sender().clone();
                present(Some(self.root.upcast_ref()), request, move |answer| {
                    let paths: Vec<_> = local_path(answer).into_iter().collect();
                    let _ = input.send(Input::Open {
                        paths,
                        marked: None,
                        has_remote: false,
                    });
                });
            }
            Input::Entry(act, id) => self.act_on(act, id, &sender),
            Input::Move(entry, target) if self.batch.is_none() => {
                self.queue.move_to(&entry, &target);
            }
            Input::Equalizer(gains) if self.batch.is_none() => {
                self.choose(|choices| choices.equalizer = gains);
            }
            Input::Move(..) | Input::Equalizer(_) => {}
            Input::AskToClear if self.queue.has_cuts() => self.ask(
                &i18n("Remove All from the List"),
                &i18n("Remove the queue entries and their edits? Source files will not be deleted."),
                &i18n("Remove All from the List"),
                Input::Clear,
                &sender,
            ),
            Input::Clear | Input::AskToClear => {
                if self.batch.is_none() {
                    self.inspection.clear();
                    self.take_out(Queue::clear, &sender);
                    self.queue_changed();
                }
            }
            Input::Sidebar(Event::Card(event)) => self.widgets.sidebar.handle(event),
            Input::Sidebar(Event::Change(change)) => self.change(change),
            Input::Sidebar(Event::Pauses(act)) => self.act_on_pauses(act, &sender),
            Input::Bar(event) => self.act_on_bar(event, &sender),
            Input::Preview(signal) => self.hear(signal, &sender),
            Input::Parts(id, cuts) => {
                let count = cuts.len();
                let told = ni18n("{count} segment", "{count} segments", count as u64);
                self.set_parts(id, |marked| *marked = cuts);
                self.announce(&told.replace("{count}", &count.to_string()));
            }
            Input::RemovePart(id, cut) => {
                self.set_parts(id, |marked| marked.retain(|other| *other != cut));
            }
            Input::PlaysNext(plays) => {
                self.choices.plays_next = plays;
                self.save();
            }
            Input::ListOutputs => self.list_outputs(),
            Input::Output(name) => self.preview.set_output(name),
            Input::ChooseFolder => self.choose_folder(&sender),
            Input::Folder(folder) => {
                self.choices.folder = folder;
                self.save();
                self.show_folder();
            }
            Input::RemovesOriginals(removes) => {
                self.choices.removes_originals = removes;
                self.save();
            }
            Input::SkipsTrash(skips) => {
                self.choices.skips_trash = skips;
                self.save();
                self.show_removal();
            }
            Input::AskToReset => self.ask(
                &i18n("Reset all settings?"),
                &i18n(
                    "Format, quality, output folder, deleting originals, segments, effects and equalizer return to their defaults. The queue and your source files are kept.",
                ),
                &i18n("Reset"),
                Input::Reset,
                &sender,
            ),
            Input::Reset => self.reset(),
            Input::Convert => self.convert(self.queue.iter().collect(), &sender),
            Input::Cancel => self.cancel(),
            Input::FollowUp => match self.follow_up.take() {
                Some(FollowUp::Show(output)) => {
                    reveal_in_file_manager(&output);
                    self.follow_up = Some(FollowUp::Show(output));
                }
                Some(FollowUp::TryAgain(entries)) => {
                    // Files taken out since then stay out.
                    let queued: HashSet<_> = self.queue.iter().map(|entry| entry.id()).collect();
                    let entries = entries.into_iter();
                    let entries = entries.filter(|entry| queued.contains(&entry.id()));
                    self.convert(entries.collect(), &sender);
                }
                None => {}
            },
            Input::DeleteFile(path) => self.delete(path, &sender),
            Input::Close if self.batch.is_some() => self.hide(),
            Input::Quit if self.batch.is_some() => self.ask(
                &i18n("Stop the conversion?"),
                &i18n(
                    "Quitting stops the conversion in progress. Files that already finished are kept.",
                ),
                &i18n("Stop and Quit"),
                Input::StopAndQuit,
                &sender,
            ),
            Input::StopAndQuit if self.batch.is_some() => {
                self.closes_when_done = true;
                self.cancel();
            }
            Input::Close | Input::Quit | Input::StopAndQuit => self.close(),
        }
    }

    fn update_cmd(&mut self, heard: Heard, sender: ComponentSender<Self>, _: &Self::Root) {
        match heard {
            Heard::Found(found, marked) => self.add(found, marked),
            Heard::Inspected(id, Ok(tracks)) => {
                let before = self.queue.len();
                self.queue.inspected(id, &tracks);
                // The quality of files with one channel is told by half its
                // rate, known once every file was read.
                if self.queue.len() != before || !self.queue.is_reading() {
                    self.show_choices();
                }
                self.show_queue();
                self.activate_first(&sender);
            }
            Heard::Levels(id, reading) => self.show_levels(id, reading),
            Heard::Pauses(search, news) => {
                if self.pauses.hear(search, news) {
                    self.mark_speech();
                }
                self.show_pauses();
            }
            Heard::Inspected(id, Err(error)) => {
                if let Some(entry) = self.queue.refused(id) {
                    let name = entry.state().title().to_owned();
                    self.refusals.add(&self.root, name, error.to_string());
                    self.show_choices();
                    self.show_queue();
                    self.activate_first(&sender);
                }
            }
            Heard::Progress => self.show_news(),
            Heard::Finished(outcomes) => self.finish(outcomes, &sender),
            Heard::Deleted(path, Ok(())) => {
                self.take_out(|queue| queue.remove_file(&path), &sender);
                self.queue_changed();
            }
            Heard::Deleted(_, Err(problem)) => {
                let (heading, body) = not_deleted(self.choices.skips_trash, &problem);
                tell(&self.root, &heading, &body);
            }
        }
    }
}

impl Window {
    fn session(&self) -> Session {
        Session {
            removes_cuts: self.removes_cuts,
            joins_files: self.joins_files,
            has_cuts: self.queue.has_cuts(),
            files: self.queue.len(),
            is_mono: match self.choices.channels {
                Some(channels) => channels == Channels::Mono,
                None => self.queue.is_mono(),
            },
        }
    }

    fn toast(&self, text: &str) {
        let toast = adw::Toast::builder().title(text).use_markup(false).build();
        self.widgets.toasts.add_toast(toast);
    }

    /// Ask before `act`, named `verb`, is sent.
    fn ask(
        &self,
        heading: &str,
        body: &str,
        verb: &str,
        act: Input,
        sender: &ComponentSender<Self>,
    ) {
        // Closing asks to go on, not to cancel what runs.
        let refusal = if matches!(act, Input::StopAndQuit) {
            i18n("Keep Converting")
        } else {
            i18n("Cancel")
        };
        let input = sender.input_sender().clone();
        confirm_destructive(
            Some(&self.root),
            heading,
            body,
            verb,
            &refusal,
            move |yes| {
                if yes {
                    let _ = input.send(act);
                }
            },
        );
    }

    fn add(&mut self, found: Gathered, marked: Option<(Vec<Cut>, bool)>) {
        if self.batch.is_some() {
            self.toast(&i18n(
                "Wait for the conversion to finish before adding files",
            ));
            return;
        }
        let named = if marked.is_some() {
            found.paths.clone()
        } else {
            Vec::new()
        };
        let (added, has_room) = self.queue.add(found.paths);
        if !has_room {
            let limit =
                i18n("The queue limit is 10,000 files. Convert this batch before adding more.");
            self.toast(&limit);
        } else if found.is_cut {
            let most = i18n("Only the first {count} files of the folder were looked at.");
            self.toast(&most.replace("{count}", &SCAN_LIMIT.to_string()));
        } else if let Some(folder) = found.empty.first() {
            let none = i18n("There is no audio or video in “{folder}”");
            self.toast(&none.replace("{folder}", &file_name(folder)));
        }
        if !added.is_empty() {
            let count = added.len();
            let told = ni18n("{count} file added", "{count} files added", count as u64);
            self.announce(&told.replace("{count}", &count.to_string()));
        }
        self.inspection.add(added);
        if let Some((cuts, join)) = marked {
            self.mark(&named, &cuts, join);
        }
        self.queue_changed();
    }

    /// Give the files at `paths` the parts another program marked in them.
    fn mark(&mut self, paths: &[PathBuf], cuts: &[Cut], join: bool) {
        let mut is_marked = false;
        for path in paths {
            let mut is_replaced = false;
            for entry in self.queue.of_file(path) {
                entry.update(|state| {
                    is_replaced |= !state.cuts.is_empty() && state.cuts != cuts;
                    state.cuts = cuts.to_vec();
                });
                is_marked = true;
            }
            if is_replaced {
                let text = i18n(
                    "“{name}” was already in the queue: the new segments replaced the ones it had",
                );
                self.toast(&text.replace("{name}", &file_name(path)));
            }
        }
        if is_marked {
            // The parts are handed over to be kept.
            self.removes_cuts = false;
            self.is_one_piece |= join;
        }
    }

    fn choose_files(&self, sender: &ComponentSender<Self>) {
        let extensions = [AUDIO_EXTENSIONS, VIDEO_EXTENSIONS].concat();
        let request = FileRequest::open_files()
            .titled(i18n("Select Audio or Video Files"))
            .offering_suffixes(i18n("Audio and Video files"), &extensions)
            .offering(i18n("All files"), &["*"]);
        let input = sender.input_sender().clone();
        present_multiple(Some(self.root.upcast_ref()), request, move |answer| {
            let files = match answer {
                Ok(files) => files,
                Err(error) => {
                    log::warn!("the files could not be selected: {error}");
                    return;
                }
            };
            let _ = input.send(opened(&files));
        });
    }

    fn act_on(&mut self, act: EntryAct, id: u64, sender: &ComponentSender<Self>) {
        let Some(entry) = self.queue.find(id) else {
            return;
        };
        match act {
            EntryAct::Show => self.activate(Some(entry), sender),
            EntryAct::Play if self.active.as_ref() == Some(&entry) => self.play_or_pause(),
            EntryAct::Play => {
                self.activate(Some(entry), sender);
                self.play();
            }
            EntryAct::Remove => {
                self.take_out(|queue| _ = queue.remove(&entry), sender);
                self.queue_changed();
            }
            EntryAct::ShowSource => reveal_in_file_manager(&entry.state().path),
            EntryAct::ShowOutput => {
                if let Some(Ok(made)) = &entry.state().outcome
                    && let Some(output) = made.outputs.first()
                {
                    reveal_in_file_manager(output);
                }
            }
            EntryAct::ShowDetails => {
                let details = conversion_details::show(&self.root, &entry);
                self.details = Some((entry, details));
            }
            EntryAct::Describe => {
                let state = entry.state();
                show_file_information(&self.root, state.path.clone(), state.seconds);
            }
            EntryAct::Delete => {
                let path = entry.state().path.clone();
                let input = sender.input_sender().clone();
                let (name, permanently) = (file_name(&path), self.choices.skips_trash);
                ask_to_delete(&self.root, &name, permanently, move || {
                    let _ = input.send(Input::DeleteFile(path));
                });
            }
        }
    }

    /// Have a screen reader say `text`, which others see.
    fn announce(&self, text: &str) {
        let priority = gtk::AccessibleAnnouncementPriority::Medium;
        announce_from_window(&self.root, text, priority);
    }

    /// Let the conversion go on without the window.
    fn hide(&mut self) {
        self.preview.pause();
        self.show_playing();
        self.root.set_visible(false);
    }

    fn close(&mut self) {
        self.preview.close_file();
        self.levels.stop();
        self.choices.is_maximized = self.root.is_maximized();
        let waveform = &self.widgets.panel.waveform_frame;
        if waveform.is_mapped() {
            self.choices.waveform_height = waveform.height();
        }
        if !self.choices.is_maximized {
            // The size it had when it was last on screen.
            self.choices.window_size = self.root.default_size();
        }
        self.save();
        close_after_writes(&self.root);
    }

    /// The queue has other files than the last conversion told of.
    fn queue_changed(&mut self) {
        self.widgets.banner.set_revealed(false);
        self.show_choices();
        self.show_queue();
    }

    /// What may be done while converting, and what waits.
    fn show_running(&mut self) {
        let is_converting = self.batch.is_some();
        let (convert, pages) = (&self.widgets.convert, &self.widgets.pages);
        self.widgets.band.hand_focus(is_converting, convert, pages);
        self.shared.ordering.is_open.set(!is_converting);
        if is_converting {
            self.widgets.sidebar.close();
            self.close_equalizer();
        }
        self.widgets.panel.set_editable(!is_converting);
        self.widgets.sidebar.widget().set_sensitive(!is_converting);
        self.widgets.destination.set_sensitive(!is_converting);
        for name in [
            "add-files",
            "add-source-folder",
            "reset-settings",
            actions::REMOVE,
            actions::DELETE,
            "edit-segments",
        ] {
            enable_action(&self.root, name, !is_converting);
        }
        enable_action(&self.root, "cancel-conversion", is_converting);
        self.widgets.band.show(self.batch.as_ref().map(Batch::work));
        self.show_details();
        self.show_convert();
    }

    fn show_convert(&self) {
        let count = self.queue.len();
        let is_converting = self.batch.is_some();
        let button = &self.widgets.convert;
        enable_action(&self.root, "clear-queue", count > 0 && !is_converting);
        enable_action(
            &self.root,
            "convert",
            count > 0 && !is_converting && !self.queue.is_reading(),
        );
        // The band over the queue cancels it.
        button.set_visible(count > 0 && !is_converting);
        let label = if self.session().is_joining(self.choices.format) {
            ni18n("Join %d file", "Join %d files", count as u64)
        } else {
            ni18n("Convert %d file", "Convert %d files", count as u64)
        };
        button.set_label(&label.replace("%d", &count.to_string()));
    }

    /// Bring open details up to date.
    fn show_details(&mut self) {
        self.details
            .take_if(|(entry, details)| !details.tell(&conversion_details::text(&entry.state())));
    }

    fn show_queue(&self) {
        let is_empty = self.queue.is_empty();
        let page = if is_empty { "empty" } else { "files" };
        self.widgets.pages.set_visible_child_name(page);
        self.widgets.acting.set_visible(!is_empty);
        self.widgets.clear.set_visible(self.queue.len() > 1);
        self.show_convert();
        self.show_summary();
    }

    /// The queue's size and length.
    fn show_summary(&self) {
        let label = &self.widgets.summary;
        let count = self.queue.len();
        let files = ni18n("{count} file", "{count} files", count as u64);
        let mut parts = vec![files.replace("{count}", &count.to_string())];
        let length = duration_hms(self.queue.seconds());
        if !length.is_empty() {
            parts.push(length);
        }
        label.set_label(&parts.join(" · "));
        label.set_visible(count > 1);
    }
}

/// Files a person picked or dropped.
pub fn opened(files: &[gio::File]) -> Input {
    let paths: Vec<_> = files.iter().filter_map(FileExt::path).collect();
    Input::Open {
        has_remote: paths.len() < files.len(),
        paths,
        marked: None,
    }
}
