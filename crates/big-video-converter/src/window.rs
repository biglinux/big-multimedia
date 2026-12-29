//! The window: the videos, the options and what happens between them.

mod choices;
mod conversion;
mod editing;
mod saving;
mod showing;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use big_audio_effects::equalizer::EQ_BAND_COUNT;
use big_converter_ui::settings_file::text;
use big_converter_ui::{
    Batch, Details, Inspection, KeepAwake, Ordering, Refusals, SettingsFile, ask_to_delete,
    least_window, not_deleted, show_file_information, tell,
};
use big_gtk_kit::file_dialog::{FileRequest, local_path, present, present_multiple};
use big_gtk_kit::notice::Kind;
use big_media_app::desktop::{BigSystemPowerAction, reveal_in_file_manager};
use big_media_app::files::file_name;
use big_media_convert::{
    Call, ConvertedVideo, Error, Estimate, FfmpegOptions, Fitting, Original, VideoCard,
    VideoSource, video_cards,
};
use big_media_data::background::{Watch, watch};
use big_media_data::i18n::{i18n, ni18n};
use big_media_engines::media_files::{VIDEO_EXTENSIONS, is_video_file};
use big_media_runtime::app::close_after_writes;
use big_media_runtime::media::playlist::{Gathered, SCAN_LIMIT, gather};
use big_media_runtime::power::ask_system;
use gtk::{gio, glib};
use relm4::{Component, ComponentParts, ComponentSender};

use self::choices::{drives, settings_path};
use self::saving::Saving;
use self::showing::too_many;
use crate::app::ABOUT;
use crate::choices::{Choices, OPTIONS, PRESET};
use crate::done::Done;
use crate::edits::{Begun, Edited, Editor, Edits, title};
use crate::estimates::{Estimates, Lacking};
use crate::kept::KeptEdits;
use crate::layout::{SHUT_DOWN, Widgets, add_actions, build};
use crate::own_choices::OwnChange;
use crate::pages::OpenPage;
use crate::presets::{self, Listed};
use crate::queue::{Inside, Outcome, Queue, QueueEntry, Work};
use crate::queue_view::Shared;
use crate::sidebar::{Event, Page};
use crate::unfinished::{Rest, Unfinished};
use crate::{conversion_details, originals, welcome};

pub use self::saving::SaveAct;
pub use self::showing::too_little_room;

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
    widgets: Widgets,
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
    /// Writing the last change to the disk failed.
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
        let widgets = build(&root, &queue, &shared, sender.input_sender());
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
            widgets,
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
                let request = FileRequest::select_folder().titled(i18n("Add Folder"));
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
            Input::Sidebar(Event::Card(event)) => self.widgets.sidebar.handle(event),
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
                self.widgets.band.show_ending(shuts_down);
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
                &i18n("Reset All Settings?"),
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
                &i18n("Stop the Conversion?"),
                &i18n(
                    "The videos that are ready are kept. You can go on with the others when you open the converter again.",
                ),
                &i18n("Stop and Quit"),
                Input::StopAndQuit,
            ),
            Input::Quit if self.saving.is_copying() => self.ask(
                &i18n("Stop Copying the Video?"),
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
                                self.widgets.say(None);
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
            EntryAct::Delete => {
                let path = entry.state().path.clone();
                let input = self.input.clone();
                let (name, permanently) = (title(&path, 0), self.choices.skips_trash);
                ask_to_delete(&self.front(), &name, permanently, move || {
                    let _ = input.send(Input::DeleteFile(path));
                });
            }
        }
    }
}

/// What shows.
impl Window {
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
            self.widgets.say(None);
            self.is_resumed = false;
            self.keep_edited();
        }
        self.show_queue();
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
