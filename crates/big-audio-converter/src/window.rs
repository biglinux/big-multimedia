//! The window: the queue, the options and what happens between them.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use big_audio_effects::equalizer::EQ_BAND_COUNT;
use big_converter_ui::segment_editor::{self, Edited};
use big_converter_ui::waveform::{self, Asked};
use big_converter_ui::{
    Batch, Details, Inspection, KeepAwake, LevelReader, Log, Ordering, PauseAct, Refusals, Search,
    SearchNews, SettingsFile, enable_action, least_window, not_deleted, notify_when_away,
    originals_told, show_file_information, tell,
};
use big_gtk_kit::file_dialog::{FileRequest, local_path, present, present_multiple};
use big_media_app::desktop::reveal_in_file_manager;
use big_media_app::files::{abbreviate_home, file_name};
use big_media_convert::{
    AudioTrack, Call, Channels, Converted, Cut, Effects, Error, News, Outcome, Pace, Peaks,
    Running, audio_tracks, between,
};
use big_media_data::i18n::{i18n, ni18n};
use big_media_engines::media_files::{AUDIO_EXTENSIONS, VIDEO_EXTENSIONS};
use big_media_engines::url::path_text;
use big_media_runtime::app::close_after_writes;
use big_media_runtime::audio_effects::present_equalizer;
use big_media_runtime::media::playlist::{Gathered, SCAN_LIMIT, gather, is_media_file, take_away};
use big_media_widgets::time::duration_hms;
use big_relm4_components::feedback::announce::announce_from_window;
use big_relm4_components::feedback::confirm::confirm_destructive;
use gtk::{gio, glib};
use relm4::{Component, ComponentParts, ComponentSender};

use crate::app::{ABOUT, SHOW_ACTION};
use crate::choices::Choices;
use crate::conversion_details;
use crate::layout::{Parts, add_actions, build};
use crate::pauses::{Before, PauseFinder};
use crate::player_bar::BarEvent;
use crate::preview::{self, Preview, Signal};
use crate::queue::{Queue, QueueEntry, to_convert};
use crate::queue_view::{Shared, actions};
use crate::sidebar::{Change, Event, Session};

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
    parts: Parts,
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
        let parts = build(&root, &queue, &shared, &choices, sender.input_sender());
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
            parts,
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
                &i18n("Clear Queue"),
                &i18n("Remove the queue entries and their edits? Source files will not be deleted."),
                &i18n("Clear Queue"),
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
            Input::Sidebar(Event::Card(event)) => self.parts.sidebar.handle(event),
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

    /// The choices as they apply now.
    fn applied(&self) -> Choices {
        let mut choices = self.choices.clone();
        if self.is_one_piece {
            choices.in_marked_order = false;
            choices.joins_cuts = true;
        }
        choices
    }

    fn save(&mut self) {
        self.file.save(|values| self.choices.write(values));
    }

    fn toast(&self, text: &str) {
        let toast = adw::Toast::builder().title(text).use_markup(false).build();
        self.parts.toasts.add_toast(toast);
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

    fn choose_folder(&self, sender: &ComponentSender<Self>) {
        let mut request = FileRequest::select_folder().titled(i18n("Choose Output Folder"));
        if let Some(folder) = &self.choices.folder {
            request = request.starting_in(folder);
        }
        let input = sender.input_sender().clone();
        // Without an answer the files go where they went.
        let folder = self.choices.folder.clone();
        present(Some(self.root.upcast_ref()), request, move |answer| {
            let _ = input.send(Input::Folder(local_path(answer).or(folder)));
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
            EntryAct::Delete => self.ask_to_delete(&entry, sender),
        }
    }

    fn ask_to_delete(&self, entry: &QueueEntry, sender: &ComponentSender<Self>) {
        let path = entry.state().path.clone();
        let (heading, body, verb) = if self.choices.skips_trash {
            (
                i18n("Delete File Permanently?"),
                i18n(
                    "'{name}' will be deleted without going to the Trash and cannot be recovered. All of its tracks will be removed from the queue.",
                ),
                i18n("Delete Permanently"),
            )
        } else {
            (
                i18n("Move File to Trash?"),
                i18n("Move '{name}' to Trash? All of its tracks will be removed from the queue."),
                i18n("Move to Trash"),
            )
        };
        let body = body.replace("{name}", &file_name(&path));
        self.ask(&heading, &body, &verb, Input::DeleteFile(path), sender);
    }

    fn delete(&self, path: PathBuf, sender: &ComponentSender<Self>) {
        if self.batch.is_some() {
            return;
        }
        let permanently = self.choices.skips_trash;
        let heard = sender.command_sender().clone();
        // A drive may take long to answer.
        std::thread::spawn(move || {
            let deleted = take_away(&path, permanently).map_err(|error| error.to_string());
            let _ = heard.send(Heard::Deleted(path, deleted));
        });
    }

    fn change(&mut self, change: Change) {
        if self.is_one_piece && matches!(change, Change::MarkedOrder(_) | Change::JoinsCuts(_)) {
            // What shows stays, but for what the person changes.
            let applied = self.applied();
            let is_same = match change {
                Change::MarkedOrder(marked) => marked == applied.in_marked_order,
                Change::JoinsCuts(joins) => joins == applied.joins_cuts,
                _ => true,
            };
            if is_same {
                return;
            }
            self.choices = applied;
            self.is_one_piece = false;
        }
        let before = (self.choices.clone(), self.removes_cuts, self.joins_files);
        let choices = &mut self.choices;
        match change {
            Change::Format(format) => choices.format = format,
            Change::Bitrate(bitrate) => {
                // Shown in place of a saved one this format lacks, it is no choice.
                if choices.usable_bitrate() != Some(bitrate) {
                    choices.bitrate = bitrate;
                }
            }
            Change::BitrateFollowsChannels(follows) => choices.bitrate_follows_channels = follows,
            Change::Channels(channels) => choices.channels = channels,
            Change::SampleRate(rate) => {
                if choices.usable_sample_rate() != rate {
                    choices.sample_rate = rate;
                }
            }
            Change::PrecisionLoss(allowed) => choices.allow_precision_loss = allowed,
            Change::StandardVolume(standard) => choices.standard_volume = standard,
            Change::Compressor(step) => choices.compressor = step,
            Change::MarkedOrder(marked) => choices.in_marked_order = marked,
            Change::JoinsCuts(joins) => choices.joins_cuts = joins,
            Change::RemovesCuts(removes) => self.removes_cuts = removes,
            Change::JoinsFiles(joins) => self.joins_files = joins,
        }
        // Showing a choice reports it too.
        let is_saved = before.0 != self.choices;
        if is_saved {
            self.save();
        }
        if is_saved || (before.1, before.2) != (self.removes_cuts, self.joins_files) {
            self.show_choices();
        }
    }

    fn reset(&mut self) {
        self.choices = Choices {
            skips_trash: self.choices.skips_trash,
            window_size: self.choices.window_size,
            is_maximized: self.choices.is_maximized,
            waveform_height: self.choices.waveform_height,
            plays_next: self.choices.plays_next,
            ..Choices::default()
        };
        self.removes_cuts = false;
        self.joins_files = false;
        self.is_one_piece = false;
        self.pauses.forget();
        self.close_equalizer();
        self.save();
        self.show_choices();
    }

    fn convert(&mut self, entries: Vec<QueueEntry>, sender: &ComponentSender<Self>) {
        if self.batch.is_some() || self.queue.is_reading() || entries.is_empty() {
            return;
        }
        // What is marked now is what is converted.
        self.pauses.stop();
        for entry in self.queue.iter() {
            entry.update(|state| state.outcome = None);
        }
        for entry in &entries {
            entry.update(|state| {
                state.progress = Some(0.0);
                state.log = Rc::new(Log::default());
            });
        }
        let choices = self.applied();
        let joins = self.session().is_joining(choices.format);
        let job = choices.job(to_convert(&entries), self.removes_cuts, joins);
        let heard = sender.command_sender().clone();
        // One file: its progress is told of the first entry alone.
        let files = if job.join { 1 } else { entries.len() };
        let seconds = entries.iter().map(|entry| entry.state().seconds);
        let pace = Pace::new(seconds.take(files));
        let running = Running::sound(job, move |call| {
            let _ = heard.send(match call {
                Call::News => Heard::Progress,
                Call::Done(outcomes) => Heard::Finished(outcomes),
            });
        });
        self.batch = Some(Batch::new(running, pace));
        self.converting = entries;
        self.awake = KeepAwake::new(&self.root, &i18n("Converting audio"));
        self.parts.banner.set_revealed(false);
        self.show_running();
    }

    fn cancel(&mut self) {
        if let Some(batch) = &mut self.batch {
            batch.cancel();
            let Parts {
                band,
                convert,
                pages,
                ..
            } = &self.parts;
            band.show(Some(batch.work()));
            band.hand_focus(false, convert, pages);
            enable_action(&self.root, "cancel-conversion", false);
        }
    }

    /// Show what is new since the last time in the entries it is about.
    fn show_news(&mut self) {
        let Some(batch) = &mut self.batch else {
            return;
        };
        for news in batch.take_news() {
            match news {
                News::Progress(progress) => {
                    if let Some(entry) = self.converting.get(progress.entry) {
                        entry.update(|state| state.progress = Some(progress.fraction));
                    }
                }
                News::Log { entry, line } => {
                    if let Some(entry) = self.converting.get(entry) {
                        entry.state().log.push(&line);
                    }
                }
                News::Finished(entry, outcome) => {
                    if let Some(entry) = self.converting.get(entry) {
                        entry.update(|state| {
                            state.progress = None;
                            state.outcome = Some(outcome);
                        });
                    }
                }
            }
        }
        self.parts.band.show(Some(batch.work()));
        self.show_details();
    }

    fn finish(&mut self, outcomes: Vec<Outcome>, sender: &ComponentSender<Self>) {
        if self.batch.take().is_none() {
            return;
        }
        self.awake = None;
        let mut unfinished = Vec::new();
        let mut output = None;
        let mut gone = Vec::new();
        let count = outcomes.len();
        // Whether each was kept: several tracks of one video share it.
        let mut originals = HashMap::new();
        for (entry, outcome) in self.converting.drain(..).zip(outcomes) {
            let mut is_gone = false;
            match &outcome {
                Ok(made) => {
                    output = output.or_else(|| made.outputs.first().cloned());
                    if let Some(original) = &made.original {
                        is_gone = !original.is_kept;
                        originals.insert(entry.state().path.clone(), original.is_kept);
                    }
                }
                Err(_) => unfinished.push(entry.clone()),
            }
            if is_gone {
                // Nothing is left to convert again.
                gone.push(entry);
            } else {
                entry.update(|state| {
                    state.progress = None;
                    state.outcome = Some(outcome);
                });
            }
        }
        let remove_all = |queue: &mut Queue| {
            for entry in &gone {
                queue.remove(entry);
            }
        };
        self.take_out(remove_all, sender);
        if self.closes_when_done {
            self.close();
            return;
        }
        self.show_running();
        self.show_choices();
        self.show_queue();
        let went_well = unfinished.is_empty();
        let kept = originals.values().filter(|is_kept| **is_kept).count();
        let originals = originals_told(originals.len() - kept, kept);
        self.show_outcome(count, &originals, unfinished, output);
        if !self.root.is_visible() {
            if went_well {
                self.close();
            } else {
                self.root.present();
            }
        }
    }

    fn show_outcome(
        &mut self,
        count: usize,
        originals: &[String],
        unfinished: Vec<QueueEntry>,
        output: Option<PathBuf>,
    ) {
        let failed = unfinished.len();
        let banner = &self.parts.banner;
        let title = if failed > 0 {
            banner.set_button_label(Some(&i18n("Try Again")));
            self.follow_up = Some(FollowUp::TryAgain(unfinished));
            ni18n(
                "{count} file was not converted",
                "{count} files were not converted",
                failed as u64,
            )
            .replace("{count}", &failed.to_string())
        } else {
            let label = output.as_ref().map(|_| i18n("Show Files"));
            banner.set_button_label(label.as_deref());
            self.follow_up = output.map(FollowUp::Show);
            ni18n(
                "{count} file converted",
                "{count} files converted",
                count as u64,
            )
            .replace("{count}", &count.to_string())
        };
        let title = if originals.is_empty() {
            title
        } else {
            format!("{title} · {}", originals.join(" "))
        };
        banner.set_title(&title);
        banner.set_revealed(true);
        self.announce(&title);
        notify_when_away(&self.root, &title, ABOUT.app_icon, SHOW_ACTION);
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
        let waveform = &self.parts.panel.waveform_frame;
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
        self.parts.banner.set_revealed(false);
        self.show_choices();
        self.show_queue();
    }

    fn show_choices(&mut self) {
        let choices = self.applied();
        self.parts.sidebar.show(&choices, self.session());
        self.show_pauses();
        self.show_heard(&choices);
        let effects = choices.effects();
        let count = [
            effects.standard_volume,
            effects.compressor.is_some(),
            effects.noise.is_some(),
            effects.equalizer != Effects::NONE.equalizer,
            effects.volume != 1.0,
            effects.speed != 1.0,
        ];
        let count = count.into_iter().filter(|is_applied| *is_applied).count();
        let adjustments = ni18n("{count} adjustment", "{count} adjustments", count as u64)
            .replace("{count}", &count.to_string());
        self.parts.adjustments.set_label(&adjustments);
        self.parts.adjustments.set_visible(count > 0);
        let sidebar_button = &self.parts.sidebar_button;
        if count > 0 {
            sidebar_button.update_property(&[gtk::accessible::Property::Description(&adjustments)]);
        } else {
            sidebar_button.reset_property(gtk::AccessibleProperty::Description);
        }
        self.show_folder();
        big_gtk_kit::switch::set_active(
            &self.parts.removes_originals,
            self.choices.removes_originals,
        );
        self.show_removal();
        self.show_convert();
    }

    fn show_folder(&self) {
        let folder = self.choices.folder.as_ref();
        // A folder chosen with its button hidden is a person asking for one.
        if folder.is_some() {
            self.parts.folder.set_visible(true);
        }
        self.parts.place.set_selected(u32::from(folder.is_some()));
        self.parts.folder.set_visible(folder.is_some());
        let shown = folder.map(|folder| abbreviate_home(&path_text(folder)));
        let shown = shown.as_deref().unwrap_or_default();
        self.parts.folder_name.set_label(shown);
        let button = &self.parts.folder;
        button.set_tooltip_text(Some(shown).filter(|shown| !shown.is_empty()));
        button.update_property(&[gtk::accessible::Property::Description(shown)]);
    }

    /// Say where originals go: the Trash, or deleted outright.
    fn show_removal(&self) {
        let skips = self.choices.skips_trash;
        let told = if skips {
            i18n(
                "Originals are deleted permanently, without the Trash, only after every file converted from them is checked",
            )
        } else {
            i18n("Originals go to the Trash only after every file converted from them is checked")
        };
        self.parts.removal.set_tooltip_text(Some(&told));
        if self.shared.skips_trash.replace(skips) != skips {
            for entry in self.queue.iter() {
                entry.update(|_| {});
            }
        }
    }

    /// What may be done while converting, and what waits.
    fn show_running(&mut self) {
        let is_converting = self.batch.is_some();
        let (convert, pages) = (&self.parts.convert, &self.parts.pages);
        self.parts.band.hand_focus(is_converting, convert, pages);
        self.shared.ordering.is_open.set(!is_converting);
        if is_converting {
            self.parts.sidebar.close();
            self.close_equalizer();
        }
        self.parts.panel.set_editable(!is_converting);
        self.parts.sidebar.widget().set_sensitive(!is_converting);
        self.parts.destination.set_sensitive(!is_converting);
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
        self.parts.band.show(self.batch.as_ref().map(Batch::work));
        self.show_details();
        self.show_convert();
    }

    fn show_convert(&self) {
        let count = self.queue.len();
        let is_converting = self.batch.is_some();
        let button = &self.parts.convert;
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
        let is_open = self.details.as_ref().is_some_and(|(entry, details)| {
            details.tell(&conversion_details::text(&entry.state()))
        });
        if !is_open {
            self.details = None;
        }
    }

    fn show_queue(&self) {
        let is_empty = self.queue.is_empty();
        let page = if is_empty { "empty" } else { "files" };
        self.parts.pages.set_visible_child_name(page);
        self.parts.acting.set_visible(!is_empty);
        self.parts.clear.set_visible(self.queue.len() > 1);
        self.show_convert();
        self.show_summary();
    }

    /// The queue's size and length.
    fn show_summary(&self) {
        let label = &self.parts.summary;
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

/// What is drawn and heard.
impl Window {
    /// Show the first file of the queue when none shows yet.
    fn activate_first(&mut self, sender: &ComponentSender<Self>) {
        if self.active.is_none() {
            // Files are read side by side: the first one may be late.
            let is_pending = self.queue.is_reading();
            let first = self
                .queue
                .iter()
                .find(|entry| is_pending || entry.state().sound.is_some());
            self.activate(first, sender);
        }
    }

    /// Draw and hear `entry` in place of the one before; what plays goes on
    /// with it.
    fn activate(&mut self, entry: Option<QueueEntry>, sender: &ComponentSender<Self>) {
        // A file still being read has no sound to show.
        let entry = entry.filter(|entry| entry.state().sound.is_some());
        if entry == self.active {
            return;
        }
        let was_playing = self.preview.is_playing();
        if let Some(before) = &self.active {
            before.update(|state| {
                state.is_active = false;
                state.is_playing = false;
            });
        }
        self.pauses.forget();
        self.active = entry;
        self.show_active();
        let source = self.active.as_ref().and_then(|entry| {
            let state = entry.state();
            Some((state.path.clone(), state.sound.clone()?))
        });
        if let (Some(entry), Some((path, track))) = (&self.active, source) {
            self.preview.open(Some((path.clone(), track.stream)));
            let id = entry.id();
            let heard = sender.command_sender().clone();
            self.levels.read(path, track, move |reading| {
                let _ = heard.send(Heard::Levels(id, reading));
            });
            entry.update(|state| state.is_active = true);
        } else {
            self.preview.open(None);
            self.levels.stop();
        }
        self.show_choices();
        if was_playing && self.active.is_some() {
            self.play();
        } else {
            self.show_playing();
        }
    }

    /// Put the active sound in the panel, from its beginning.
    fn show_active(&mut self) {
        let panel = &self.parts.panel;
        panel.widget.set_visible(self.active.is_some());
        enable_action(&self.root, "play-pause", self.active.is_some());
        enable_action(&self.root, "edit-segments", self.active.is_some());
        if let Some(entry) = &self.active {
            let state = entry.state();
            panel.waveform.open(state.seconds, &state.cuts);
            panel.set_seconds(state.seconds);
            panel.set_position(0.0, false);
        }
    }

    /// Take entries out with `remove`; when the active one is among them, the
    /// nearest one left takes its place.
    fn take_out(&mut self, remove: impl FnOnce(&mut Queue), sender: &ComponentSender<Self>) {
        let Some(active) = self.active.clone() else {
            remove(&mut self.queue);
            return;
        };
        let before: Vec<_> = self.queue.iter().collect();
        remove(&mut self.queue);
        if self.queue.position(&active).is_some() {
            return;
        }
        let place = before.iter().position(|entry| *entry == active);
        let (ahead, after) = before.split_at(place.unwrap_or(0));
        let nearest = after
            .iter()
            .chain(ahead.iter().rev())
            .find(|entry| entry.state().sound.is_some() && self.queue.position(entry).is_some());
        self.activate(nearest.cloned(), sender);
    }

    fn show_levels(&mut self, id: u64, reading: Result<Arc<Peaks>, Error>) {
        if self.active.as_ref().is_none_or(|entry| entry.id() != id) {
            return;
        }
        let panel = &self.parts.panel;
        match reading {
            Ok(peaks) => {
                panel.waveform.set_levels(waveform::Levels::Read(peaks));
                panel.set_seconds(panel.waveform.seconds());
            }
            Err(error) => {
                log::warn!("the waveform could not be read: {error}");
                panel.waveform.set_levels(waveform::Levels::Failed);
            }
        }
    }

    /// Bring what is heard and the panel to `choices`.
    fn show_heard(&mut self, choices: &Choices) {
        let mut parts = match &self.active {
            Some(entry) => entry.state().cuts.clone(),
            None => Vec::new(),
        };
        let panel = &self.parts.panel;
        panel.waveform.set_cuts(&parts);
        panel.waveform.set_removes(self.removes_cuts);
        panel.show(choices, !parts.is_empty(), self.hears_original);
        panel.set_has_neighbors(self.queue.len() > 1);
        self.hears_parts &= !parts.is_empty();
        if !self.hears_parts {
            parts.clear();
        } else if self.removes_cuts || !choices.in_marked_order {
            parts.sort_by(|one, other| one.start.total_cmp(&other.start));
            if self.removes_cuts {
                parts = between(&parts, panel.waveform.seconds());
            }
        }
        self.preview.set_parts(parts);
        let effects = if self.hears_original {
            Effects::NONE
        } else {
            choices.effects()
        };
        if let Err(error) = self.preview.set_effects(&effects)
            && self.preview.is_playing()
        {
            self.toast(&error.to_string());
        }
    }

    fn play_or_pause(&mut self) {
        if self.preview.is_playing() {
            self.preview.pause();
            self.show_playing();
        } else {
            self.play();
        }
    }

    fn play(&mut self) {
        if let Err(problem) = self.preview.play() {
            self.toast(&problem);
        }
        self.show_playing();
    }

    fn show_playing(&self) {
        let is_playing = self.preview.is_playing();
        self.parts.panel.set_playing(is_playing);
        self.parts
            .panel
            .set_position(self.preview.position(), is_playing);
        if let Some(entry) = &self.active
            && entry.state().is_playing != is_playing
        {
            entry.update(|state| state.is_playing = is_playing);
        }
    }

    fn hear(&mut self, signal: Signal, sender: &ComponentSender<Self>) {
        match self.preview.handle(signal) {
            None => {}
            Some(preview::News::Position(position)) => {
                self.parts.panel.set_position(position, true);
            }
            Some(preview::News::PartsEnded) => self.show_playing(),
            Some(preview::News::Ended) => {
                self.show_playing();
                if self.choices.plays_next {
                    self.play_neighbor(1, false, sender);
                }
            }
            Some(preview::News::Failed(problem)) => {
                self.show_playing();
                self.toast(&problem);
            }
        }
    }

    fn play_neighbor(&mut self, step: i64, wraps: bool, sender: &ComponentSender<Self>) {
        let neighbor = self
            .active
            .as_ref()
            .and_then(|active| self.queue.neighbor(active, step, wraps));
        if neighbor.is_some() {
            self.activate(neighbor, sender);
            self.play();
        }
    }

    fn act_on_bar(&mut self, event: BarEvent, sender: &ComponentSender<Self>) {
        let is_converting = self.batch.is_some();
        match event {
            BarEvent::PlayPause => self.play_or_pause(),
            BarEvent::Previous => self.play_neighbor(-1, true, sender),
            BarEvent::Next => self.play_neighbor(1, true, sender),
            BarEvent::PartsOnly(only) => {
                self.hears_parts = only;
                self.show_choices();
            }
            BarEvent::Original(is_original) => {
                self.hears_original = is_original;
                self.show_choices();
            }
            BarEvent::Waveform(asked) => self.act_on_waveform(asked, sender),
            // What converts was decided when it began.
            _ if is_converting => {}
            BarEvent::EditParts => self.edit_parts(sender),
            BarEvent::Equalizer => {
                let input = sender.input_sender().clone();
                let window = present_equalizer(&self.root, self.choices.equalizer, move |gains| {
                    let _ = input.send(Input::Equalizer(gains));
                });
                if let Some(window) = window {
                    self.equalizer.set(Some(&window));
                }
            }
            BarEvent::Volume(volume) => self.choose(|choices| choices.volume = volume),
            BarEvent::Speed(speed) => self.choose(|choices| choices.speed = speed),
            BarEvent::NoiseStrength(strength) => {
                self.choose(|choices| choices.noise_strength = strength);
            }
            BarEvent::Noise(model) => self.choose(|choices| choices.noise_model = model),
            BarEvent::VoiceOnly(level) => self.choose(|choices| choices.voice_only = level),
        }
    }

    /// Change what is saved, and hear it.
    fn choose(&mut self, change: impl FnOnce(&mut Choices)) {
        let before = self.choices.clone();
        change(&mut self.choices);
        if self.choices != before {
            self.save();
            self.show_choices();
        }
    }

    fn act_on_waveform(&mut self, asked: Asked, sender: &ComponentSender<Self>) {
        let Some(entry) = &self.active else {
            return;
        };
        let id = entry.id();
        match asked {
            Asked::Seek(position) => {
                let position = self.preview.seek(position);
                let is_playing = self.preview.is_playing();
                self.parts.panel.set_position(position, is_playing);
            }
            Asked::Mark(cuts) => self.set_parts(id, |marked| *marked = cuts),
            Asked::Remove(index) => {
                let Some(cut) = entry.state().cuts.get(index).copied() else {
                    return;
                };
                let body = i18n("Delete segment {number}?");
                self.ask(
                    &i18n("Delete Segment"),
                    &body.replace("{number}", &(index + 1).to_string()),
                    &i18n("Delete"),
                    Input::RemovePart(id, cut),
                    sender,
                );
            }
            Asked::Start(_) | Asked::Drag(_) => {}
            Asked::Zoomed(zoom) => self.parts.panel.set_zoom(zoom),
        }
    }

    /// Change the parts of the entry `id`, which may not be the active one any
    /// more.
    fn set_parts(&mut self, id: u64, change: impl FnOnce(&mut Vec<Cut>)) {
        let entry = self.queue.iter().find(|entry| entry.id() == id);
        if let Some(entry) = entry.filter(|_| self.batch.is_none()) {
            entry.update(|state| change(&mut state.cuts));
        }
        self.show_choices();
    }

    fn act_on_pauses(&mut self, act: PauseAct, sender: &ComponentSender<Self>) {
        match act {
            PauseAct::Find => self.find_pauses(sender),
            PauseAct::Cancel => {
                self.pauses.stop();
                self.show_pauses();
            }
            PauseAct::Undo => self.unmark_speech(),
            PauseAct::Length(least) => {
                self.choices.pause_length = least;
                self.save();
                if self.pauses.is_found() {
                    self.mark_speech();
                }
            }
            PauseAct::Sensitivity(level) => {
                self.choices.voice_sensitivity = level;
                self.save();
                if self.pauses.is_asked_for() {
                    // What was found is of another voice.
                    self.unmark_speech();
                    self.find_pauses(sender);
                }
            }
        }
    }

    fn find_pauses(&mut self, sender: &ComponentSender<Self>) {
        let source = self.active.as_ref().and_then(|entry| {
            let state = entry.state();
            Some((state.path.clone(), state.sound.clone()?))
        });
        let Some((path, track)) = source.filter(|_| self.batch.is_none()) else {
            return;
        };
        let heard = sender.command_sender().clone();
        self.pauses.find(
            path,
            &track,
            self.choices.voice_sensitivity,
            move |search, news| _ = heard.send(Heard::Pauses(search, news)),
        );
        self.show_pauses();
    }

    /// Mark the speech found, in place of what the last marking put there.
    fn mark_speech(&mut self) {
        self.unmark_speech();
        let Some(entry) = &self.active else {
            return;
        };
        let id = entry.id();
        let now = Before {
            cuts: entry.state().cuts.clone(),
            removes_cuts: self.removes_cuts,
            is_one_piece: self.is_one_piece,
        };
        if let Some(cuts) = self.pauses.mark(self.choices.pause_length, now) {
            self.removes_cuts = false;
            self.is_one_piece = true;
            self.set_parts(id, |marked| *marked = cuts);
        } else {
            self.show_pauses();
        }
    }

    /// Give back what marking the speech replaced, unless the parts were
    /// changed since then.
    fn unmark_speech(&mut self) {
        let Some(entry) = &self.active else {
            return;
        };
        let id = entry.id();
        let before = self.pauses.undo(&entry.state().cuts);
        if let Some(before) = before {
            self.removes_cuts = before.removes_cuts;
            self.is_one_piece = before.is_one_piece;
            self.set_parts(id, |marked| *marked = before.cuts);
        }
    }

    fn show_pauses(&self) {
        let state = self.active.as_ref().map(QueueEntry::state);
        let stage = self
            .pauses
            .stage(state.as_deref().map(|state| &*state.cuts));
        self.parts.sidebar.show_pauses(&self.choices, &stage);
    }

    fn edit_parts(&self, sender: &ComponentSender<Self>) {
        let Some(entry) = &self.active else {
            return;
        };
        let id = entry.id();
        let state = entry.state();
        let edited = Edited {
            name: state.title(),
            seconds: self.parts.panel.waveform.seconds(),
            position: self.preview.position(),
            cuts: &state.cuts,
            is_ordered: true,
        };
        let input = sender.input_sender().clone();
        let listen = move |position| {
            let _ = input.send(Input::Bar(BarEvent::Waveform(Asked::Seek(position))));
        };
        let input = sender.input_sender().clone();
        let apply = move |cuts| _ = input.send(Input::Parts(id, cuts));
        segment_editor::present(&self.root, &edited, listen, apply);
    }

    fn close_equalizer(&self) {
        if let Some(window) = self.equalizer.upgrade() {
            window.close();
        }
    }

    fn list_outputs(&mut self) {
        let outputs = match self.preview.outputs() {
            Ok(outputs) => outputs,
            Err(problem) => {
                log::warn!("the audio outputs are not known: {problem}");
                return;
            }
        };
        let menu = &self.parts.outputs;
        menu.remove_all();
        for (name, description) in outputs {
            let label = if name == "auto" {
                i18n("System default")
            } else {
                description
            };
            let item = gio::MenuItem::new(Some(&label), None);
            item.set_action_and_target_value(Some("win.audio-output"), Some(&name.to_variant()));
            menu.append_item(&item);
        }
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

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use big_gtk_kit::widget_tree::descendants;
    use relm4::{ComponentController, Controller};

    use super::*;

    fn open_window() -> Controller<Window> {
        gtk::init().expect("GTK");
        adw::init().expect("libadwaita");
        let window = Window::builder().launch(()).detach();
        window.widget().present();
        window
    }

    /// Run the main loop until `is_done`.
    fn wait(window: &Controller<Window>, what: &str, is_done: impl Fn(&Window) -> bool) {
        let started = Instant::now();
        while !is_done(&window.model()) {
            assert!(started.elapsed() < Duration::from_secs(30), "{what}");
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn open(window: &Controller<Window>, paths: &[&Path], marked: Option<(Vec<Cut>, bool)>) {
        window.emit(Input::Open {
            paths: paths.iter().map(|path| (*path).to_owned()).collect(),
            marked,
            has_remote: false,
        });
        wait(window, "inspection", |window| {
            !window.queue.is_empty() && !window.queue.is_reading()
        });
    }

    fn tone(path: &Path, seconds: u32) {
        let source = format!("sine=duration={seconds}");
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", &source])
            .arg(path)
            .status()
            .expect("ffmpeg");
        assert!(made.success());
    }

    fn names(folder: &Path) -> Vec<String> {
        let entries = std::fs::read_dir(folder).expect("folder");
        let mut names: Vec<_> = entries
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .into_string()
                    .expect("text")
            })
            .collect();
        names.sort_unstable();
        names
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn marked_parts_are_converted_into_one_file() {
        let folder = tempfile::tempdir().expect("folder");
        let song = folder.path().join("song.wav");
        tone(&song, 8);
        let window = open_window();
        let cuts = [(1.0, 2.0), (4.0, 6.0)].map(|(start, stop)| Cut { start, stop });
        open(&window, &[&song], Some((cuts.to_vec(), true)));
        assert!(window.model().session().has_cuts);
        assert!(window.model().applied().joins_cuts);
        WidgetExt::activate_action(window.widget(), "win.convert", None).expect("convert");
        wait(&window, "conversion", |window| {
            window.batch.is_none() && window.parts.banner.is_revealed()
        });
        assert_eq!(names(folder.path()), ["song.mp3", "song.wav"]);
        let entry = window.model().queue.iter().next().expect("entry");
        assert!(matches!(entry.state().outcome, Some(Ok(_))));
        assert!(entry.state().log.text().starts_with("$ "));
        let title = window.model().parts.banner.title();
        assert_eq!(title, "1 file converted");
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn what_became_of_the_originals_is_told() {
        let folder = tempfile::tempdir().expect("folder");
        let [cut, whole] = ["cut.wav", "whole.wav"].map(|name| folder.path().join(name));
        tone(&cut, 3);
        tone(&whole, 1);
        let window = open_window();
        let part = Cut {
            start: 1.0,
            stop: 2.0,
        };
        open(&window, &[&cut], Some((vec![part], true)));
        open(&window, &[&whole], None);
        wait(&window, "both", |window| {
            window.queue.len() == 2 && !window.queue.is_reading()
        });
        let removes = |removes: bool| {
            window.emit(Input::SkipsTrash(removes));
            window.emit(Input::RemovesOriginals(removes));
            wait(&window, "the choice", |window| {
                window.choices.removes_originals == removes
            });
        };
        removes(true);
        WidgetExt::activate_action(window.widget(), "win.convert", None).expect("convert");
        wait(&window, "conversion", |window| {
            window.batch.is_none() && window.parts.banner.is_revealed()
        });
        removes(false);
        assert_eq!(names(folder.path()), ["cut.mp3", "cut.wav", "whole.mp3"]);
        assert_eq!(
            window.model().parts.banner.title(),
            "2 files converted · 1 original was deleted. 1 original was kept."
        );
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn a_refused_file_leaves_nothing_to_join() {
        let folder = tempfile::tempdir().expect("folder");
        let song = folder.path().join("song.wav");
        tone(&song, 1);
        let broken = folder.path().join("broken.mp3");
        std::fs::write(&broken, "nothing").expect("written");
        let window = open_window();
        open(&window, &[&song, &broken], None);
        let model = window.model();
        assert_eq!(model.queue.len(), 1);
        assert!(model.refusals.is_told());
        assert!(!model.parts.sidebar.can_join());
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn quality_told_for_one_channel_once_read() {
        let folder = tempfile::tempdir().expect("folder");
        let songs = ["one.wav", "two.wav"].map(|name| folder.path().join(name));
        for song in &songs {
            tone(song, 1);
        }
        let window = open_window();
        // The first one is chosen as it is read, which shows everything again.
        for (song, count) in songs.iter().zip(1..) {
            open(&window, &[song], None);
            wait(&window, "reading", |window| {
                window.queue.len() == count && !window.queue.is_reading()
            });
        }
        let model = window.model();
        assert!(
            descendants(model.parts.sidebar.widget())
                .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
                .any(|label| label.text().ends_with(" in mono"))
        );
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn a_cancelled_conversion_can_be_tried_again() {
        let folder = tempfile::tempdir().expect("folder");
        let song = folder.path().join("song.flac");
        tone(&song, 1200);
        let window = open_window();
        open(&window, &[&song], None);
        WidgetExt::activate_action(window.widget(), "win.convert", None).expect("convert");
        wait(&window, "start", |window| window.batch.is_some());
        assert!(window.model().parts.band.widget().is_visible());
        assert!(!window.model().parts.convert.is_visible());
        assert!(!window.model().parts.sidebar.widget().is_sensitive());
        WidgetExt::activate_action(window.widget(), "win.cancel-conversion", None).expect("cancel");
        wait(&window, "end", |window| window.batch.is_none());
        assert_eq!(names(folder.path()), ["song.flac"]);
        let model = window.model();
        assert!(!model.parts.band.widget().is_visible());
        assert!(model.parts.convert.is_sensitive());
        assert!(model.parts.sidebar.widget().is_sensitive());
        assert!(matches!(model.follow_up, Some(FollowUp::TryAgain(_))));
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn quitting_while_converting_stops_first() {
        let folder = tempfile::tempdir().expect("folder");
        let song = folder.path().join("song.flac");
        tone(&song, 1200);
        let window = open_window();
        open(&window, &[&song], None);
        window.emit(Input::Convert);
        wait(&window, "start", |window| window.batch.is_some());
        WidgetExt::activate_action(window.widget(), "win.quit", None).expect("quit");
        wait(&window, "question", |window| {
            window.root.visible_dialog().is_some()
        });
        assert!(window.widget().is_visible());
        let root = window.widget().clone();
        let question = root.visible_dialog().expect("question");
        descendants(&question)
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .find(|button| button.label().as_deref() == Some("Stop and Quit"))
            .expect("button")
            .emit_clicked();
        wait(&window, "close", |_| !root.is_visible());
        assert_eq!(names(folder.path()), ["song.flac"]);
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn a_closed_window_goes_on_converting() {
        let folder = tempfile::tempdir().expect("folder");
        let song = folder.path().join("song.flac");
        tone(&song, 600);
        let window = open_window();
        let root = window.widget().clone();
        open(&window, &[&song], None);
        window.emit(Input::Convert);
        wait(&window, "start", |window| window.batch.is_some());
        root.close();
        wait(&window, "closing", |_| !root.is_visible());
        assert!(window.model().batch.is_some());
        wait(&window, "end", |_| {
            !gtk::Window::list_toplevels().contains(root.upcast_ref())
        });
        assert_eq!(names(folder.path()), ["song.flac", "song.mp3"]);
    }

    /// Without sound: mpv counts the time as if it played.
    fn silence(window: &Controller<Window>) {
        window.emit(Input::Output("null/".to_owned()));
    }

    fn drawn(window: &Window) -> bool {
        let seconds = window.parts.panel.waveform.seconds();
        window.active.is_some() && (seconds - 3.0).abs() < 0.1
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn the_file_after_the_one_heard_plays_next() {
        let folder = tempfile::tempdir().expect("folder");
        let songs = ["a.wav", "b.wav"].map(|name| folder.path().join(name));
        for song in &songs {
            tone(song, 3);
        }
        let window = open_window();
        silence(&window);
        open(&window, &[&songs[0], &songs[1]], None);
        wait(&window, "waveform", drawn);
        let entries: Vec<_> = window.model().queue.iter().collect();
        assert_eq!(window.model().active.as_ref(), Some(&entries[0]));
        // Most of the first one is passed over.
        window.emit(Input::Bar(BarEvent::Waveform(Asked::Seek(2.5))));
        WidgetExt::activate_action(window.widget(), "win.play-pause", None).expect("play");
        wait(&window, "second file", |window| {
            window.active.as_ref() == Some(&entries[1]) && window.preview.position() > 0.0
        });
        assert!(entries[1].state().is_playing && !entries[0].state().is_playing);
        // The end of the queue is the end.
        window.emit(Input::Bar(BarEvent::Waveform(Asked::Seek(2.5))));
        wait(&window, "end", |window| !window.preview.is_playing());
        assert!(!entries[1].state().is_playing);
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn only_the_marked_parts_are_heard() {
        let folder = tempfile::tempdir().expect("folder");
        let song = folder.path().join("song.wav");
        tone(&song, 3);
        let window = open_window();
        silence(&window);
        let cuts = [(1.0, 1.4), (2.0, 2.4)].map(|(start, stop)| Cut { start, stop });
        open(&window, &[&song], Some((cuts.to_vec(), false)));
        wait(&window, "waveform", drawn);
        window.emit(Input::Bar(BarEvent::PartsOnly(true)));
        window.emit(Input::Bar(BarEvent::PlayPause));
        let heard = std::cell::RefCell::new(Vec::new());
        wait(&window, "end", |window| {
            let position = window.preview.position();
            if window.preview.is_playing() {
                heard.borrow_mut().push(position);
            }
            !heard.borrow().is_empty() && !window.preview.is_playing()
        });
        let heard = heard.into_inner();
        let is_in =
            |cut: &Cut, position: &f64| (cut.start - 0.05..cut.stop + 0.15).contains(position);
        for cut in &cuts {
            assert!(heard.iter().any(|position| is_in(cut, position)));
        }
        let is_marked = |position: &f64| cuts.iter().any(|cut| is_in(cut, position));
        assert!(heard.iter().all(is_marked), "{heard:?}");
        assert_eq!(window.model().preview.position(), 1.0);
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn what_the_panel_changes_is_heard_saved_and_reset() {
        let folder = tempfile::tempdir().expect("folder");
        let song = folder.path().join("song.wav");
        tone(&song, 3);
        let window = open_window();
        silence(&window);
        open(&window, &[&song], None);
        wait(&window, "waveform", drawn);
        window.emit(Input::Bar(BarEvent::PlayPause));
        window.emit(Input::Bar(BarEvent::Volume(2.0)));
        window.emit(Input::Bar(BarEvent::Speed(0.5)));
        wait(&window, "speed", |window| window.choices.speed == 0.5);
        let started = Instant::now();
        wait(&window, "position", |window| {
            window.preview.position() > 0.5
        });
        // Half a second of the song takes twice as long.
        assert!(started.elapsed() > Duration::from_millis(700));
        assert_eq!(window.model().choices.volume, 2.0);
        window.emit(Input::Reset);
        wait(&window, "reset", |window| window.choices.speed == 1.0);
        assert_eq!(window.model().choices.volume, 1.0);
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn taking_the_heard_file_out_shows_its_neighbor() {
        let folder = tempfile::tempdir().expect("folder");
        let songs = ["a.wav", "b.wav"].map(|name| folder.path().join(name));
        for song in &songs {
            tone(song, 3);
        }
        let window = open_window();
        open(&window, &[&songs[0], &songs[1]], None);
        wait(&window, "waveform", drawn);
        let entries: Vec<_> = window.model().queue.iter().collect();
        window.emit(Input::Entry(EntryAct::Show, entries[1].id()));
        window.emit(Input::Entry(EntryAct::Remove, entries[1].id()));
        wait(&window, "removal", |window| window.queue.len() == 1);
        assert_eq!(window.model().active.as_ref(), Some(&entries[0]));
        window.emit(Input::Clear);
        wait(&window, "nothing", |window| window.active.is_none());
        assert!(!window.model().parts.panel.widget.is_visible());
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn parts_are_marked_and_taken_away() {
        let folder = tempfile::tempdir().expect("folder");
        let song = folder.path().join("song.wav");
        tone(&song, 3);
        let window = open_window();
        open(&window, &[&song], None);
        wait(&window, "waveform", drawn);
        let cuts = [(0.5, 1.0), (2.0, 2.5)].map(|(start, stop)| Cut { start, stop });
        let marked = Asked::Mark(cuts.to_vec());
        window.emit(Input::Bar(BarEvent::Waveform(marked)));
        window.emit(Input::Bar(BarEvent::Waveform(Asked::Remove(0))));
        wait(&window, "question", |window| {
            window.root.visible_dialog().is_some()
        });
        let entry = window.model().active.clone().expect("entry");
        assert_eq!(entry.state().cuts, cuts);
        let question = window.widget().visible_dialog().expect("question");
        descendants(&question)
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .find(|button| button.label().as_deref() == Some("Delete"))
            .expect("button")
            .emit_clicked();
        wait(&window, "removal", |_| entry.state().cuts == cuts[1..]);
    }

    /// Two recorded words, with two seconds between them.
    fn words(path: &Path) {
        let word = |name: &str| format!("/usr/share/sounds/alsa/{name}.wav");
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-i", &word("Front_Center")])
            .args(["-i", &word("Rear_Left"), "-filter_complex"])
            .arg("[0:a]apad=pad_dur=2[a];[a][1:a]concat=n=2:v=0:a=1")
            .arg(path)
            .status()
            .expect("ffmpeg");
        assert!(made.success());
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn folders_give_the_sounds_in_them() {
        let folder = tempfile::tempdir().expect("folder");
        let below = folder.path().join("a/b");
        std::fs::create_dir_all(&below).expect("folders");
        tone(&below.join("song.ogg"), 1);
        std::fs::write(below.join("notes.txt"), "x").expect("written");
        let window = open_window();
        open(&window, &[folder.path()], None);
        let names: Vec<_> = (window.model().queue.iter())
            .map(|entry| entry.state().path.clone())
            .collect();
        assert_eq!(names, [below.join("song.ogg")]);
    }

    #[test]
    #[ignore = "requires an isolated GTK session, dpdfnet-native and alsa-utils"]
    fn pauses_are_removed_and_given_back() {
        let folder = tempfile::tempdir().expect("folder");
        let song = folder.path().join("words.wav");
        words(&song);
        let window = open_window();
        let own = [Cut {
            start: 0.5,
            stop: 1.0,
        }];
        open(&window, &[&song], Some((own.to_vec(), false)));
        window.emit(Input::Sidebar(Event::Change(Change::RemovesCuts(true))));
        window.emit(Input::Sidebar(Event::Change(Change::JoinsCuts(false))));
        let entry = window.model().active.clone().expect("entry");
        let cuts = || entry.state().cuts.clone();
        let find = Input::Sidebar(Event::Pauses(PauseAct::Find));
        let length = |length| Input::Sidebar(Event::Pauses(PauseAct::Length(length)));
        window.emit(find);
        wait(&window, "speech", |_| cuts() != own);
        let speech = cuts();
        assert_eq!(speech.len(), 2, "{speech:?}");
        let pause = speech[1].start - speech[0].stop;
        assert!((1.5..3.0).contains(&pause), "{speech:?}");
        assert!(!window.model().removes_cuts && window.model().applied().joins_cuts);
        // As marked for this once, it is not saved.
        assert!(!window.model().choices.joins_cuts);

        let undo = || Input::Sidebar(Event::Pauses(PauseAct::Undo));
        window.emit(undo());
        wait(&window, "undo", |_| cuts() == own);
        assert!(window.model().removes_cuts && !window.model().applied().joins_cuts);

        window.emit(length(0.5));
        wait(&window, "another length", |_| cuts() != own);
        // Parts the person changed are theirs.
        let id = entry.id();
        window.emit(Input::Parts(id, speech[..1].to_vec()));
        window.emit(undo());
        window.emit(Input::Sidebar(Event::Change(Change::JoinsFiles(true))));
        wait(&window, "messages", |window| window.joins_files);
        assert_eq!(cuts(), speech[..1]);
    }
}
