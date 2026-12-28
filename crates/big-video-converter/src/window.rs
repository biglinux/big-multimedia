//! The window: the videos, the options and what happens between them.

mod saving;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use big_audio_effects::equalizer::EQ_BAND_COUNT;
use big_converter_ui::settings_file::text;
use big_converter_ui::{
    Batch, Details, Inspection, KeepAwake, Log, Ordering, Refusals, SettingsFile, enable_action,
    least_window, not_deleted, notify_when_away, show_file_information, tell,
};
use big_gtk_kit::file_dialog::{FileRequest, local_path, present, present_multiple};
use big_gtk_kit::notice::{Kind, build as build_notice};
use big_media_app::desktop::{BigSystemPowerAction, reveal_in_file_manager};
use big_media_app::files::{abbreviate_home, file_name, mounted_drives};
use big_media_convert::{
    Call, ConvertedVideo, Error, Estimate, FfmpegOptions, Fitting, News, Original, Pace, Removal,
    Running, VideoCard, VideoJob, VideoSource, remove_sources, video_cards,
};
use big_media_data::background::{Watch, watch};
use big_media_data::i18n::{i18n, ni18n};
use big_media_engines::media_files::{VIDEO_EXTENSIONS, is_video_file};
use big_media_engines::url::path_text;
use big_media_runtime::app::close_after_writes;
use big_media_runtime::audio_effects::present_equalizer;
use big_media_runtime::media::playlist::{Gathered, SCAN_LIMIT, gather, take_away};
use big_media_runtime::power::{COUNTDOWN_SECS, ask_system, countdown_text};
use big_os_kit::filesystem_capacity::filesystem_capacity;
use big_relm4_components::feedback::announce::announce_from_window;
use big_relm4_components::feedback::confirm::confirm_destructive;
use big_relm4_components::text::file_size;
use gtk::{gio, glib};
use relm4::{Component, ComponentParts, ComponentSender};

use crate::app::{ABOUT, SHOW_ACTION};
use crate::choices::{Choices, OPTIONS, PRESET};
use crate::conversion_details;
use crate::done::Done;
use crate::edits::{Begun, EditRequest, Edited, Editor, Edits, StartRequest, title};
use crate::estimates::{Estimates, Lacking, Sum, lacking, needed};
use crate::kept::{KeptEdits, making_way};
use crate::layout::{Parts, SAVE_TO, SHUT_DOWN, add_actions, build};
use crate::names;
use crate::one_video;
use crate::originals;
use crate::own_choices::{OwnChange, OwnChoices};
use crate::pages::{OpenPage, Place};
use crate::plan::Fate;
use crate::presets::{self, Listed};
use crate::queue::{Inside, MOST_FILES, Outcome, Queue, QueueEntry, Work};
use crate::queue_view::{Mark, Shared, actions};
use crate::shut_down::count_down;
use crate::sidebar::{Event, Page};
use crate::unfinished::{Rest, Unfinished};
use crate::welcome;

pub use self::saving::SaveAct;
use self::saving::Saving;

/// What the window acts on.
#[derive(Debug)]
pub enum Input {
    /// Files and folders handed over, by a person or another program.
    Open {
        /// Those on this computer.
        paths: Vec<PathBuf>,
        /// Some are not.
        has_remote: bool,
    },
    /// A video another window changed.
    OpenEdited(PathBuf, Box<Edits>),
    /// Say what the window is for, the first time it opens with nothing to do.
    Greet,
    /// Ask for videos.
    ChooseVideos,
    /// Ask for a folder with videos.
    ChooseSourceFolder,
    /// A video another window wants edited, and the second it shows.
    Edit(PathBuf, Box<Edits>, f64),
    /// The editor changed the entry with this id.
    Edited(u64, Box<Edited>),
    /// Offer the edits kept in the editor, or begin another with these files.
    Start(Vec<PathBuf>),
    /// The person chose there what to edit.
    Begin(Begun),
    /// The person deleted the kept edit with this id.
    Forget(u64),
    /// The videos here that were changed before become that again.
    ChangeAgain,
    /// The editor is gone.
    EditorClosed,
    /// Save the video in the editor from there.
    Save(SaveAct),
    /// The entry with this id, and what to do with it.
    Entry(EntryAct, u64),
    /// Choose something for this one alone.
    ChooseFor(QueueEntry, OwnChange),
    /// The others get what was chosen for this one.
    ShareChoices(QueueEntry),
    /// Tell the size and time of what Convert would make.
    Estimate,
    /// Put the first where the second is.
    Move(QueueEntry, QueueEntry),
    /// Take everything out of the queue.
    Clear,
    /// Something was done in the sidebar or a dialog it opened.
    Sidebar(Event),
    /// The equalizer's gains, in dB.
    Equalizer([f64; EQ_BAND_COUNT]),
    /// The menu of places opens.
    ListPlaces,
    /// Ask for the folder to save in.
    ChooseFolder,
    /// Where to save; `None` is beside each source.
    Folder(Option<PathBuf>),
    /// Save in this folder, and convert again what had no room.
    TryIn(PathBuf),
    /// Sources leave once they are converted.
    RemovesOriginals(bool),
    /// Deleting does not go through the Trash.
    SkipsTrash(bool),
    /// The computer shuts down after the conversion.
    ShutsDown(bool),
    /// It shuts down now, or stays on.
    ShutDown(bool),
    /// Ask before every option goes back to its first value.
    AskToReset,
    /// Every option goes back to its first value.
    Reset,
    /// Convert the queue.
    Convert,
    /// Stop the conversion.
    Cancel,
    /// Convert these again.
    TryAgain(Vec<QueueEntry>),
    /// Ask which originals of converted videos leave.
    AskForOriginals,
    /// The originals of these leave, as the person confirmed.
    RemoveOriginals(Vec<QueueEntry>),
    /// The file at this path goes, as the person confirmed.
    DeleteFile(PathBuf),
    /// The person closed the window. A conversion goes on without it.
    Close,
    /// The person asked the program to end.
    Quit,
    /// Stop converting, then close.
    StopAndQuit,
}

/// What may be asked of one video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryAct {
    /// Take it out of the queue.
    Remove,
    /// Play it, or what was made of it.
    Play,
    /// Let it become several files, each with the quality wanted.
    Split,
    /// Convert it now, though it already is as wanted.
    ConvertAnyway,
    /// Ask for another folder, for all that had no room in the last one.
    SaveElsewhere,
    /// Change its picture, sound and length in the editor.
    Edit,
    /// Show what may be chosen for it alone.
    ShowOptions,
    /// Tell how its conversion goes, or went.
    ShowDetails,
    /// Tell all about its file.
    Describe,
    /// Show it in the file manager.
    ShowSource,
    /// Ask before its file is deleted.
    Delete,
}

/// What other threads tell the window.
#[derive(Debug)]
pub enum Heard {
    /// The edits were written, or could not be.
    Kept,
    /// The files and folders that were opened hold this.
    Found(Gathered),
    /// The file of the entry with this id was read.
    Inspected(u64, Result<Vec<VideoSource>, Error>),
    /// The borders of the entry with this id were looked for.
    Borders(u64, Inside),
    /// The videos looked at in this turn give this.
    Estimated(u64, Call<Estimate>),
    /// The room the new videos lack.
    Lacking(Option<Lacking>),
    /// The presets there are, for the options of the entry with this id.
    Presets(u64, Vec<Listed>),
    /// The video cards and their names, for the dialog that lists them.
    Cards(Vec<(VideoCard, String)>),
    /// The same, for the dialog over the editor.
    CardsToSave(Vec<(VideoCard, String)>),
    /// The drives there are, with the room left in each where it is known.
    Drives(Vec<(PathBuf, Option<u64>)>),
    /// This much of the new video is on the drive.
    Copying(f64),
    /// The copy to the drive is over.
    Copied(Result<(), Error>),
    /// The conversion got further.
    Progress,
    /// The conversion is over.
    Finished(Vec<Outcome>),
    /// What became of the originals of these entries, one for each.
    OriginalsRemoved(Vec<u64>, Vec<Original>),
    /// A file was deleted, or was not.
    Deleted(PathBuf, Result<(), String>),
}

/// The window's state.
pub struct Window {
    root: adw::ApplicationWindow,
    parts: Parts,
    choices: Choices,
    file: SettingsFile,
    cards: Vec<VideoCard>,
    queue: Queue,
    inspection: Inspection<Vec<PathBuf>, Result<Vec<VideoSource>, Error>>,
    borders: Inspection<Arc<VideoSource>, Inside>,
    estimates: Estimates,
    input: relm4::Sender<Input>,
    shared: Rc<Shared>,
    /// The dialog a row of the sidebar opened.
    page: Option<OpenPage>,
    equalizer: glib::WeakRef<gtk::Window>,
    drives: Vec<(PathBuf, Option<u64>)>,
    lacking: Option<Lacking>,
    batch: Option<Batch<ConvertedVideo>>,
    /// The entries it converts, in the order of its job.
    converting: Vec<QueueEntry>,
    awake: Option<KeepAwake>,
    /// What the notice over the queue tells of.
    done: Option<Done>,
    /// How many times originals are on their way out.
    removing: usize,
    /// Originals leave as their videos are converted.
    removes_converted: bool,
    /// What the conversion came to, which is over once their originals are.
    outcomes: Option<Vec<Outcome>>,
    shuts_down: bool,
    unfinished: Unfinished,
    kept: KeptEdits,
    /// What was changed last could not be kept.
    is_unkept: bool,
    _kept_watch: Watch,
    /// The notice over the queue tells of the rest of an earlier conversion.
    is_resumed: bool,
    refusals: Refusals,
    editor: Editor,
    /// The video in the editor, none while it offers those kept. It closes once
    /// this is cancelled.
    editing: Option<(Option<QueueEntry>, gio::Cancellable)>,
    saving: Saving,
    closes_when_done: bool,
    /// Open details, and the entry they are of.
    details: Option<(QueueEntry, Details)>,
}

impl Component for Window {
    type CommandOutput = Heard;
    type Input = Input;
    type Output = ();
    type Init = Editor;
    type Root = adw::ApplicationWindow;
    type Widgets = ();

    fn init_root() -> Self::Root {
        least_window(ABOUT.app_name)
    }

    fn init(
        editor: Editor,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let file = SettingsFile::open(settings_path());
        let cards = video_cards();
        let mut choices = Choices::read(file.values(), &cards);
        let used = text(file.values(), PRESET);
        let mut unusable = None;
        if !used.is_empty() {
            match presets::find(&presets::folder(), used) {
                Ok(preset) => choices.preset = Some(Rc::new(preset)),
                Err(problem) => unusable = Some((used.to_owned(), problem)),
            }
        }
        root.set_default_size(choices.window_size.0, choices.window_size.1);
        root.set_maximized(choices.is_maximized);

        let input = sender.input_sender().clone();
        let removed = input.clone();
        let app = root.downgrade();
        let shared = Rc::new(Shared {
            ordering: Rc::new(Ordering {
                is_open: Cell::new(true),
                moved: Box::new(move |entry, target| {
                    let _ = input.send(Input::Move(entry, target));
                }),
                removed: Box::new(move |entry| {
                    let _ = removed.send(Input::Entry(EntryAct::Remove, entry.id()));
                }),
            }),
            play: Box::new(move |path| {
                if let Some(app) = app.upgrade().and_then(|root| root.application()) {
                    app.open(&[gio::File::for_path(path)], "");
                }
            }),
        });
        let queue = Queue::default();
        add_actions(&root, &choices, sender.input_sender());
        let parts = build(&root, &queue, &shared, sender.input_sender());
        root.connect_close_request({
            let input = sender.input_sender().clone();
            move |_| {
                let _ = input.send(Input::Close);
                glib::Propagation::Stop
            }
        });

        let heard = sender.command_sender().clone();
        let looked = heard.clone();
        let mut model = Self {
            root,
            parts,
            choices,
            file,
            cards,
            queue,
            inspection: Inspection::new(
                |paths: &Vec<PathBuf>, cancel| {
                    let open = |path: &PathBuf| VideoSource::open(path, cancel);
                    paths.iter().map(open).collect()
                },
                move |id, sources| {
                    let _ = heard.send(Heard::Inspected(id, sources));
                },
            ),
            borders: Inspection::new(
                |source: &Arc<VideoSource>, cancel| source.without_borders(cancel),
                move |id, inside| {
                    let _ = looked.send(Heard::Borders(id, inside));
                },
            ),
            estimates: Estimates::new(),
            input: sender.input_sender().clone(),
            shared,
            page: None,
            equalizer: glib::WeakRef::new(),
            drives: Vec::new(),
            lacking: None,
            batch: None,
            converting: Vec::new(),
            awake: None,
            done: None,
            removing: 0,
            removes_converted: false,
            outcomes: None,
            shuts_down: false,
            unfinished: Unfinished::open(),
            kept: KeptEdits::open(),
            is_unkept: false,
            _kept_watch: watch({
                let heard = sender.command_sender().clone();
                move || _ = heard.send(Heard::Kept)
            }),
            is_resumed: false,
            refusals: Refusals::default(),
            editor,
            editing: None,
            saving: Saving::default(),
            closes_when_done: false,
            details: None,
        };
        if model.file.was_unreadable {
            let told = i18n("Settings could not be read and were reset");
            tell(&model.root, &told, "");
        }
        if let Some((preset, problem)) = unusable {
            let title = i18n("The preset “{0}” is not in use").replace("{0}", &preset);
            tell(&model.root, &title, &problem);
        }
        let options = text(model.file.values(), OPTIONS);
        if let Err(error) = FfmpegOptions::parse(options) {
            let title = i18n("The additional FFmpeg options are not in use");
            tell(&model.root, &title, &format!("{options}\n\n{error}"));
        }
        model.show_choices();
        if let Some(rest) = model.unfinished.rest() {
            model.resume(rest);
        }
        model.show_queue();
        ComponentParts { model, widgets: () }
    }

    fn update(&mut self, input: Input, sender: ComponentSender<Self>, _: &Self::Root) {
        match input {
            Input::Open { paths, has_remote } => {
                if has_remote {
                    tell(
                        &self.root,
                        &i18n("Local files only"),
                        &i18n("Some selected files are remote. Download them before adding them."),
                    );
                }
                sender.spawn_oneshot_command(move || Heard::Found(gather(paths, is_video_file)));
            }
            Input::OpenEdited(path, edits) => {
                let found = Gathered {
                    paths: vec![path],
                    ..Gathered::default()
                };
                self.add(found, Some(&edits));
            }
            Input::Edit(path, edits, position) => self.edit_from_outside(path, &edits, position),
            Input::Save(act) => self.act_on_saving(act, &sender),
            Input::Begin(begun) => self.begin(begun),
            Input::Start(files) => self.start(files),
            Input::Forget(id) => {
                self.kept.forget(id);
                let named = |entry: &QueueEntry| entry.state().kept == Some(id);
                if let Some(entry) = self.queue.iter().find(named) {
                    entry.update(|state| state.kept = None);
                }
            }
            Input::ChangeAgain => {
                for (entry, edit) in self.queue.changed_before(self.kept.list()) {
                    Queue::change_again(&entry, edit, &self.choices);
                }
                self.queue_changed();
            }
            Input::EditorClosed => self.editor_closed(),
            Input::Edited(id, changed) => {
                let is_open = |entry: &QueueEntry| {
                    entry.state().work.is_none() || self.saving.is_of(entry)
                };
                if let Some(entry) = self.queue.find(id).filter(is_open) {
                    self.queue.change(&entry, *changed, &self.choices);
                    self.keep_edit(&entry);
                    self.queue_changed();
                }
            }
            Input::Greet => {
                if self.choices.greets && self.queue.is_empty() {
                    self.choices.greets = false;
                    self.save();
                    welcome::show(&self.root);
                }
            }
            Input::ChooseVideos => self.choose_videos(),
            Input::ChooseSourceFolder => {
                let request = FileRequest::select_folder().titled(i18n("Add a Folder"));
                let input = self.input.clone();
                present(Some(self.root.upcast_ref()), request, move |answer| {
                    let paths: Vec<_> = local_path(answer).into_iter().collect();
                    let _ = input.send(Input::Open {
                        paths,
                        has_remote: false,
                    });
                });
            }
            Input::Entry(act, id) => self.act_on(act, id, &sender),
            Input::Sidebar(Event::Card(event)) => self.parts.sidebar.handle(event),
            Input::ListPlaces => sender.spawn_oneshot_command(|| Heard::Drives(drives())),
            // What converts was decided when it began.
            Input::Move(..)
            | Input::ChooseFor(..)
            | Input::ShareChoices(_)
            | Input::Estimate
            | Input::Clear
            | Input::Sidebar(_)
            | Input::Equalizer(_)
            | Input::ChooseFolder
            | Input::Folder(_)
            | Input::TryIn(_)
            | Input::RemovesOriginals(_)
            | Input::AskToReset
            | Input::Reset
                if self.batch.is_some() => {}
            Input::Move(entry, target) => self.queue.move_to(&entry, &target),
            Input::Estimate => {
                self.estimate(&sender);
                self.measure_room(&sender);
                self.show_sum(&self.queue.to_convert().entries);
            }
            Input::Clear => {
                self.inspection.clear();
                self.borders.clear();
                self.queue.clear();
                self.stop_editing();
                self.queue_changed();
            }
            Input::ChooseFor(entry, change) => {
                let mut own = entry.state().own.clone();
                change.apply(&mut own);
                if own != entry.state().own {
                    self.give(&entry, own);
                    self.queue_changed();
                }
            }
            Input::ShareChoices(from) => {
                let own = from.state().own.clone();
                for entry in self.queue.others_to_convert(&from) {
                    let own = own.shared_with(&entry.state().own);
                    self.give(&entry, own);
                }
                self.queue_changed();
            }
            Input::Sidebar(Event::Change(change)) => self.choose(|choices| change.apply(choices)),
            Input::Sidebar(Event::Preset(preset)) => {
                let cards = self.cards.clone();
                self.choose(|choices| choices.use_preset(preset, &cards));
            }
            Input::Sidebar(Event::Open(Page::Picture)) => self.name_cards(&sender, Heard::Cards),
            Input::Sidebar(Event::Open(page)) => self.open_page(page, &[]),
            Input::Sidebar(Event::Equalizer) => self.open_equalizer(),
            Input::Equalizer(gains) => self.choose(|choices| choices.equalizer.value = gains),
            Input::ChooseFolder => self.choose_folder(|folder| Input::Folder(Some(folder))),
            Input::TryIn(folder) => {
                self.choices.folder = Some(folder);
                self.save();
                self.show_folder();
                let is_made = |entry: &QueueEntry| entry.state().made().is_some();
                let entries: Vec<_> = self.queue.iter().filter(|entry| entry.state().lacked_room()).collect();
                for entry in self.queue.iter().filter(|entry| !is_made(entry)) {
                    entry.update(|state| state.plan(&self.choices));
                }
                self.convert(entries, &sender);
            }
            Input::Folder(folder) => self.choose(|choices| choices.folder = folder),
            Input::RemovesOriginals(removes) => {
                self.choices.removes_originals = removes;
                self.save();
                for entry in self.queue.iter() {
                    entry.update(|state| state.removes_original = removes);
                }
                self.show_removal();
            }
            Input::SkipsTrash(skips) => {
                self.choices.skips_trash = skips;
                self.save();
                self.show_removal();
            }
            Input::ShutsDown(shuts_down) => {
                self.shuts_down = shuts_down;
                self.parts.band.show_ending(shuts_down);
            }
            Input::ShutDown(true) => {
                let root = self.root.clone();
                ask_system(BigSystemPowerAction::PowerOff, move |answer| {
                    if let Err(refusal) = answer {
                        tell(&root, &refusal, "");
                    }
                });
            }
            Input::ShutDown(false) => {
                self.keep_edited();
                self.root
                    .change_action_state(SHUT_DOWN, &false.to_variant());
            }
            Input::Sidebar(Event::Reset) | Input::AskToReset => self.ask(
                &i18n("Reset all settings?"),
                &i18n(
                    "Every option returns to its default, with the output folder and the deleting of originals. The list and your videos are kept.",
                ),
                &i18n("Reset"),
                Input::Reset,
            ),
            Input::Reset => self.reset(),
            Input::Convert => {
                let ready = self.queue.to_convert();
                if ready.is_forced {
                    self.force(&ready.entries);
                }
                self.convert(ready.entries, &sender);
            }
            Input::Cancel => self.cancel(),
            Input::TryAgain(entries) => {
                // Videos taken out since then stay out.
                let queued = |entry: &QueueEntry| self.queue.find(entry.id()).is_some();
                let entries = entries.into_iter().filter(queued).collect();
                self.convert(entries, &sender);
            }
            Input::AskForOriginals => {
                let input = self.input.clone();
                let spares = originals::spare(&self.queue, &self.kept);
                originals::ask(&self.root, spares, self.choices.skips_trash, move |entries| {
                    let _ = input.send(Input::RemoveOriginals(entries));
                });
            }
            Input::RemoveOriginals(mut entries) => {
                // Others may need one since the person was asked.
                let spares = originals::spare(&self.queue, &self.kept);
                let is_spare = |entry: &QueueEntry| spares.iter().any(|spare| spare.entries.contains(entry));
                entries.retain(|entry| self.batch.is_none() && is_spare(entry));
                if !entries.is_empty() {
                    self.remove_originals(&entries, true, &sender);
                }
            }
            Input::DeleteFile(path) => self.delete(path, &sender),
            Input::Close if self.is_at_work() => self.root.set_visible(false),
            Input::Quit if self.batch.is_some() => self.ask(
                &i18n("Stop the conversion?"),
                &i18n(
                    "The videos that are ready are kept. You can go on with the others when you open the converter again.",
                ),
                &i18n("Stop and Quit"),
                Input::StopAndQuit,
            ),
            Input::Quit if self.saving.is_copying() => self.ask(
                &i18n("Stop copying the video?"),
                &i18n("The new video stays on this computer, and the drive does not get it."),
                &i18n("Stop and Quit"),
                Input::StopAndQuit,
            ),
            Input::StopAndQuit if self.is_at_work() => {
                self.closes_when_done = true;
                self.cancel();
                self.saving.stop_copy();
            }
            Input::Close | Input::Quit | Input::StopAndQuit => self.close(),
        }
    }

    fn update_cmd(&mut self, heard: Heard, sender: ComponentSender<Self>, _: &Self::Root) {
        match heard {
            Heard::Found(found) => self.add(found, None),
            Heard::Inspected(id, sources) => {
                match sources {
                    Ok(sources) => {
                        self.queue.inspected(id, sources, &self.choices);
                        self.keep_begun(id);
                    }
                    Err(error) => {
                        if let Some(entry) = self.queue.refused(id) {
                            self.stop_editing_of(&entry);
                            self.root.present();
                            let name = entry.state().title();
                            self.refusals.add(&self.root, name, error.to_string());
                            if self.is_resumed && self.queue.is_empty() {
                                self.parts.say(None);
                            }
                        }
                    }
                }
                self.show_queue();
            }
            Heard::Borders(id, inside) => {
                if let Some(entry) = self.queue.find(id) {
                    entry.update(|state| {
                        state.inside = Some(inside);
                        if state.own.is_trimmed {
                            state.plan(&self.choices);
                        }
                    });
                }
                self.show_queue();
            }
            Heard::Estimated(turn, call) => {
                for ((entry, of), estimate) in self.estimates.take(turn, call) {
                    entry.update(|state| state.estimated(of, estimate, &self.choices));
                }
                self.show_queue();
            }
            Heard::Lacking(lacking) => {
                if self.lacking != lacking {
                    self.lacking = lacking;
                    self.show_sum(&self.queue.to_convert().entries);
                    self.show_saving();
                }
            }
            Heard::Presets(id, presets) => self.show_options(id, presets),
            Heard::Cards(cards) => self.open_page(Page::Picture, &cards),
            Heard::CardsToSave(cards) => self.open_save_page(Page::Picture, &cards),
            Heard::Drives(drives) => {
                self.drives = drives;
                self.show_folder();
            }
            Heard::Copying(fraction) => self.copy_got_to(fraction),
            Heard::Copied(result) => self.copied(result),
            Heard::Kept => {
                let is_unkept = self.kept.is_failing();
                if self.is_unkept != is_unkept {
                    self.is_unkept = is_unkept;
                    self.show_saving();
                }
            }
            Heard::Progress => self.show_news(&sender),
            Heard::Finished(outcomes) => self.finish(outcomes, &sender),
            Heard::OriginalsRemoved(ids, originals) => {
                self.removing -= 1;
                if let Some(done) = self.done.as_mut().filter(|_| self.batch.is_none()) {
                    let gone = originals.iter().filter(|original| !original.is_kept);
                    done.gone += gone.count();
                    done.kept += originals.iter().filter(|original| original.is_kept).count();
                }
                for (id, original) in ids.into_iter().zip(originals) {
                    if let Some(entry) = self.queue.find(id) {
                        entry.update(|state| {
                            if let Some(Ok(made)) = &mut state.outcome {
                                made.original = Some(original);
                            }
                        });
                    }
                }
                self.show_queue();
                if self.batch.is_none() {
                    self.show_outcome();
                } else if let Some(outcomes) = self.outcomes.take() {
                    self.finish(outcomes, &sender);
                }
            }
            Heard::Deleted(path, Ok(())) => {
                let mut gone: Vec<_> = self.queue.iter().collect();
                gone.retain(|entry| {
                    let state = entry.state();
                    state.path == path && state.joined.is_none()
                });
                for entry in &gone {
                    self.queue.remove(entry);
                    self.stop_editing_of(entry);
                }
                self.queue_changed();
            }
            Heard::Deleted(_, Err(problem)) => {
                let (heading, body) = not_deleted(self.choices.skips_trash, &problem);
                tell(&self.root, &heading, &body);
            }
        }
    }
}

/// The videos handed over and to be handed over.
impl Window {
    /// Add the videos of `found`, changed as `edits` say.
    fn add(&mut self, found: Gathered, edits: Option<&Edits>) {
        let (added, has_room) = self.queue.add(found.paths, edits);
        if !added.is_empty() {
            let count = added.len();
            let told = ni18n("{count} video added", "{count} videos added", count as u64);
            self.announce(&told.replace("{count}", &count.to_string()));
        }
        self.inspection.add(added);
        if self.is_resumed {
            self.show_queue();
        } else {
            self.queue_changed();
        }
        let warning = if !has_room {
            too_many()
        } else if found.is_cut {
            let most = i18n("Only the first {count} files of the folder were looked at.");
            most.replace("{count}", &SCAN_LIMIT.to_string())
        } else if let Some(folder) = found.empty.first() {
            i18n("There are no videos in “{folder}”").replace("{folder}", &file_name(folder))
        } else {
            return self.offer_changes();
        };
        self.say(Kind::Warn, &warning, None, &[]);
    }

    /// Say which videos were changed before and are here without that.
    fn offer_changes(&self) {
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

    /// Go on with what an earlier conversion left, once the person says so.
    fn resume(&mut self, rest: Rest) {
        if rest.is_edited {
            let count = rest.left.len() as u64;
            let added = self.queue.resume(rest.left);
            self.inspection.add(added);
            self.is_resumed = true;
            let title = ni18n(
                "The video you edited is here again",
                "The videos you edited are here again",
                count,
            );
            let text = ni18n(
                "It was not converted yet.",
                "They were not converted yet.",
                count,
            );
            self.say(Kind::Accent, &title, Some(&text), &[]);
            return;
        }
        let (title, text, verb) = if let Some(outcome) = rest.outcome {
            let text = i18n("The computer shut down after the conversion.");
            (outcome, text, i18n("Try Again"))
        } else {
            let left = rest.left.len();
            let left = ni18n("{count} is left.", "{count} are left.", left as u64)
                .replace("{count}", &left.to_string());
            let ready = ni18n(
                "{count} video is ready.",
                "{count} videos are ready.",
                rest.ready as u64,
            );
            let ready = ready.replace("{count}", &rest.ready.to_string());
            let title = i18n("The conversion stopped before the end");
            let text = if rest.ready > 0 {
                format!("{ready} {left}")
            } else {
                left
            };
            (title, text, i18n("Continue"))
        };
        let added = self.queue.resume(rest.left);
        self.inspection.add(added);
        self.is_resumed = true;
        let go_on = gtk::Button::builder()
            .label(verb)
            .action_name("win.convert")
            .build();
        self.say(Kind::Warn, &title, Some(&text), &[go_on]);
    }

    fn choose_videos(&self) {
        let request = FileRequest::open_files()
            .titled(i18n("Select Videos"))
            .offering_suffixes(i18n("Videos"), VIDEO_EXTENSIONS)
            .offering(i18n("All files"), &["*"]);
        let input = self.input.clone();
        present_multiple(Some(self.root.upcast_ref()), request, move |answer| {
            let files = match answer {
                Ok(files) => files,
                Err(error) => {
                    log::warn!("the videos could not be selected: {error}");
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
            EntryAct::Remove => {
                let is_running = matches!(entry.state().work, Some(Work::Running(_)));
                if entry.state().work.is_some()
                    && let Some(batch) = &mut self.batch
                    && let Some(place) = self.converting.iter().position(|one| *one == entry)
                {
                    batch.skip(place);
                }
                // One that was being converted can be again.
                if !is_running {
                    self.queue.remove(&entry);
                    self.stop_editing_of(&entry);
                    self.queue_changed();
                    if self.batch.is_some() {
                        self.keep_rest();
                    }
                }
            }
            EntryAct::Play => {
                let made = entry.state().made().and_then(|made| {
                    let (path, _) = made.videos().next()?;
                    Some(path.to_owned())
                });
                let is_joined = entry.state().joined.is_some();
                match made {
                    Some(made) => (self.shared.play)(made),
                    // Only there can it be watched before it is one file.
                    None if is_joined => self.edit(entry, 0.0),
                    None => (self.shared.play)(entry.state().path.clone()),
                }
            }
            EntryAct::SaveElsewhere => self.choose_folder(Input::TryIn),
            EntryAct::Split => {
                let split = OwnChange::new(|own| own.fitting = Some(Fitting::Files));
                let _ = self.input.send(Input::ChooseFor(entry, split));
            }
            EntryAct::ConvertAnyway => {
                let entries = vec![entry];
                self.force(&entries);
                self.convert(entries, sender);
            }
            EntryAct::Edit => self.edit(entry, 0.0),
            EntryAct::ShowOptions => sender.spawn_oneshot_command(move || {
                // The page of the presets tells of the files that are none.
                Heard::Presets(id, presets::list(&presets::folder()).presets)
            }),
            EntryAct::ShowDetails => {
                let details = conversion_details::show(&self.front(), &entry);
                self.details = Some((entry, details));
            }
            EntryAct::Describe => {
                let state = entry.state();
                let seconds = state.source().and_then(|source| source.seconds());
                show_file_information(&self.root, state.path.clone(), seconds.unwrap_or(0.0));
            }
            EntryAct::ShowSource => reveal_in_file_manager(&entry.state().path),
            EntryAct::Delete => self.ask_to_delete(&entry),
        }
    }

    /// Edit the video at `path`, added with `edits` where the list has none that
    /// began so and still is to be converted.
    fn edit_from_outside(&mut self, path: PathBuf, edits: &Edits, position: f64) {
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
    fn editor_closed(&mut self) {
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

    fn edit(&mut self, entry: QueueEntry, position: f64) {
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
    fn start(&mut self, files: Vec<PathBuf>) {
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
    fn begin(&mut self, begun: Begun) {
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
    fn keep_edit(&mut self, entry: &QueueEntry) {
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
    fn keep_begun(&mut self, id: u64) {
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
    fn stop_editing(&mut self) {
        if let Some((_, over)) = self.editing.take() {
            over.cancel();
        }
    }

    fn stop_editing_of(&mut self, entry: &QueueEntry) {
        if matches!(&self.editing, Some((Some(edited), _)) if edited == entry) {
            self.stop_editing();
        }
    }

    fn show_options(&self, id: u64, presets: Vec<Listed>) {
        let entry = self.queue.find(id).filter(|_| self.batch.is_none());
        let Some(entry) = entry.filter(|entry| entry.state().source().is_some()) else {
            return;
        };
        self.look_for_borders(&entry);
        let choose = {
            let (input, entry) = (self.input.clone(), entry.clone());
            move |change| _ = input.send(Input::ChooseFor(entry.clone(), change))
        };
        let share = {
            let (input, entry) = (self.input.clone(), entry.clone());
            move || _ = input.send(Input::ShareChoices(entry.clone()))
        };
        let presets = presets.into_iter().map(Rc::new).collect();
        let others = self.queue.others_to_convert(&entry).len();
        one_video::show(
            &self.root,
            &entry,
            &self.choices,
            presets,
            others,
            choose,
            share,
        );
    }

    /// Choose `own` for `entry` alone.
    fn give(&self, entry: &QueueEntry, own: OwnChoices) {
        entry.update(|state| {
            state.own = own;
            state.plan(&self.choices);
        });
        if entry.state().own.is_trimmed {
            self.look_for_borders(entry);
        }
    }

    /// Look for the borders of `entry`, once.
    fn look_for_borders(&self, entry: &QueueEntry) {
        let state = entry.state();
        let is_new = state.inside.is_none() && !state.looks_for_borders.replace(true);
        if let Some(source) = state.source().filter(|_| is_new) {
            self.borders.add(vec![(entry.id(), Arc::clone(source))]);
        }
    }

    /// Look at the videos whose size and time are not known, while nothing else
    /// needs the computer.
    fn estimate(&mut self, sender: &ComponentSender<Self>) {
        let is_wanted = !self.queue.is_pending()
            && !gio::PowerProfileMonitor::get_default().is_power_saver_enabled();
        let wanted = if is_wanted {
            self.queue.to_estimate(&self.choices, self.saving.asked())
        } else {
            Vec::new()
        };
        let heard = sender.command_sender().clone();
        self.estimates.look_at(wanted, move |turn, call| {
            let _ = heard.send(Heard::Estimated(turn, call));
        });
    }

    /// Find whether the new videos have room where they go.
    fn measure_room(&self, sender: &ComponentSender<Self>) {
        let choices = &self.choices;
        // Originals that are deleted make room for the videos after them.
        let gains_room = choices.removes_originals && choices.skips_trash;
        let needed = match self.saving.asked() {
            Some(entry) => needed(std::slice::from_ref(entry), choices.folder.as_deref()),
            None if gains_room => Vec::new(),
            None => needed(&self.queue.to_convert().entries, choices.folder.as_deref()),
        };
        sender.spawn_oneshot_command(move || Heard::Lacking(lacking(needed)));
    }

    fn ask_to_delete(&self, entry: &QueueEntry) {
        let path = entry.state().path.clone();
        let (heading, body, verb) = if self.choices.skips_trash {
            (
                i18n("Delete File Permanently?"),
                i18n(
                    "“{name}” will be deleted without going to the Trash and cannot be recovered.",
                ),
                i18n("Delete Permanently"),
            )
        } else {
            (
                i18n("Move File to Trash?"),
                i18n("“{name}” also leaves the list."),
                i18n("Move to Trash"),
            )
        };
        let body = body.replace("{name}", &title(&path, 0));
        self.ask(&heading, &body, &verb, Input::DeleteFile(path));
    }

    /// Take the originals of `entries` out. Unless that `is_confirmed`, one stays
    /// where its new video lacks something.
    fn remove_originals(
        &mut self,
        entries: &[QueueEntry],
        is_confirmed: bool,
        sender: &ComponentSender<Self>,
    ) {
        let made = entries.iter().filter_map(|entry| {
            let state = entry.state();
            let made = state.made()?;
            Some((entry.id(), (state.path.clone(), made.clone())))
        });
        let (ids, videos): (Vec<_>, Vec<_>) = made.unzip();
        let permanently = self.choices.skips_trash;
        let kept = [self.kept.list(), self.kept.of_others()].concat();
        let removal = Removal {
            needed: originals::needed(&self.queue, kept).into_iter().collect(),
            is_confirmed,
            permanently,
        };
        self.removing += 1;
        self.show_queue();
        sender.spawn_oneshot_command(move || {
            let take = |path: &Path| take_away(path, permanently);
            let originals = remove_sources(&videos, &removal, &take);
            Heard::OriginalsRemoved(ids, originals)
        });
    }

    fn delete(&self, path: PathBuf, sender: &ComponentSender<Self>) {
        if self.batch.is_some() {
            return;
        }
        let permanently = self.choices.skips_trash;
        // A drive may take long to answer.
        sender.spawn_oneshot_command(move || {
            let deleted = take_away(&path, permanently).map_err(|error| error.to_string());
            Heard::Deleted(path, deleted)
        });
    }
}

/// The options.
impl Window {
    fn save(&mut self) {
        let (choices, cards) = (&self.choices, &self.cards);
        self.file.save(|values| choices.write(values, cards));
    }

    /// Change what the new videos are like.
    fn choose(&mut self, change: impl FnOnce(&mut Choices)) {
        let before = self.choices.clone();
        change(&mut self.choices);
        // Showing a choice reports it too.
        if self.choices != before {
            self.save();
            self.queue.plan(&self.choices);
            self.show_choices();
            self.queue_changed();
        }
    }

    fn reset(&mut self) {
        self.close_equalizer();
        let (skips_trash, greets, window_size, is_maximized) = (
            self.choices.skips_trash,
            self.choices.greets,
            self.choices.window_size,
            self.choices.is_maximized,
        );
        self.choose(|choices| {
            *choices = Choices {
                skips_trash,
                greets,
                window_size,
                is_maximized,
                ..Choices::default()
            };
        });
    }

    fn open_page(&mut self, page: Page, cards: &[(VideoCard, String)]) {
        let input = self.input.clone();
        let place = Place::Over(self.root.upcast_ref());
        let page = OpenPage::new(page, &place, &self.choices, cards, move |event| {
            let _ = input.send(Input::Sidebar(event));
        });
        self.page = Some(page);
    }

    /// Find what the video cards are called, which a large file tells.
    fn name_cards(
        &self,
        sender: &ComponentSender<Self>,
        heard: fn(Vec<(VideoCard, String)>) -> Heard,
    ) {
        let cards = self.cards.clone();
        sender.spawn_oneshot_command(move || {
            let named = cards.into_iter().map(|card| {
                let name = card.name();
                (card, name)
            });
            heard(named.collect())
        });
    }

    fn open_equalizer(&self) {
        let input = self.input.clone();
        let gains = self.choices.equalizer.value;
        let window = present_equalizer(&self.front(), gains, move |gains| {
            let _ = input.send(Input::Equalizer(gains));
        });
        if let Some(window) = window {
            self.equalizer.set(Some(&window));
        }
    }

    fn close_equalizer(&self) {
        if let Some(window) = self.equalizer.upgrade() {
            window.close();
        }
    }

    /// Ask for a folder to save in, and act on it as `input` says.
    fn choose_folder(&self, act: impl FnOnce(PathBuf) -> Input + 'static) {
        let mut request = FileRequest::select_folder().titled(i18n("Choose Output Folder"));
        if let Some(folder) = &self.choices.folder {
            request = request.starting_in(folder);
        }
        let input = self.input.clone();
        present(Some(&self.front()), request, move |answer| {
            // Without an answer the files go where they went.
            if let Some(folder) = local_path(answer) {
                let _ = input.send(act(folder));
            }
        });
    }

    fn show_choices(&mut self) {
        self.parts.sidebar.show(&self.choices);
        self.page = self.page.take().filter(|page| page.show(&self.choices));
        if let Some(dialog) = &mut self.saving.dialog {
            dialog.asking.show_choices(&self.choices);
        }
        self.show_folder();
        self.show_removal();
    }

    /// The place of `folder` for a person, with the room left when it is a
    /// drive.
    fn place_told(&self, folder: &Path) -> String {
        let drive = self.drives.iter().find(|(drive, _)| drive == folder);
        let name = folder.file_name().map(|name| name.to_string_lossy());
        match (drive, name) {
            (Some((_, Some(room))), Some(name)) => i18n("{drive}, {size} free")
                .replace("{drive}", &name)
                .replace("{size}", &file_size(*room)),
            (Some(_), Some(name)) => name.into_owned(),
            _ => abbreviate_home(&path_text(folder)),
        }
    }

    fn show_folder(&self) {
        let foot = &self.parts.foot;
        let folder = self.choices.folder.as_deref();
        let label = folder.map_or_else(
            || i18n("Save in the same folder as the original"),
            |folder| i18n("Save to {place}").replace("{place}", &self.place_told(folder)),
        );
        let tooltip = folder.map(Path::to_string_lossy);
        let to_save = self.saving.dialog.as_ref();
        for place in std::iter::once(&foot.place).chain(to_save.map(|it| &it.asking.place)) {
            place.set_label(&label);
            place.set_tooltip_text(tooltip.as_deref());
        }
        let chosen = folder.map_or_default(path_text);
        if let Some(action) = self.root.lookup_action(SAVE_TO)
            && let Ok(action) = action.downcast::<gio::SimpleAction>()
        {
            action.set_state(&chosen.to_variant());
        }

        let last = PathBuf::from(text(self.file.values(), "output-folder"));
        let mut folders: Vec<_> = folder.map(Path::to_owned).into_iter().collect();
        if last.is_absolute() {
            folders.push(last);
        }
        folders.extend(self.drives.iter().map(|(drive, _)| drive.clone()));
        let mut offered: Vec<PathBuf> = Vec::new();
        for folder in folders {
            if !offered.contains(&folder) {
                offered.push(folder);
            }
        }
        foot.places.remove_all();
        let keys = ["converter-places", "converter-other-place"];
        big_gtk_kit::menu::append_refilled_section(&foot.places, None, keys[0], |section| {
            let same = (i18n("In the same folder as the original"), String::new());
            let others = offered
                .iter()
                .map(|folder| (self.place_told(folder), path_text(folder).into_owned()));
            for (label, place) in std::iter::once(same).chain(others) {
                let item = gio::MenuItem::new(Some(&label), None);
                let action = format!("win.{SAVE_TO}");
                item.set_action_and_target_value(Some(&action), Some(&place.to_variant()));
                section.append_item(&item);
            }
        });
        big_gtk_kit::menu::append_refilled_section(&foot.places, None, keys[1], |section| {
            section.append(Some(&i18n("Other Folder…")), Some("win.choose-folder"));
        });
    }

    /// Say when originals leave, while they do, and for where.
    fn show_removal(&self) {
        let foot = &self.parts.foot;
        let removes = self.choices.removes_originals;
        big_gtk_kit::switch::set_active(&foot.removes_originals, removes);
        foot.removal.set_visible(removes);
        let told = if self.choices.skips_trash {
            i18n("Without the Trash, only after checking each new video")
        } else {
            i18n("Only after checking each new video")
        };
        foot.removal.set_label(&told);
        self.show_spare();
    }
}

/// Converting.
impl Window {
    /// Encode `entries` even though they already are as wanted.
    fn force(&self, entries: &[QueueEntry]) {
        for entry in entries {
            entry.update(|state| {
                state.is_forced = true;
                state.plan(&self.choices);
            });
        }
    }

    fn convert(&mut self, entries: Vec<QueueEntry>, sender: &ComponentSender<Self>) {
        if self.batch.is_some() || entries.is_empty() {
            return;
        }
        self.stop_editing();
        self.run(entries, self.choices.removes_originals, sender);
    }

    /// Convert `entries` while nothing else is. Their originals leave if this
    /// `removes_originals`.
    fn run(
        &mut self,
        entries: Vec<QueueEntry>,
        removes_originals: bool,
        sender: &ComponentSender<Self>,
    ) {
        for entry in &entries {
            entry.update(|state| {
                state.outcome = None;
                state.work = Some(Work::Waiting);
                state.took = None;
                state.frames_per_second = None;
                state.log = Rc::new(Log::default());
            });
        }
        let job = VideoJob {
            entries: entries
                .iter()
                .map(|entry| entry.state().asked(&self.choices))
                .collect(),
            finds_damage: removes_originals,
        };
        self.removes_converted = removes_originals;
        self.estimates.stop();
        let pace = pace_of(&entries);
        let heard = sender.command_sender().clone();
        let running = Running::videos(job, move |call| {
            let _ = heard.send(match call {
                Call::News => Heard::Progress,
                Call::Done(outcomes) => Heard::Finished(outcomes),
            });
        });
        self.batch = Some(Batch::new(running, pace));
        self.converting = entries;
        self.is_resumed = false;
        self.keep_rest();
        self.awake = KeepAwake::new(&self.root, &i18n("Converting videos"));
        self.parts.say(None);
        self.show_running();
    }

    /// Whether a video is being converted, or copied to a drive.
    fn is_at_work(&self) -> bool {
        self.batch.is_some() || self.saving.is_copying()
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

    /// Show what is new since the last time in the videos it is about.
    fn show_news(&mut self, sender: &ComponentSender<Self>) {
        let Some(batch) = &mut self.batch else {
            return;
        };
        let mut finished = Vec::new();
        for news in batch.take_news() {
            match news {
                News::Progress(progress) => {
                    if let Some(entry) = self.converting.get(progress.entry) {
                        let begun = pace_of(std::slice::from_ref(entry));
                        entry.update(|state| {
                            let mut pace = match state.work.take() {
                                Some(Work::Running(pace)) => pace,
                                Some(Work::Waiting) | None => begun,
                            };
                            pace.reached(0, progress.fraction);
                            state.work = Some(Work::Running(pace));
                            if progress.frames_per_second.is_some() {
                                state.frames_per_second = progress.frames_per_second;
                            }
                        });
                    }
                }
                News::Log { entry, line } => {
                    if let Some(entry) = self.converting.get(entry) {
                        entry.state().log.push(&line);
                    }
                }
                News::Finished(entry, outcome) => {
                    if let Some(entry) = self.converting.get(entry) {
                        entry.update(|state| state.finish(outcome));
                        finished.push(entry.clone());
                    }
                }
            }
        }
        self.parts.band.show(Some(batch.work()));
        // What a person stops is not over, though the news says so.
        if !finished.is_empty() && !batch.work().is_cancelling {
            self.keep_rest();
            if !self.removes_converted {
                finished.clear();
            }
            for entry in &finished {
                let over = originals::over(&self.converting, entry);
                if !over.is_empty() {
                    self.remove_originals(&over, false, sender);
                }
            }
        }
        self.show_details();
        self.show_saving();
    }

    /// Keep the videos that are not over, in case the program ends before they
    /// are, and those edited that wait for another time.
    fn keep_rest(&mut self) {
        let is_ready = |entry: &&QueueEntry| entry.state().made().is_some();
        let ready = self.converting.iter().filter(is_ready).count();
        let mut left = self.converting.clone();
        left.retain(|entry| entry.state().work.is_some() && self.queue.find(entry.id()).is_some());
        left.extend(self.edited_but(&self.converting));
        self.unfinished.keep(&Rest::new(ready, &left, None));
    }

    fn finish(&mut self, outcomes: Vec<Outcome>, sender: &ComponentSender<Self>) {
        self.show_news(sender);
        if self.removing > 0 {
            self.outcomes = Some(outcomes);
            return;
        }
        let Some(batch) = self.batch.take() else {
            return;
        };
        self.awake = None;
        let done = Done::of(&self.converting, &outcomes);
        for (entry, outcome) in self.converting.drain(..).zip(outcomes) {
            // Else the news said so, and what became of the original since.
            entry.update(|state| {
                if state.work.is_some() {
                    state.finish(outcome);
                }
            });
        }
        let saved = self.saving_over();
        if self.closes_when_done {
            if !self.saving.is_copying() {
                self.close();
            }
            return;
        }
        self.keep_edited();
        self.show_running();
        self.show_queue();
        let went_well = done.failed.is_empty();
        let title = done.title();
        if let Some(title) = title
            .as_ref()
            .filter(|_| self.shuts_down && saved.is_none() && !self.saving.is_copying())
            .filter(|_| !batch.work().is_cancelling)
        {
            self.count_down(title, &done);
            self.done = Some(done);
            self.show_outcome();
            return;
        }
        self.done = Some(done);
        self.show_outcome();
        if title.is_none() {
            self.announce(&i18n("Cancelled"));
        }
        if let Some(saved) = saved.filter(|_| self.editing.is_some()) {
            self.tell_of_saving(&saved, title.as_deref(), went_well);
            return;
        }
        if let Some(title) = title {
            notify_when_away(&self.root, &title, ABOUT.app_icon, SHOW_ACTION);
        }
        if !self.root.is_visible() {
            if !went_well {
                self.root.present();
            } else if !self.saving.is_copying() {
                self.close();
            }
        }
    }

    /// Shut the computer down in a while, unless the person stops it. The next
    /// window tells of the videos that failed.
    fn count_down(&mut self, title: &str, done: &Done) {
        if !done.failed.is_empty() {
            let mut left = done.failed.clone();
            left.extend(self.edited_but(&done.failed));
            let rest = Rest::new(0, &left, Some(title.to_owned()));
            self.unfinished.keep(&rest);
        }
        self.root.present();
        let input = self.input.clone();
        count_down(&self.root, title, move |shuts_down| {
            let _ = input.send(Input::ShutDown(shuts_down));
        });
        let told = countdown_text(BigSystemPowerAction::PowerOff, COUNTDOWN_SECS);
        notify_when_away(&self.root, &told, ABOUT.app_icon, SHOW_ACTION);
    }

    /// Say what the last conversion came to.
    fn show_outcome(&self) {
        let Some((done, title)) = self
            .done
            .as_ref()
            .and_then(|done| Some((done, done.title()?)))
        else {
            return;
        };
        let folder = self.choices.folder.as_deref();
        let told = done.told(folder.map(|folder| self.place_told(folder)));
        let failed = done.failed.len();
        let kind = match (failed, done.cancelled) {
            (0, 0) => Kind::Good,
            (0, _) => Kind::Accent,
            _ => Kind::Warn,
        };
        let mut buttons = Vec::new();
        if failed > 0 {
            let again = gtk::Button::with_label(&i18n("Try Again"));
            let input = self.input.clone();
            let entries = done.failed.clone();
            again.connect_clicked(move |_| {
                let _ = input.send(Input::TryAgain(entries.clone()));
            });
            buttons.push(again);
        }
        if let Some(file) = done.files.first().cloned() {
            let show = gtk::Button::with_label(&i18n("Open Folder"));
            if failed == 0 && done.cancelled == 0 {
                show.add_css_class("suggested-action");
            }
            show.connect_clicked(move |_| reveal_in_file_manager(&file));
            buttons.push(show);
        }
        self.say(kind, &title, Some(&told), &buttons);
    }
}

/// What shows.
impl Window {
    /// Ask before `act`, named `verb`, is sent.
    fn ask(&self, heading: &str, body: &str, verb: &str, act: Input) {
        // Closing asks to go on, not to cancel what runs.
        let refusal = match act {
            Input::StopAndQuit if self.batch.is_none() => i18n("Keep Copying"),
            Input::StopAndQuit => i18n("Keep Converting"),
            _ => i18n("Cancel"),
        };
        let input = self.input.clone();
        confirm_destructive(
            Some(&self.front()),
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

    /// Have a screen reader say `text`, which others see.
    fn announce(&self, text: &str) {
        let priority = gtk::AccessibleAnnouncementPriority::Medium;
        announce_from_window(&self.root, text, priority);
    }

    /// Say `title` and `text` over the queue, with `buttons` to act on it.
    fn say(&self, kind: Kind, title: &str, text: Option<&str>, buttons: &[gtk::Button]) {
        let notice = build_notice(kind, title, text, buttons.first());
        for button in buttons.iter().skip(1) {
            button.set_valign(gtk::Align::Center);
            notice.append(button);
        }
        let words = text.map_or_else(|| title.to_owned(), |text| format!("{title}. {text}"));
        self.parts.say(Some((&notice, &words)));
    }

    fn close(&mut self) {
        self.choices.is_maximized = self.root.is_maximized();
        if !self.choices.is_maximized {
            // The size it had when it was last on screen.
            self.choices.window_size = self.root.default_size();
        }
        self.save();
        self.stop_editing();
        self.estimates.stop();
        close_after_writes(&self.root);
    }

    /// The queue is not what the last notice told of.
    fn queue_changed(&mut self) {
        if self.batch.is_none() {
            self.done = None;
            self.parts.say(None);
            self.is_resumed = false;
            self.keep_edited();
        }
        self.show_queue();
    }

    /// Keep what was changed in the videos that were not converted, for when
    /// the window opens again.
    fn keep_edited(&mut self) {
        self.unfinished.keep(&Rest::edited(&self.edited_but(&[])));
    }

    /// The videos that were changed and not converted, but for `others`.
    fn edited_but(&self, others: &[QueueEntry]) -> Vec<QueueEntry> {
        let mut edited: Vec<_> = self.queue.iter().collect();
        edited.retain(|entry| entry.state().waits_edited() && !others.contains(entry));
        edited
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
        self.parts.sidebar.widget().set_sensitive(!is_converting);
        self.parts.foot.options.set_sensitive(!is_converting);
        for name in [
            "add-files",
            "add-folder",
            "reset-settings",
            actions::SPLIT,
            actions::SAVE_ELSEWHERE,
            actions::CONVERT_ANYWAY,
            actions::SHOW_OPTIONS,
            actions::DELETE,
        ] {
            enable_action(&self.root, name, !is_converting);
        }
        for name in ["make-video", actions::EDIT] {
            enable_action(&self.root, name, self.may_edit());
        }
        enable_action(&self.root, "cancel-conversion", is_converting);
        self.parts.band.show(self.batch.as_ref().map(Batch::work));
        self.show_details();
        self.show_queue();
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
        let is_converting = self.batch.is_some();
        let page = if is_empty { "empty" } else { "videos" };
        self.parts.pages.set_visible_child_name(page);
        self.parts.acting.set_visible(!is_empty);
        self.parts.foot.widget.set_visible(!is_empty);
        enable_action(&self.root, "clear-queue", !is_empty && !is_converting);

        let ready = self.queue.to_convert();
        let count = ready.entries.len();
        let can_convert = count > 0 && !is_converting;
        // The band over the queue cancels it.
        self.parts.convert.set_visible(can_convert);
        enable_action(
            &self.root,
            "convert",
            can_convert && !self.queue.is_pending(),
        );
        let is_only_copied =
            (ready.entries.iter()).all(|entry| entry.state().fate() == Some(Fate::IsCopied));
        let label = if self.choices.only_subtitles {
            i18n("Extract Subtitles")
        } else if ready.is_forced {
            i18n("Convert Anyway")
        } else if is_only_copied {
            ni18n("Copy {count} video", "Copy {count} videos", count as u64)
        } else {
            ni18n(
                "Convert {count} video",
                "Convert {count} videos",
                count as u64,
            )
        };
        let label = label.replace("{count}", &count.to_string());
        self.parts.convert.set_label(&label);
        self.show_spare();
        let ready = if can_convert { &*ready.entries } else { &[] };
        self.show_sum(ready);
        let input = self.input.clone();
        self.estimates.changed(move || {
            let _ = input.send(Input::Estimate);
        });
        self.show_saving();
    }

    /// Offer the room of the originals that no longer serve, unless they leave
    /// by themselves.
    fn show_spare(&self) {
        let is_idle = self.batch.is_none() && self.removing == 0;
        let is_offered = is_idle
            && !self.choices.removes_originals
            && !originals::spare(&self.queue, &self.kept).is_empty();
        let foot = &self.parts.foot;
        foot.spare.set_visible(is_offered);
        foot.spare.set_label(&if self.choices.skips_trash {
            i18n("Delete Originals…")
        } else {
            i18n("Move Originals to the Trash…")
        });
    }

    /// Say what the videos to convert come to, `ready`, and how many stay.
    fn show_sum(&self, ready: &[QueueEntry]) {
        let foot = &self.parts.foot;
        let lacking = self.lacking.as_ref().filter(|_| !ready.is_empty());
        let lacking = lacking.map_or_default(too_little_room);
        foot.lacking.show(&lacking, Some(Mark::Warning));
        if !lacking.is_empty() {
            foot.sum.set_visible(false);
            foot.rest.set_visible(false);
            return;
        }
        foot.sum.set_visible(!ready.is_empty());
        let stay = self.queue.iter().filter(|entry| {
            let fate = entry.state().fate();
            matches!(fate, Some(Fate::Stays | Fate::HasNone)) && !ready.contains(entry)
        });
        let stay = if ready.is_empty() { 0 } else { stay.count() };
        foot.rest.set_visible(stay > 0);
        if stay > 0 {
            let told = if self.choices.only_subtitles {
                ni18n(
                    "{count} video without subtitles",
                    "{count} videos without subtitles",
                    stay as u64,
                )
            } else {
                ni18n(
                    "{count} video stays as it is",
                    "{count} videos stay as they are",
                    stay as u64,
                )
            };
            foot.rest
                .set_label(&told.replace("{count}", &stay.to_string()));
        }
        if self.choices.only_subtitles {
            let files = ready.iter().map(|entry| entry.state().subtitle_files());
            foot.sum.set_label(&names::subtitle_files(files.sum()));
            return;
        }
        let sum = Sum::of(ready);
        let count = ready.len();
        let told = match (sum.after, sum.takes) {
            (Some(_), Some(_)) => ni18n(
                "{count} video: from {before} to about {after}, {time}",
                "{count} videos: from {before} to about {after}, {time}",
                count as u64,
            ),
            (Some(_), None) => ni18n(
                "{count} video: from {before} to about {after}",
                "{count} videos: from {before} to about {after}",
                count as u64,
            ),
            (None, _) if self.estimates.is_running() => ni18n(
                "{count} video: {before}, working out the new size…",
                "{count} videos: {before}, working out the new size…",
                count as u64,
            ),
            (None, _) => ni18n(
                "{count} video: {before}",
                "{count} videos: {before}",
                count as u64,
            ),
        };
        let told = told
            .replace("{count}", &count.to_string())
            .replace("{before}", &file_size(sum.before))
            .replace("{after}", &sum.after.map_or_default(file_size))
            .replace("{time}", &sum.takes.map_or_default(names::rough_time));
        foot.sum.set_label(&told);
    }
}

/// What says that new videos lack room.
pub fn too_little_room(lacking: &Lacking) -> String {
    let drive = lacking.drive.as_ref().and_then(|drive| drive.file_name());
    let told = match drive {
        Some(drive) => i18n("About {size} more is needed on {drive}")
            .replace("{drive}", &drive.to_string_lossy()),
        None => i18n("About {size} more is needed on this computer"),
    };
    told.replace("{size}", &file_size(lacking.bytes))
}

/// What a list with no room left says.
fn too_many() -> String {
    i18n("The list holds up to {count} videos. The others were left out.")
        .replace("{count}", &MOST_FILES.to_string())
}

/// `entries` that begin now, by the seconds encoding them is expected to take or,
/// where that is not known of all, by how long they last.
fn pace_of(entries: &[QueueEntry]) -> Pace {
    let takes = entries.iter().map(|entry| entry.state().takes());
    let takes: Option<Vec<_>> = takes.collect();
    match takes.filter(|takes| takes.iter().any(|seconds| *seconds > 0.0)) {
        Some(takes) => Pace::expecting(takes),
        None => Pace::new(entries.iter().map(|entry| {
            let state = entry.state();
            state.seconds().unwrap_or(0.0)
        })),
    }
}

/// Files a person picked or dropped.
pub fn opened(files: &[gio::File]) -> Input {
    let paths: Vec<_> = files.iter().filter_map(FileExt::path).collect();
    Input::Open {
        has_remote: paths.len() < files.len(),
        paths,
    }
}

fn settings_path() -> PathBuf {
    big_os_kit::settings::config_home().join("big-video-converter/settings.json")
}

/// The drives there are, with the room left in each.
fn drives() -> Vec<(PathBuf, Option<u64>)> {
    let with_room = |drive: PathBuf| {
        let room = filesystem_capacity(&drive).ok();
        (drive, room.map(|room| room.available_bytes))
    };
    mounted_drives().into_iter().map(with_room).collect()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use crate::to_drive::Drive;

    use big_converter_ui::Shot;
    use big_gtk_kit::focus::holds_focus;
    use big_gtk_kit::widget_tree::descendants;
    use big_media_convert::{
        Cancel, Crop, Cut, Encoder, Fill, Music, PictureCodec, Turn, VideoSource,
    };
    use relm4::{ComponentController, Controller};

    use super::*;
    use crate::choices::{Limit, Mode};
    use crate::controls::Change;
    use crate::edits::{News, Saving};
    use crate::joined::{Joined, JoinedClip, Shape};
    use crate::on_top::{OnTop, OnTopKind};

    /// Keeps what is asked of it.
    const EDITOR: Editor = Editor {
        edit: |_, request| REQUESTED.set(Some(request)),
        start: |_, request| STARTED.set(Some(request)),
        tell: |news| TOLD.set(Some(news)),
    };

    fn open_window() -> Controller<Window> {
        window_with(EDITOR)
    }

    /// A window whose videos the processor encodes. The tests of a session
    /// share one home.
    fn window_with(editor: Editor) -> Controller<Window> {
        let window = window_off_screen(editor);
        window.widget().present();
        window
    }

    fn window_off_screen(editor: Editor) -> Controller<Window> {
        gtk::init().expect("GTK");
        adw::init().expect("libadwaita");
        let window = Window::builder().launch(editor).detach();
        window.emit(Input::Reset);
        let encoder = Change::new(|choices| choices.encoder = Encoder::Processor);
        window.emit(Input::Sidebar(Event::Change(encoder)));
        window
    }

    /// Run the main loop until `is_done`.
    fn wait(window: &Controller<Window>, what: &str, is_done: impl Fn(&Window) -> bool) {
        let started = Instant::now();
        while !is_done(&window.model()) {
            assert!(started.elapsed() < Duration::from_secs(60), "{what}");
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn open(window: &Controller<Window>, paths: &[&Path], count: usize) {
        window.emit(Input::Open {
            paths: paths.iter().map(|path| (*path).to_owned()).collect(),
            has_remote: false,
        });
        wait(window, "inspection", |window| {
            window.queue.len() == count && !window.queue.is_pending()
        });
    }

    fn act(window: &Controller<Window>, name: &str) {
        WidgetExt::activate_action(window.widget(), name, None).expect(name);
    }

    fn video(path: &Path, codec: &str, seconds: u32) {
        let source = format!("testsrc2=size=320x180:rate=25:duration={seconds}");
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", &source])
            .args(["-pix_fmt", "yuv420p", "-c:v", codec])
            .arg(path)
            .status()
            .expect("ffmpeg");
        assert!(made.success());
    }

    fn names(folder: &Path) -> Vec<String> {
        let entries = std::fs::read_dir(folder).expect("folder");
        let mut names: Vec<_> = entries
            .map(|entry| {
                let name = entry.expect("entry").file_name();
                name.into_string().expect("text")
            })
            .collect();
        names.sort_unstable();
        names
    }

    /// The buttons on what is said over the queue.
    fn offered(window: &Window) -> Vec<gtk::Button> {
        descendants(&window.parts.notices)
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .collect()
    }

    fn convert_label(window: &Window) -> String {
        window.parts.convert.label().unwrap_or_default().into()
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn only_what_is_not_as_wanted_is_converted() {
        let folder = tempfile::tempdir().expect("folder");
        let [ready, old] = ["ready.mp4", "old.avi"].map(|name| folder.path().join(name));
        video(&ready, "libx264", 1);
        video(&old, "mpeg4", 1);
        let window = open_window();
        open(&window, &[&ready, &old], 2);
        assert_eq!(convert_label(&window.model()), "Convert 1 video");
        let rest = window.model().parts.foot.rest.label();
        assert_eq!(rest, "1 video stays as it is");
        act(&window, "win.convert");
        wait(&window, "start", |window| window.batch.is_some());
        assert!(window.model().parts.band.widget().is_visible());
        assert!(!window.model().parts.sidebar.widget().is_sensitive());
        wait(&window, "end", |window| window.batch.is_none());
        let made = names(folder.path());
        assert_eq!(made, ["old.avi", "old.mp4", "ready.mp4"]);
        let model = window.model();
        assert_eq!(offered(&model).len(), 1, "the folder");
        // What is left already is as wanted.
        assert!(!model.parts.convert.is_visible());
        let entry = model.queue.iter().nth(1).expect("entry");
        assert!(matches!(entry.state().outcome, Some(Ok(_))));
        assert!(entry.state().took.is_some());
        assert!(entry.state().log.text().starts_with("$ "));
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn subtitles_alone_leave_the_video_as_it_was() {
        let folder = tempfile::tempdir().expect("folder");
        let [film, silent] = ["film.mkv", "silent.mp4"].map(|name| folder.path().join(name));
        video(&silent, "libx264", 2);
        let text = folder.path().join("text.srt");
        std::fs::write(&text, "1\n00:00:00,100 --> 00:00:01,000\nHello\n").expect("written");
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-i"])
            .arg(&silent)
            .arg("-i")
            .arg(&text)
            .args(["-c", "copy"])
            .arg(&film)
            .status()
            .expect("ffmpeg");
        assert!(made.success());
        std::fs::remove_file(&text).expect("removed");
        let window = open_window();
        open(&window, &[&film, &silent], 2);
        let only = Change::new(|choices| choices.only_subtitles = true);
        window.emit(Input::Sidebar(Event::Change(only)));
        wait(&window, "plan", |window| {
            convert_label(window) == "Extract Subtitles"
        });
        let foot = |label: fn(&Parts) -> gtk::Label| label(&window.model().parts).label();
        assert_eq!(
            foot(|parts| parts.foot.sum.clone()),
            "1 subtitle, as an .srt file"
        );
        assert_eq!(
            foot(|parts| parts.foot.rest.clone()),
            "1 video without subtitles"
        );
        act(&window, "win.convert");
        wait(&window, "start", |window| window.batch.is_some());
        wait(&window, "end", |window| window.batch.is_none());
        assert_eq!(
            names(folder.path()),
            ["film.mkv", "film.und.srt", "silent.mp4"]
        );
        let model = window.model();
        let title = model.done.as_ref().and_then(Done::title);
        assert_eq!(title.as_deref(), Some("1 subtitle file is ready"));
        assert!(
            !model.parts.foot.spare.is_visible(),
            "the film is still needed"
        );
    }

    /// From the first look at a video to its several files.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn what_a_video_takes_is_told_before_it_is_made() {
        let folder = tempfile::tempdir().expect("folder");
        let film = folder.path().join("film.avi");
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-f", "lavfi"])
            .args(["-i", "testsrc2=size=320x180:rate=25:duration=8"])
            .args(["-vf", "noise=all_strength=40:all_flags=t", "-c:v", "mpeg4"])
            .args(["-pix_fmt", "yuv420p", "-q:v", "4"])
            .arg(&film)
            .status()
            .expect("ffmpeg");
        assert!(made.success());
        let window = open_window();
        open(&window, &[&film], 1);
        let entry = window.model().queue.iter().next().expect("entry");
        let text = || entry.state().plan.as_ref().expect("a plan").text.clone();
        let sum = |window: &Window| window.parts.foot.sum.label();
        assert_eq!(text(), "Becomes MP4 in H.264");
        wait(&window, "estimate", |window| {
            sum(window).ends_with(", less than a minute")
        });
        assert!(text().contains("\u{a0}· about "), "{}", text());
        let limited = Change::new(|choices| {
            choices.limit = Limit::Custom;
            choices.custom_megabytes = 1.5;
        });
        window.emit(Input::Sidebar(Event::Change(limited)));
        let split = |window: &Window| {
            let buttons = descendants(&window.parts.pages)
                .filter_map(|widget| widget.downcast::<gtk::Button>().ok());
            let is_split = |button: &gtk::Button| {
                let label = button.label().unwrap_or_default();
                label.starts_with("Split into") && button.is_visible()
            };
            buttons.into_iter().find(is_split)
        };
        wait(&window, "offer", |window| split(window).is_some());
        split(&window.model()).expect("the button").emit_clicked();
        wait(&window, "files", |_| {
            text().contains("with your changes\u{a0}· about ")
        });
        assert!(text().ends_with(" files of up to 1.5 MB"), "{}", text());
        assert!(split(&window.model()).is_none());
    }

    /// Its own options, from the dialog to the new video.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn one_video_has_options_of_its_own() {
        let folder = tempfile::tempdir().expect("folder");
        let [plain, film] = ["plain.mp4", "film.mkv"].map(|name| folder.path().join(name));
        video(&plain, "libx264", 1);
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-i"])
            .arg(&plain)
            .args(["-f", "lavfi", "-i", "sine=d=1", "-map", "0", "-map", "1"])
            .args(["-map", "1", "-vf", "pad=320:240:0:30:black"])
            .arg(&film)
            .status()
            .expect("ffmpeg");
        assert!(made.success());
        let window = open_window();
        open(&window, &[&film, &plain], 2);
        let entries: Vec<_> = window.model().queue.iter().collect();
        window.emit(Input::Entry(EntryAct::ShowOptions, entries[0].id()));
        let root = window.widget().clone();
        wait(&window, "dialog", |_| root.visible_dialog().is_some());
        let dialog = root.visible_dialog().expect("a dialog");
        let press = |text: &str| {
            let button = descendants(&dialog)
                .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
                .find(|button| {
                    let tip = button.tooltip_text();
                    tip.or_else(|| button.label())
                        .is_some_and(|name| name == text)
                });
            button.expect(text).emit_clicked();
        };
        let trim = descendants(&dialog).find_map(|widget| widget.downcast::<adw::SwitchRow>().ok());
        let trim = trim.expect("the switch");
        wait(&window, "borders", |_| trim.is_sensitive());
        assert_eq!(trim.subtitle(), Some("From 320×240 to 320×180".into()));
        trim.set_active(true);
        press("Rotate Right");
        wait(&window, "turn", |_| entries[0].state().own.turn.is_some());
        press("Use on the Other Videos");
        wait(&window, "sharing", |window| {
            entries[1].state().inside.is_some() && !window.queue.is_pending()
        });
        let checks = descendants(&dialog).filter_map(|widget| widget.downcast().ok());
        let checks: Vec<gtk::CheckButton> = checks.collect();
        assert_eq!(checks.len(), 2, "one for each sound");
        checks[1].set_active(false);
        wait(&window, "sound", |_| {
            entries[0].state().own.left_out.is_some()
        });
        press("Done");
        wait(&window, "closing", |_| root.visible_dialog().is_none());

        act(&window, "win.convert");
        wait(&window, "start", |window| window.batch.is_some());
        wait(&window, "end", |window| window.batch.is_none());
        let opened = |name: &str| {
            let path = folder.path().join(name);
            VideoSource::open(&path, &Cancel::default()).expect("a new video")
        };
        let film = opened("film.mp4");
        assert_eq!((film.size(), film.sounds().len()), ((180, 320), 1));
        assert_eq!(opened("plain (converted).mp4").size(), (180, 320));
    }

    /// The typed options, the choices and what is told of the field.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn only_options_that_can_be_used_are_chosen() {
        let window = open_window();
        window.emit(Input::Sidebar(Event::Open(Page::Extra)));
        let root = window.widget().clone();
        let entry = || {
            let dialog = root.visible_dialog()?;
            descendants(&dialog).find_map(|widget| widget.downcast::<gtk::Entry>().ok())
        };
        wait(&window, "dialog", |_| entry().is_some());
        let entry = entry().expect("the field");
        let chosen = |window: &Window| window.choices.options.to_string();
        entry.set_text("-ss 60 -t 30");
        wait(&window, "options", |window| {
            chosen(window) == "-ss 60 -t 30"
        });
        let mut end = entry.text_length().into();
        entry.insert_text(" -i x", &mut end);
        wait(&window, "refusal", |_| entry.has_css_class("error"));
        assert_eq!(chosen(&window.model()), "-ss 60 -t 30");
        // A paste over all of it takes the old text out first.
        entry.set_text("-threads 2");
        wait(&window, "options", |window| chosen(window) == "-threads 2");
        assert_eq!(entry.text(), "-threads 2");
        let other = Change::new(|choices| {
            choices.options = FfmpegOptions::parse("-threads 1").expect("options");
        });
        window.emit(Input::Sidebar(Event::Change(other)));
        wait(&window, "field", |_| entry.text() == "-threads 1");
        assert!(!entry.has_css_class("error"));
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn the_keys_begin_on_the_chosen_size() {
        let window = open_window();
        window.emit(Input::Sidebar(Event::Open(Page::Size)));
        let root = window.widget().clone();
        let is_chosen = |focus: gtk::Widget| {
            let choice = focus.downcast::<gtk::CheckButton>();
            choice.is_ok_and(|choice| choice.is_active())
        };
        let focus = || GtkWindowExt::focus(&root);
        wait(&window, "chosen size", |_| focus().is_some_and(is_chosen));
    }

    /// From its card to the choices, and to the next start.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn a_preset_is_used_until_a_mode_is_chosen() {
        let folder = presets::folder();
        std::fs::create_dir_all(&folder).expect("folder");
        let window = open_window();
        window.emit(Input::Sidebar(Event::Open(Page::Presets)));
        let root = window.widget().clone();
        let cards = || {
            let dialog = root.visible_dialog();
            let widgets = dialog.iter().flat_map(descendants);
            let cards = widgets.filter_map(|widget| widget.downcast::<gtk::FlowBoxChild>().ok());
            cards.collect::<Vec<_>>()
        };
        wait(&window, "cards", |_| !cards().is_empty());
        let bundled = cards().len();
        let text = "[preset]\nname = \"Mine\"\n[video]\ncodec = \"h265\"";
        let own = presets::save(&folder, text, None).expect("saved");
        // The folder is watched, and one's own go first.
        wait(&window, "its card", |_| cards().len() > bundled);
        cards()[0].activate();
        let used = |window: &Window| window.choices.preset.as_ref().map(|used| used.id.clone());
        wait(&window, "use", |window| used(window).is_some());
        assert_eq!(used(&window.model()), Some(own.id.clone()));
        assert_eq!(window.model().choices.codec, Some(PictureCodec::Hevc));
        wait(&window, "closing", |_| root.visible_dialog().is_none());

        let saved = || std::fs::read_to_string(settings_path()).unwrap_or_default();
        wait(&window, "saving", |_| {
            saved().contains(&format!("\"{PRESET}\":\"{}\"", own.id))
        });
        let next = Window::builder().launch(EDITOR).detach();
        assert_eq!(used(&next.model()), Some(own.id.clone()));
        std::fs::remove_file(own.file.expect("its file")).expect("removed");
        let mode = Change::new(|choices| choices.set_mode(Mode::Universal));
        window.emit(Input::Sidebar(Event::Change(mode)));
        wait(&window, "release", |window| used(window).is_none());
        assert_eq!(window.model().choices.codec, Some(PictureCodec::H264));
    }

    /// As the player hands it over.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn an_edited_video_becomes_what_was_shown() {
        let folder = tempfile::tempdir().expect("folder");
        let ready = folder.path().join("ready.mp4");
        video(&ready, "libx264", 4);
        let window = open_window();
        let edits = Edits {
            turn: Turn::Right,
            cuts: vec![Cut {
                start: 1.0,
                stop: 2.0,
            }],
            crop: Some(Crop {
                left: 0,
                top: 0,
                width: 160,
                height: 180,
            }),
            ..Edits::NONE
        };
        window.emit(Input::OpenEdited(ready, Box::new(edits)));
        wait(&window, "inspection", |window| {
            window.queue.len() == 1 && !window.queue.is_pending()
        });
        let entry = window.model().queue.iter().next().expect("entry");
        let text = entry.state().plan.as_ref().expect("a plan").text.clone();
        assert!(
            text.ends_with("only 0:01\u{a0}· with your changes"),
            "{text}"
        );
        act(&window, "win.convert");
        wait(&window, "start", |window| window.batch.is_some());
        wait(&window, "end", |window| window.batch.is_none());
        let made = folder.path().join("ready (converted).mp4");
        let made = VideoSource::open(&made, &Cancel::default()).expect("a new video");
        assert_eq!(made.size(), (180, 160));
        assert!((made.seconds().expect("a length") - 1.0).abs() < 0.1);
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn a_video_that_is_as_wanted_is_copied_to_another_folder() {
        let folder = tempfile::tempdir().expect("folder");
        let other = tempfile::tempdir().expect("folder");
        let ready = folder.path().join("ready.mp4");
        video(&ready, "libx264", 1);
        let window = open_window();
        open(&window, &[&ready], 1);
        assert_eq!(convert_label(&window.model()), "Convert Anyway");
        window.emit(Input::Folder(Some(other.path().to_owned())));
        wait(&window, "plan", |window| {
            convert_label(window) == "Copy 1 video"
        });
        act(&window, "win.convert");
        wait(&window, "end", |window| {
            window.batch.is_none() && !offered(window).is_empty()
        });
        assert_eq!(names(other.path()), ["ready.mp4"]);
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn a_cancelled_conversion_can_start_again() {
        let folder = tempfile::tempdir().expect("folder");
        let old = folder.path().join("old.avi");
        video(&old, "mpeg4", 600);
        let window = open_window();
        open(&window, &[&old], 1);
        let convert = window.model().parts.convert.clone();
        assert!(convert.grab_focus());
        act(&window, "win.convert");
        let entry = window.model().queue.iter().next().expect("entry");
        wait(&window, "progress", |_| {
            matches!(entry.state().work, Some(Work::Running(_)))
        });
        let on_queue = || holds_focus(&window.model().parts.pages);
        assert!(on_queue(), "the button that converts took the focus along");
        let band = window.model().parts.band.widget().clone();
        assert!(band.child_focus(gtk::DirectionType::TabForward));
        act(&window, "win.cancel-conversion");
        wait(&window, "end", |window| window.batch.is_none());
        assert!(on_queue(), "the button that cancels took the focus along");
        assert_eq!(names(folder.path()), ["old.avi"]);
        let model = window.model();
        assert_eq!(convert_label(&model), "Convert 1 video");
        assert!(!model.parts.notices.is_visible());
        assert!(model.parts.sidebar.widget().is_sensitive());
        assert!(entry.state().work.is_none());
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn one_video_stops_and_the_others_go_on() {
        let folder = tempfile::tempdir().expect("folder");
        let paths = ["long.avi", "waits.avi", "old.avi"].map(|name| folder.path().join(name));
        video(&paths[0], "mpeg4", 600);
        video(&paths[1], "mpeg4", 1);
        video(&paths[2], "mpeg4", 1);
        let window = open_window();
        open(&window, &[&paths[0], &paths[1], &paths[2]], 3);
        act(&window, "win.convert");
        let entries: Vec<_> = window.model().queue.iter().collect();
        wait(&window, "progress", |_| {
            matches!(entries[0].state().work, Some(Work::Running(_)))
        });
        for entry in [&entries[1], &entries[0]] {
            window.emit(Input::Entry(EntryAct::Remove, entry.id()));
        }
        wait(&window, "end", |window| window.batch.is_none());
        let made = ["long.avi", "old.avi", "old.mp4", "waits.avi"];
        assert_eq!(names(folder.path()), made);
        let model = window.model();
        assert_eq!(model.queue.len(), 2, "the one that waited is gone");
        assert_eq!(entries[0].state().fate(), Some(Fate::Converts));
        assert_eq!(convert_label(&model), "Convert 1 video");
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn originals_leave_when_a_person_says_so() {
        let folder = tempfile::tempdir().expect("folder");
        let [part, old] = ["part.avi", "old.avi"].map(|name| folder.path().join(name));
        video(&part, "mpeg4", 2);
        video(&old, "mpeg4", 1);
        let window = open_window();
        // Tests have no Trash.
        window.emit(Input::SkipsTrash(true));
        open(&window, &[&old], 1);
        let edits = Edits {
            cuts: vec![Cut {
                start: 0.0,
                stop: 1.0,
            }],
            ..Edits::NONE
        };
        window.emit(Input::OpenEdited(part.clone(), Box::new(edits)));
        wait(&window, "inspection", |window| {
            window.queue.len() == 2 && !window.queue.is_pending()
        });
        assert!(!window.model().parts.foot.spare.is_visible());
        act(&window, "win.convert");
        wait(&window, "start", |window| window.batch.is_some());
        wait(&window, "end", |window| window.batch.is_none());
        assert!(window.model().parts.foot.spare.is_visible());

        act(&window, "win.remove-originals");
        let root = window.widget().clone();
        let dialog = || root.visible_dialog().and_downcast::<adw::AlertDialog>();
        wait(&window, "question", |_| dialog().is_some());
        let dialog = dialog().expect("a dialog");
        let checks = descendants(&dialog).filter_map(|widget| widget.downcast().ok());
        let checks: Vec<gtk::CheckButton> = checks.collect();
        let is_active: Vec<_> = checks.iter().map(CheckButtonExt::is_active).collect();
        assert_eq!(is_active, [true, false], "the part is not all of it");
        assert_eq!(dialog.response_label("go"), "Delete 1 original");
        dialog.emit_by_name_with_details::<()>("response", glib::Quark::from_str("go"), &[&"go"]);
        wait(&window, "removal", |_| names(folder.path()).len() == 3);
        assert_eq!(names(folder.path()), ["old.mp4", "part.avi", "part.mp4"]);
        wait(&window, "the other", |window| {
            window.removing == 0 && window.parts.foot.spare.is_visible()
        });
        let over = Edits {
            on_top: vec![OnTop {
                kind: OnTopKind::Photo { path: part },
                shown: Cut {
                    start: 0.0,
                    stop: 1.0,
                },
                place: [0.0, 0.0, 0.5, 0.5],
            }],
            ..Edits::NONE
        };
        let new = folder.path().join("old.mp4");
        window.emit(Input::OpenEdited(new, Box::new(over)));
        wait(&window, "one that needs it", |window| {
            !window.parts.foot.spare.is_visible()
        });
        window.emit(Input::SkipsTrash(false));
    }

    /// Guards: recovery: what a person changes while videos are converted keeps
    /// its files, in this window or another.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn originals_needed_since_the_start_stay() {
        let folder = tempfile::tempdir().expect("folder");
        let names_of = ["here.avi", "there.avi", "spare.avi"];
        let [here, there, spare] = names_of.map(|name| folder.path().join(name));
        for path in [&here, &there, &spare] {
            video(path, "mpeg4", 20);
        }
        let window = open_window();
        window.emit(Input::SkipsTrash(true));
        window.emit(Input::RemovesOriginals(true));
        open(&window, &[&here, &there, &spare], 3);
        let mut turned = Edits::NONE;
        turned.turn_by_quarter(true);
        let entry = window.model().queue.iter().nth(1).expect("entry");
        entry.update(|state| state.edits = Some(turned.clone()));
        let mut elsewhere = KeptEdits::open();
        let kept = elsewhere.keep(&entry.state()).expect("a name");
        entry.update(|state| state.edits = None);
        wait(&window, "kept edit", |_| {
            let known = KeptEdits::open().list();
            known.iter().any(|edit| edit.id == kept)
        });
        act(&window, "win.convert");
        wait(&window, "start", |window| window.batch.is_some());
        window.emit(Input::OpenEdited(here, Box::new(turned)));
        wait(&window, "end", |window| window.batch.is_none());
        let left = [
            "here.avi",
            "here.mp4",
            "spare.mp4",
            "there.avi",
            "there.mp4",
        ];
        assert_eq!(names(folder.path()), left);
        let done = window.model();
        let done = done.done.as_ref().expect("what it came to");
        assert_eq!((done.gone, done.kept), (1, 2));
        elsewhere.forget(kept);
        window.emit(Input::RemovesOriginals(false));
        window.emit(Input::SkipsTrash(false));
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn a_video_that_failed_is_tried_again() {
        let folder = tempfile::tempdir().expect("folder");
        let old = folder.path().join("old.avi");
        video(&old, "mpeg4", 1);
        let window = open_window();
        open(&window, &[&old], 1);
        // Something else has the name of the folder.
        let place = folder.path().join("place");
        std::fs::write(&place, "").expect("written");
        window.emit(Input::Folder(Some(place.clone())));
        act(&window, "win.convert");
        wait(&window, "start", |window| window.batch.is_some());
        wait(&window, "failure", |window| window.batch.is_none());
        let entry = window.model().queue.iter().next().expect("entry");
        assert!(matches!(entry.state().outcome, Some(Err(_))));
        std::fs::remove_file(&place).expect("removed");
        std::fs::create_dir(&place).expect("folder");
        offered(&window.model())[0].emit_clicked();
        wait(&window, "start", |window| window.batch.is_some());
        wait(&window, "end", |window| window.batch.is_none());
        assert_eq!(names(&place), ["old.mp4"]);
    }

    thread_local! {
        static REQUESTED: RefCell<Option<EditRequest>> = const { RefCell::new(None) };
        static STARTED: RefCell<Option<StartRequest>> = const { RefCell::new(None) };
        static TOLD: RefCell<Option<News>> = const { RefCell::new(None) };
    }

    fn application() -> adw::Application {
        let app = adw::Application::builder()
            .application_id("br.com.biglinux.VideoConverterTest")
            .build();
        app.register(gio::Cancellable::NONE).expect("a session bus");
        app
    }

    fn requested(window: &Controller<Window>) -> EditRequest {
        wait(window, "request", |_| {
            REQUESTED.with_borrow(Option::is_some)
        });
        REQUESTED.take().expect("a request")
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn editing_alone_shows_the_list_once_changed() {
        let folder = tempfile::tempdir().expect("folder");
        let old = folder.path().join("old.avi");
        video(&old, "mpeg4", 1);
        let app = application();
        let edit = |window: &Controller<Window>| {
            window.emit(Input::Edit(old.clone(), Box::new(Edits::NONE), 0.5));
            requested(window)
        };
        let off_screen = || {
            let window = window_off_screen(EDITOR);
            window.widget().set_application(Some(&app));
            WidgetExt::realize(window.widget());
            window
        };

        let window = off_screen();
        let request = edit(&window);
        assert_eq!((&request.video.path, request.position), (&old, 0.5));
        (request.closed)();
        wait(&window, "its end", |_| app.windows().is_empty());

        let window = off_screen();
        let request = edit(&window);
        let mut changed = request.video.clone();
        changed.edits.turn_by_quarter(true);
        (request.changed)(changed.clone());
        assert!(!window.widget().is_visible());
        (request.closed)();
        wait(&window, "the list", |window| window.root.is_visible());
        assert_eq!(edit(&window).video.edits, changed.edits);
        assert_eq!(window.model().queue.len(), 1);
    }

    /// What was marked in the player waits in the editor as what is changed there.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn an_edit_begun_outside_is_kept() {
        let folder = tempfile::tempdir().expect("folder");
        let old = folder.path().join("old.avi");
        video(&old, "mpeg4", 1);
        let app = application();
        let window = window_off_screen(EDITOR);
        window.widget().set_application(Some(&app));
        let kept = || window.model().kept.list();

        window.emit(Input::Edit(old.clone(), Box::new(Edits::NONE), 0.0));
        requested(&window);
        assert!(kept().is_empty(), "nothing is changed in it");
        let mut turned = Edits::NONE;
        turned.turn_by_quarter(true);
        window.emit(Input::Edit(old, Box::new(turned), 0.0));
        requested(&window);
        wait(&window, "keeping", |window| !window.kept.list().is_empty());
        let edits = kept();
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].title(), "old.avi");
        assert_eq!(edits[0].seconds, Some(1.0));
        window.model().queue.iter().for_each(|entry| {
            assert_eq!(entry.state().kept.is_some(), entry.state().is_edited());
        });
        KeptEdits::open().forget(edits[0].id);
        Unfinished::open().forget();
    }

    /// Before the first change of a video, not once it is kept itself.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn editor_hears_which_edit_leaves() {
        let folder = tempfile::tempdir().expect("folder");
        let old = folder.path().join("old.avi");
        video(&old, "mpeg4", 1);
        let mut before = Queue::default();
        let _ = before.add(vec!["/feast.mp4".into()], None);
        let feast = before.iter().next().expect("entry");
        let mut turned = Edits::NONE;
        turned.turn_by_quarter(true);
        feast.update(|state| state.edits = Some(turned));
        let mut elsewhere = KeptEdits::open();
        for _ in 0..24 {
            assert!(elsewhere.keep(&feast.state()).is_some());
        }
        let started = Instant::now();
        while KeptEdits::open().list().len() < 24 {
            assert!(started.elapsed() < Duration::from_secs(5), "not saved");
            std::thread::sleep(Duration::from_millis(5));
        }

        let app = application();
        let window = window_off_screen(EDITOR);
        window.widget().set_application(Some(&app));
        window.emit(Input::Edit(old, Box::new(Edits::NONE), 0.0));
        let request = requested(&window);
        let leaves =
            || TOLD.with_borrow(|told| told.as_ref().and_then(|news| news.making_way.clone()));
        wait(&window, "the oldest", |_| leaves().is_some());
        assert_eq!(leaves().as_deref(), Some("feast.mp4"));
        let mut changed = request.video.clone();
        changed.edits.turn_by_quarter(true);
        (request.changed)(changed);
        wait(&window, "room", |_| leaves().is_none());
        let left = window.model().kept.list();
        assert_eq!(left.len(), 24);
        assert_eq!(left[0].title(), "old.avi");
        for edit in elsewhere.list().into_iter().chain(left) {
            elsewhere.forget(edit.id);
        }
    }

    /// What the editor changes counts at once and outlives the window, and the
    /// conversion ends the editing.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn the_editor_changes_a_video_of_the_list() {
        let folder = tempfile::tempdir().expect("folder");
        let old = folder.path().join("old.avi");
        video(&old, "mpeg4", 1);
        let window = window_with(EDITOR);
        let app = application();
        window.widget().set_application(Some(&app));
        open(&window, &[&old], 1);
        let entry = window.model().queue.iter().next().expect("entry");
        let mirrored = OwnChange::new(|own| own.turn = Some((Turn::None, true)));
        window.emit(Input::ChooseFor(entry.clone(), mirrored));
        window.emit(Input::Entry(EntryAct::Edit, entry.id()));
        let request = requested(&window);
        assert_eq!(request.video.path, old);
        assert!(request.video.edits.is_mirrored);

        let mut changed = request.video.clone();
        changed.edits.turn_by_quarter(true);
        (request.changed)(changed.clone());
        wait(&window, "change", |_| entry.state().edits.is_some());
        assert_eq!(entry.state().changes().edits, changed.edits);
        assert_eq!(entry.state().own.turn, None);
        let next = Window::builder().launch(EDITOR).detach();
        let again = next.model().queue.iter().next().expect("entry");
        assert_eq!(again.state().changes().edits, changed.edits);

        act(&window, "win.convert");
        wait(&window, "start", |window| window.batch.is_some());
        assert!(request.over.is_cancelled());
        wait(&window, "end", |window| window.batch.is_none());
        assert_eq!(window.model().unfinished.rest(), None);
        let made = VideoSource::open(&folder.path().join("old.mp4"), &Cancel::default());
        assert_eq!(made.expect("a new video").size(), (180, 320));
    }

    /// It is asked for and told of over the editor, which goes on with the
    /// video meanwhile; the list never comes up.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn the_editor_saves_a_video() {
        let folder = tempfile::tempdir().expect("folder");
        let old = folder.path().join("old.avi");
        video(&old, "mpeg4", 8);
        let app = application();
        let window = window_off_screen(EDITOR);
        window.widget().set_application(Some(&app));
        WidgetExt::realize(window.widget());
        window.emit(Input::Edit(old, Box::new(Edits::NONE), 0.0));
        let request = requested(&window);
        assert!(!request.is_from_list);
        let told = || TOLD.with_borrow(|told| told.clone().expect("news"));
        assert_eq!(told().saving, Saving::No);
        let mut changed = request.video.clone();
        changed.edits.turn_by_quarter(true);
        (request.changed)(changed.clone());

        let editor = gtk::Window::new();
        editor.present();
        (request.save)(&editor);
        let shown = || -> Vec<gtk::Widget> {
            let shown = window.model();
            let shown = shown.saving.dialog.as_ref().expect("the dialog").content();
            descendants(&shown).filter(WidgetExt::is_mapped).collect()
        };
        wait(&window, "dialog", |window| window.saving.asked().is_some());
        let button = |text: &str| {
            let buttons = shown().into_iter();
            let mut buttons = buttons.filter_map(|widget| widget.downcast::<gtk::Button>().ok());
            buttons.find(|button| button.label().is_some_and(|label| label == text))
        };
        wait(&window, "plan", |_| {
            button("Save").is_some_and(|save| save.is_sensitive())
        });
        let mut entries = shown().into_iter();
        let name = entries.find_map(|widget| widget.downcast::<gtk::Entry>().ok());
        let name = name.expect("the name");
        assert_eq!(name.text(), "old");
        name.set_text("a/b");
        wait(&window, "refusal", |_| {
            button("Save").is_some_and(|save| !save.is_sensitive())
        });
        name.set_text("Natal");
        window.emit(Input::Save(SaveAct::Typed));
        wait(&window, "name", |_| {
            button("Save").is_some_and(|save| save.is_sensitive())
        });
        button("Save").expect("the button").emit_clicked();
        wait(&window, "start", |_| {
            matches!(told().saving, Saving::Running(_))
        });
        assert_eq!(told().name.as_deref(), Some("Natal"));
        assert!(!request.over.is_cancelled());
        let first = changed.clone();
        changed.edits.turn_by_quarter(true);
        (request.changed)(changed.clone());
        wait(&window, "end", |_| told().saving == Saving::Ready);
        assert!(button("Open Folder").is_some());
        assert_eq!(names(folder.path()), ["Natal.mp4", "old.avi"]);
        let made = VideoSource::open(&folder.path().join("Natal.mp4"), &Cancel::default());
        assert_eq!(first.edits.turn, Turn::Right);
        assert_eq!(made.expect("a new video").size(), (180, 320));

        let stick = tempfile::tempdir().expect("folder");
        let drives = [
            ("STICK", stick.path()),
            ("GONE", Path::new("/run/media/gone")),
        ];
        let drives = drives.map(|(name, folder)| Drive {
            name: name.to_owned(),
            folder: folder.to_owned(),
        });
        window.emit(Input::Save(SaveAct::Drives(drives.to_vec())));
        wait(&window, "drives", |_| button("Copy to GONE").is_some());
        button("Copy to GONE").expect("the button").emit_clicked();
        let told_of = |text: &str| {
            let labels = shown().into_iter();
            let mut labels = labels.filter_map(|widget| widget.downcast::<gtk::Label>().ok());
            labels.any(|label| label.label().starts_with(text))
        };
        wait(&window, "failure", |_| {
            told_of("A file or folder is not there")
        });
        button("Copy to STICK").expect("the button").emit_clicked();
        wait(&window, "copy", |_| told_of("Copied to STICK"));
        assert_eq!(names(stick.path()), ["Natal.mp4"]);
        assert!(!button("Copy to STICK").expect("the button").is_sensitive());
        window.emit(Input::Save(SaveAct::Drives(Vec::new())));
        wait(&window, "ejected", |_| button("Copy to STICK").is_none());
        assert!(told_of("Copied to STICK"));
        assert!(!told_of("Copied to STICK. Eject"));
        window.emit(Input::Save(SaveAct::Drives(drives.to_vec())));
        wait(&window, "another", |_| {
            button("Copy to STICK").is_some_and(|copy| copy.is_sensitive())
        });

        window.emit(Input::Save(SaveAct::Closed));
        wait(&window, "rest", |_| told().saving == Saving::No);
        let entry = window.model().queue.iter().next().expect("entry");
        assert_eq!(entry.state().changes().edits, changed.edits);
        assert!(entry.state().outcome.is_none(), "the last change waits");
        let next = Window::builder().launch(EDITOR).detach();
        let again = next.model().queue.iter().next().expect("entry");
        assert_eq!(again.state().title(), "Natal");
        assert!(!window.widget().is_visible());
        editor.destroy();
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn an_original_that_stays_is_told_before() {
        let folder = tempfile::tempdir().expect("folder");
        let [whole, part] = ["whole.avi", "part.avi"].map(|name| folder.path().join(name));
        for path in [&whole, &part] {
            video(path, "mpeg4", 2);
        }
        let window = open_window();
        open(&window, &[&whole], 1);
        let cut = Cut {
            start: 0.0,
            stop: 1.0,
        };
        let edits = Edits {
            cuts: vec![cut],
            ..Edits::NONE
        };
        window.emit(Input::OpenEdited(part, Box::new(edits)));
        let told = || {
            let labels = descendants(window.widget()).filter_map(|one| one.downcast().ok());
            let is_it = |one: &gtk::Label| one.is_mapped() && one.label().contains("will stay");
            labels.filter(is_it).count()
        };
        wait(&window, "both", |window| {
            window.queue.len() == 2 && !window.queue.is_pending()
        });
        assert_eq!(told(), 0);
        window.emit(Input::RemovesOriginals(true));
        wait(&window, "the one that is cut", |_| told() == 1);
        window.emit(Input::RemovesOriginals(false));
        wait(&window, "none", |_| told() == 0);
        window.emit(Input::Clear);
        wait(&window, "nothing left", |window| window.queue.is_empty());
    }

    /// Its files stay, and the next window has it with all of them.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn the_editor_joins_videos() {
        let folder = tempfile::tempdir().expect("folder");
        let [old, other] = ["old.avi", "other.avi"].map(|name| folder.path().join(name));
        for path in [&old, &other] {
            video(path, "mpeg4", 1);
        }
        let window = window_with(EDITOR);
        let app = application();
        window.widget().set_application(Some(&app));
        open(&window, &[&old], 1);
        let entry = window.model().queue.iter().next().expect("entry");
        window.emit(Input::RemovesOriginals(true));
        window.emit(Input::Entry(EntryAct::Edit, entry.id()));
        let request = requested(&window);
        let source = VideoSource::open(&other, &Cancel::default()).expect("a source");
        let sources = [&request.video.sources[..], &[Arc::new(source)]].concat();
        let joined = Joined {
            shape: Shape::Tall,
            fill: Fill::Whole,
            then: vec![JoinedClip {
                path: other,
                edits: Edits::NONE,
                fill: Fill::Covering,
            }],
        };
        let song = folder.path().join("song.wav");
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", "sine=d=1"])
            .arg(&song)
            .status()
            .expect("ffmpeg");
        assert!(made.success());
        let music = Music {
            path: song,
            volume: 0.6,
            is_lower_under_voices: true,
            repeats: true,
            starts: 0.0,
            ends: None,
        };
        (request.changed)(Edited {
            joined: Some(joined.clone()),
            music: Some(music.clone()),
            sources,
            ..request.video.clone()
        });
        wait(&window, "change", |_| entry.state().is_edited());
        assert_eq!(entry.state().title(), "old.avi and 1 more");
        assert_eq!(entry.state().seconds(), Some(2.0));
        let next = Window::builder().launch(EDITOR).detach();
        wait(&next, "inspection", |window| !window.queue.is_pending());
        let again = next.model().queue.iter().next().expect("entry");
        let kept = again.state().changes();
        assert_eq!((kept.joined, kept.music), (Some(joined), Some(music)));
        assert_eq!(again.state().seconds(), Some(2.0));

        act(&window, "win.convert");
        wait(&window, "start", |window| window.batch.is_some());
        wait(&window, "end", |window| window.batch.is_none());
        let files = ["old.avi", "old.mp4", "other.avi", "song.wav"];
        assert_eq!(names(folder.path()), files);
        let made = VideoSource::open(&folder.path().join("old.mp4"), &Cancel::default());
        let made = made.expect("a new video");
        assert_eq!(made.sounds().len(), 1);
        assert_eq!((made.size(), made.seconds()), ((180, 320), Some(2.0)));
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn the_row_shows_the_first_file_as_edited() {
        let folder = tempfile::tempdir().expect("folder");
        let [old, photo] = ["old.avi", "photo.jpg"].map(|name| folder.path().join(name));
        video(&old, "mpeg4", 1);
        let red = "color=c=red:s=160x90";
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", red])
            .args(["-frames:v", "1"])
            .arg(&photo)
            .status()
            .expect("ffmpeg");
        assert!(made.success());
        let window = window_with(EDITOR);
        let app = application();
        window.widget().set_application(Some(&app));
        open(&window, &[&old], 1);
        let picture = |window: &Window| {
            let mut pictures = descendants(&window.parts.pages)
                .filter_map(|widget| widget.downcast::<Shot>().ok());
            pictures.find_map(|shot| shot.picture())
        };
        wait(&window, "the video", |window| picture(window).is_some());
        let before = picture(&window.model());
        let entry = window.model().queue.iter().next().expect("entry");
        window.emit(Input::Entry(EntryAct::Edit, entry.id()));
        let request = requested(&window);
        let source = VideoSource::open(&photo, &Cancel::default()).expect("a source");
        let mut edited = Edited {
            path: photo,
            edits: Edits::NONE,
            joined: Some(Joined {
                shape: Shape::Wide,
                fill: Fill::Whole,
                then: Vec::new(),
            }),
            music: None,
            sources: vec![Arc::new(source)],
        };
        (request.changed)(edited.clone());
        wait(&window, "the photo", |window| {
            picture(window).is_some_and(|now| Some(now) != before)
        });
        edited.edits.turn = Turn::Right;
        (request.changed)(edited);
        wait(&window, "the photo turned", |window| {
            picture(window).is_some_and(|now| now.intrinsic_aspect_ratio() < 1.0)
        });
    }

    /// What was edited one day is there on another, in the list or not, until
    /// the person deletes it.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn an_edit_is_there_to_go_on_with() {
        let folder = tempfile::tempdir().expect("folder");
        let [old, other] = ["old.avi", "other.avi"].map(|name| folder.path().join(name));
        for path in [&old, &other] {
            video(path, "mpeg4", 1);
        }
        let app = application();
        let started = |window: &Controller<Window>| {
            window.widget().set_application(Some(&app));
            window.emit(Input::Start(Vec::new()));
            wait(window, "start", |_| STARTED.with_borrow(Option::is_some));
            STARTED.take().expect("the start page")
        };
        let window = window_with(EDITOR);
        let start = started(&window);
        assert_eq!(start.kept, []);
        let sources = [&old, &other]
            .map(|path| Arc::new(VideoSource::open(path, &Cancel::default()).expect("a source")));
        let made = Edited {
            path: old,
            edits: Edits::NONE,
            joined: Some(Joined {
                shape: Shape::Wide,
                fill: Fill::Whole,
                then: vec![JoinedClip {
                    path: other,
                    edits: Edits::NONE,
                    fill: Fill::Whole,
                }],
            }),
            music: None,
            sources: sources.to_vec(),
        };
        (start.begin)(Begun::New(Box::new(made.clone())));
        let request = requested(&window);
        assert!(request.video.is_same(&made));
        let mut turned = made;
        turned.edits.turn_by_quarter(true);
        (request.changed)(turned.clone());
        (request.home)();
        let kept = started(&window).kept;
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].title(), "old.avi and 1 more");
        assert_eq!(kept[0].seconds, Some(2.0));

        window.emit(Input::Clear);
        let next = window_with(EDITOR);
        let start = started(&next);
        assert_eq!(start.kept, kept);
        for _ in 0..2 {
            (start.begin)(Begun::Kept(kept[0].id));
            assert!(requested(&next).video.is_same(&turned));
        }
        assert_eq!(next.model().queue.len(), 1);
        (start.forget)(kept[0].id);
        assert_eq!(started(&next).kept, []);
        let entry = next.model().queue.iter().next().expect("entry");
        assert!(entry.state().is_edited(), "the list still has it");
    }

    /// A window that opens while the conversion runs sees what one after it was
    /// killed would.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn what_a_conversion_left_is_offered_again() {
        let folder = tempfile::tempdir().expect("folder");
        let [old, long] = ["old.avi", "long.avi"].map(|name| folder.path().join(name));
        video(&old, "mpeg4", 1);
        video(&long, "mpeg4", 600);
        let window = open_window();
        open(&window, &[&old, &long], 2);
        let entries: Vec<_> = window.model().queue.iter().collect();
        let turned = OwnChange::new(|own| own.turn = Some((Turn::Right, false)));
        window.emit(Input::ChooseFor(entries[1].clone(), turned));
        act(&window, "win.convert");
        wait(&window, "the first video", |_| {
            matches!(entries[1].state().work, Some(Work::Running(_)))
        });
        wait(&window, "saving", |_| {
            let rest = Unfinished::open().rest();
            rest.is_some_and(|rest| (rest.ready, rest.left.len()) == (1, 1))
        });

        let next = Window::builder().launch(EDITOR).detach();
        wait(&next, "inspection", |window| !window.queue.is_pending());
        let left: Vec<_> = next.model().queue.iter().collect();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].state().path, long);
        assert_eq!(left[0].state().own, entries[1].state().own);
        let buttons = offered(&next.model());
        assert_eq!(buttons[0].label().as_deref(), Some("Continue"));
        assert!(buttons[0].is_sensitive());

        window.emit(Input::StopAndQuit);
        wait(&window, "end", |window| window.batch.is_none());
        let rest = window.model().unfinished.rest();
        assert_eq!(rest.map(|rest| (rest.ready, rest.left.len())), Some((1, 1)));

        buttons[0].emit_clicked();
        wait(&next, "start", |window| window.batch.is_some());
        act(&next, "win.cancel-conversion");
        wait(&next, "end", |window| window.batch.is_none());
        assert_eq!(next.model().unfinished.rest(), None);
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn edits_that_wait_outlive_the_conversion_of_others() {
        let folder = tempfile::tempdir().expect("folder");
        let [long, other, gone] =
            ["long.avi", "other.avi", "gone.avi"].map(|name| folder.path().join(name));
        for (path, seconds) in [(&long, 600), (&other, 1), (&gone, 1)] {
            video(path, "mpeg4", seconds);
        }
        let window = open_window();
        for path in [&long, &other, &gone] {
            let mut edits = Edits::NONE;
            edits.turn_by_quarter(true);
            window.emit(Input::OpenEdited(path.clone(), Box::new(edits)));
        }
        wait(&window, "inspection", |window| {
            window.queue.len() == 3 && !window.queue.is_pending()
        });
        let entries: Vec<_> = window.model().queue.iter().collect();
        let left = || {
            let rest = Unfinished::open().rest();
            let left = rest.into_iter().flat_map(|rest| rest.left);
            left.map(|left| left.path).collect::<Vec<_>>()
        };
        let converted = [&entries[0], &entries[2]].map(Clone::clone).to_vec();
        window.emit(Input::TryAgain(converted));
        wait(&window, "start", |window| window.batch.is_some());
        window.emit(Input::Entry(EntryAct::Remove, entries[2].id()));
        wait(&window, "saving", |_| {
            left() == [long.clone(), other.clone()]
        });
        window.emit(Input::StopAndQuit);
        wait(&window, "end", |window| window.batch.is_none());
        assert_eq!(left(), [long, other]);
        Unfinished::open().forget();
        wait(&window, "saving", |_| left().is_empty());
    }

    /// A video changed another day and added again is offered as it was.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn changes_of_another_day_are_offered() {
        let folder = tempfile::tempdir().expect("folder");
        let [changed, plain] = ["changed.avi", "plain.avi"].map(|name| folder.path().join(name));
        for path in [&changed, &plain] {
            video(path, "mpeg4", 1);
        }
        let window = open_window();
        let mut edits = Edits::NONE;
        edits.turn_by_quarter(true);
        window.emit(Input::OpenEdited(changed.clone(), Box::new(edits.clone())));
        wait(&window, "inspection", |window| {
            window.queue.len() == 1 && !window.queue.is_pending()
        });
        let entry = window.model().queue.iter().next().expect("a video");
        window.emit(Input::Edited(entry.id(), Box::new(entry.state().changes())));
        wait(&window, "keeping", |_| entry.state().kept.is_some());
        let kept = entry.state().kept;
        window.emit(Input::Entry(EntryAct::Remove, entry.id()));
        wait(&window, "removal", |window| window.queue.is_empty());

        open(&window, &[&plain], 1);
        assert!(!window.model().parts.notices.is_visible());
        open(&window, &[&changed], 2);
        assert!(window.model().parts.notices.is_visible());
        let entry = window.model().queue.iter().last().expect("a video");
        assert_eq!(entry.state().edits, None);
        window.emit(Input::ChangeAgain);
        wait(&window, "changes", |_| entry.state().edits.is_some());
        assert_eq!(entry.state().edits, Some(edits));
        assert_eq!(entry.state().kept, kept);
        assert!(!window.model().parts.notices.is_visible());

        window.emit(Input::Forget(kept.expect("a name")));
        Unfinished::open().forget();
        wait(&window, "saving", |_| entry.state().kept.is_none());
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn missing_videos_are_not_said_to_be_back() {
        let folder = tempfile::tempdir().expect("folder");
        let gone = folder.path().join("gone.avi");
        video(&gone, "mpeg4", 1);
        let window = open_window();
        open(&window, &[&gone], 1);
        let entries: Vec<_> = window.model().queue.iter().collect();
        Unfinished::open().keep(&Rest::edited(&entries));
        wait(&window, "saving", |_| Unfinished::open().rest().is_some());
        std::fs::remove_file(&gone).expect("removed");

        let next = Window::builder().launch(EDITOR).detach();
        assert!(next.model().is_resumed);
        wait(&next, "refusal", |window| window.queue.is_empty());
        assert!(!next.model().parts.notices.is_visible());
        assert!(
            Unfinished::open().rest().is_some(),
            "the drive may come back"
        );

        // The windows of the other tests open with what is left.
        Unfinished::open().forget();
        wait(&next, "saving", |_| Unfinished::open().rest().is_none());
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn folders_give_the_videos_in_them() {
        let folder = tempfile::tempdir().expect("folder");
        let below = folder.path().join("a/b");
        std::fs::create_dir_all(&below).expect("folders");
        std::fs::create_dir(folder.path().join("empty")).expect("folder");
        video(&below.join("old.avi"), "mpeg4", 1);
        std::fs::write(below.join("notes.txt"), "x").expect("written");
        let window = open_window();
        open(&window, &[folder.path()], 1);
        assert!(!window.model().parts.notices.is_visible());
        window.emit(Input::Open {
            paths: vec![folder.path().join("empty")],
            has_remote: false,
        });
        wait(&window, "notice", |window| {
            window.parts.notices.is_visible()
        });
        assert_eq!(window.model().queue.len(), 1);
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn a_closed_window_goes_on_converting() {
        let folder = tempfile::tempdir().expect("folder");
        let old = folder.path().join("old.avi");
        video(&old, "mpeg4", 120);
        let window = open_window();
        let root = window.widget().clone();
        open(&window, &[&old], 1);
        act(&window, "win.convert");
        wait(&window, "start", |window| window.batch.is_some());
        root.close();
        wait(&window, "closing", |_| !root.is_visible());
        assert!(window.model().batch.is_some());
        wait(&window, "end", |_| {
            !gtk::Window::list_toplevels().contains(root.upcast_ref())
        });
        assert_eq!(names(folder.path()), ["old.avi", "old.mp4"]);
    }
}
