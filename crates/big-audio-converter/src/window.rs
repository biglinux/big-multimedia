//! The window: the queue, the options and what happens between them.

use std::cell::Cell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use big_gtk_kit::alert::Alert;
use big_gtk_kit::file_dialog::{FileRequest, local_path, present, present_multiple};
use big_media_app::desktop::reveal_in_file_manager;
use big_media_app::files::abbreviate_home;
use big_media_convert::{Cut, Format, Outcome};
use big_media_data::i18n::{i18n, ni18n};
use big_media_engines::media_files::{AUDIO_EXTENSIONS, VIDEO_EXTENSIONS};
use big_media_engines::url::path_text;
use big_media_runtime::settings::saving::after_writes;
use big_media_widgets::time::duration_hms;
use big_relm4_components::feedback::confirm::confirm_destructive;
use gtk::{gio, glib};
use relm4::{Component, ComponentParts, ComponentSender};

use crate::batch::{self, Batch, News};
use crate::choices::{Choices, ChoicesFile};
use crate::inspection::{Answer, Inspection};
use crate::layout::{Parts, add_actions, build};
use crate::queue::{Queue, QueueEntry, to_convert};
use crate::queue_view::{Shared, actions};
use crate::sidebar::{Change, Event, Session};

/// The narrowest window: the sidebar over the queue.
const LEAST_SIZE: (i32, i32) = (440, 480);
/// Refused files named in one message.
const MOST_NAMED: usize = 5;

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
    /// The person closed the window.
    Close,
    /// Stop converting, then close.
    StopAndClose,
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
    /// Tell all about its file.
    Describe,
    /// Ask before its file is deleted.
    Delete,
}

/// What other threads tell the window.
#[derive(Debug)]
pub enum Heard {
    /// A file of the queue was read.
    Inspected(Answer),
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
    file: ChoicesFile,
    /// The marked parts are taken out. Not saved: marks do not outlive the
    /// window, and the next one's would be cut out unasked.
    removes_cuts: bool,
    joins_files: bool,
    /// Another program asked for the parts in one file, in the order of the
    /// source: so it is until the person chooses, without being saved.
    is_handed_over: bool,
    queue: Queue,
    inspection: Inspection,
    shared: Rc<Shared>,
    batch: Option<Batch>,
    /// Keeps the computer awake while it converts.
    inhibited: Option<u32>,
    follow_up: Option<FollowUp>,
    /// Files that could not be added, and why.
    refused: Vec<(String, String)>,
    refusal: Option<Alert>,
    closes_when_done: bool,
    may_close: Rc<Cell<bool>>,
}

impl std::fmt::Debug for Window {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Window").finish_non_exhaustive()
    }
}

impl Component for Window {
    type CommandOutput = Heard;
    type Input = Input;
    type Output = ();
    type Init = ();
    type Root = adw::ApplicationWindow;
    type Widgets = ();

    fn init_root() -> Self::Root {
        adw::ApplicationWindow::builder()
            .title("Big Audio Converter")
            .width_request(LEAST_SIZE.0)
            .height_request(LEAST_SIZE.1)
            .build()
    }

    fn init((): (), root: Self::Root, sender: ComponentSender<Self>) -> ComponentParts<Self> {
        let path = big_os_kit::settings::config_home().join("audio-converter/config.json");
        let (choices, file) = ChoicesFile::open(path);
        root.set_default_size(choices.window_size.0, choices.window_size.1);
        root.set_maximized(choices.is_maximized);

        let input = sender.input_sender().clone();
        let shared = Rc::new(Shared {
            is_converting: Cell::new(false),
            skips_trash: Cell::new(choices.skips_trash),
            moved: Box::new(move |entry, target| {
                let _ = input.send(Input::Move(entry, target));
            }),
        });
        let queue = Queue::default();
        add_actions(&root, &choices, sender.input_sender());
        let parts = build(&root, &queue, &shared, sender.input_sender());
        let heard = sender.command_sender().clone();
        let may_close = Rc::new(Cell::new(false));
        root.connect_close_request({
            let input = sender.input_sender().clone();
            let may_close = Rc::clone(&may_close);
            move |_| {
                if may_close.get() {
                    return glib::Propagation::Proceed;
                }
                let _ = input.send(Input::Close);
                glib::Propagation::Stop
            }
        });

        let model = Self {
            root,
            parts,
            choices,
            removes_cuts: false,
            joins_files: false,
            is_handed_over: false,
            queue,
            inspection: Inspection::new(move |answer| {
                let _ = heard.send(Heard::Inspected(answer));
            }),
            shared,
            batch: None,
            inhibited: None,
            follow_up: None,
            refused: Vec::new(),
            refusal: None,
            closes_when_done: false,
            may_close,
            file,
        };
        if model.file.was_unreadable {
            model.toast(&i18n("Settings could not be read and were reset"));
        }
        model.show_choices();
        model.show_queue();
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
                    self.tell(
                        &i18n("Local files only"),
                        &i18n("Some selected files are remote. Download them before adding them."),
                    );
                }
                self.add(paths, marked);
            }
            Input::ChooseFiles => self.choose_files(&sender),
            Input::Entry(act, id) => self.act_on(act, id, &sender),
            Input::Move(entry, target) if self.batch.is_none() => {
                self.queue.move_to(&entry, &target);
            }
            Input::Move(..) => {}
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
                    self.queue.clear();
                    self.queue_changed();
                }
            }
            Input::Sidebar(Event::Card(event)) => self.parts.sidebar.handle(event),
            Input::Sidebar(Event::Change(change)) => self.change(change),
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
                    "Format, quality, output folder, deleting originals, cutting, effects and equalizer return to their defaults. The queue and your source files are kept.",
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
                    let queued: HashSet<_> = self.queue.iter().collect();
                    let entries = entries.into_iter().filter(|entry| queued.contains(entry));
                    self.convert(entries.collect(), &sender);
                }
                None => {}
            },
            Input::DeleteFile(path) => self.delete(path, &sender),
            Input::Close if self.batch.is_some() => self.ask(
                &i18n("Stop the conversion?"),
                &i18n(
                    "Closing the window stops the conversion in progress. Files that already finished are kept.",
                ),
                &i18n("Stop and Close"),
                Input::StopAndClose,
                &sender,
            ),
            Input::StopAndClose if self.batch.is_some() => {
                self.closes_when_done = true;
                self.cancel();
            }
            Input::Close | Input::StopAndClose => self.close(),
        }
    }

    fn update_cmd(&mut self, heard: Heard, _: ComponentSender<Self>, _: &Self::Root) {
        match heard {
            Heard::Inspected((id, Ok(tracks))) => {
                let before = self.queue.len();
                self.queue.inspected(id, &tracks);
                if self.queue.len() != before {
                    self.show_choices();
                }
                self.show_queue();
            }
            Heard::Inspected((id, Err(error))) => {
                if let Some(entry) = self.queue.refused(id) {
                    let name = entry.state().title().to_owned();
                    self.refuse(name, error.to_string());
                    self.show_choices();
                    self.show_queue();
                }
            }
            Heard::Progress => {
                if let Some(batch) = &mut self.batch {
                    for (entry, fraction) in batch.progress() {
                        entry.update(|state| state.progress = Some(fraction));
                    }
                    self.show_summary();
                }
            }
            Heard::Finished(outcomes) => self.finish(outcomes),
            Heard::Deleted(path, Ok(())) => {
                self.queue.remove_file(&path);
                self.queue_changed();
            }
            Heard::Deleted(_, Err(problem)) => {
                self.tell(
                    &i18n("Could not move the file to Trash"),
                    &format!("{}\n\n{problem}", i18n("The file could not be deleted.")),
                );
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
        }
    }

    /// The choices as they apply now.
    fn applied(&self) -> Choices {
        let mut choices = self.choices.clone();
        if self.is_handed_over {
            choices.in_marked_order = false;
            choices.joins_cuts = true;
        }
        choices
    }

    fn save(&mut self) {
        self.file.save(&self.choices);
    }

    fn toast(&self, text: &str) {
        let toast = adw::Toast::builder().title(text).use_markup(false).build();
        self.parts.toasts.add_toast(toast);
    }

    fn tell(&self, heading: &str, body: &str) -> Alert {
        let alert = Alert::new(Some(&self.root), Some(heading), Some(body));
        alert.add_response("ok", &i18n("OK"));
        alert.set_default_response(Some("ok"));
        alert.dialog().set_close_response("ok");
        alert.present();
        alert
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
        let refusal = if matches!(act, Input::StopAndClose) {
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

    fn add(&mut self, paths: Vec<PathBuf>, marked: Option<(Vec<Cut>, bool)>) {
        if self.batch.is_some() {
            self.toast(&i18n(
                "Wait for the conversion to finish before adding files",
            ));
            return;
        }
        let named = if marked.is_some() {
            paths.clone()
        } else {
            Vec::new()
        };
        let (added, has_room) = self.queue.add(paths);
        if !has_room {
            let limit =
                i18n("The queue limit is 10,000 files. Convert this batch before adding more.");
            self.toast(&limit);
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
                let name = path.file_name().unwrap_or(path.as_os_str());
                let text = i18n(
                    "“{name}” was already in the queue: the new segments replaced the ones it had",
                );
                self.toast(&text.replace("{name}", &name.to_string_lossy()));
            }
        }
        if is_marked {
            // The parts are handed over to be kept.
            self.removes_cuts = false;
            self.is_handed_over |= join;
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
        let Some(entry) = self.queue.iter().find(|entry| entry.id() == id) else {
            return;
        };
        match act {
            EntryAct::Remove => {
                self.queue.remove(&entry);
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
            EntryAct::Describe => crate::file_information::show(&self.root, &entry),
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
        let name = path.file_name().unwrap_or(path.as_os_str());
        let body = body.replace("{name}", &name.to_string_lossy());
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
            let deleted = batch::remove(&path, permanently).map_err(|error| error.to_string());
            let _ = heard.send(Heard::Deleted(path, deleted));
        });
    }

    fn change(&mut self, change: Change) {
        if self.is_handed_over && matches!(change, Change::MarkedOrder(_) | Change::JoinsCuts(_)) {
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
            self.is_handed_over = false;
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
            ..Choices::default()
        };
        self.removes_cuts = false;
        self.joins_files = false;
        self.is_handed_over = false;
        self.save();
        self.show_choices();
    }

    fn convert(&mut self, entries: Vec<QueueEntry>, sender: &ComponentSender<Self>) {
        if self.batch.is_some() || self.queue.is_pending() || entries.is_empty() {
            return;
        }
        for entry in self.queue.iter() {
            entry.update(|state| state.outcome = None);
        }
        for entry in &entries {
            entry.update(|state| state.progress = Some(0.0));
        }
        let choices = self.applied();
        let joins = self.session().is_joining(choices.format);
        let job = choices.job(to_convert(&entries), self.removes_cuts, joins);
        let heard = sender.command_sender().clone();
        self.batch = Some(Batch::start(entries, job, move |news| {
            let _ = heard.send(match news {
                News::Progress => Heard::Progress,
                News::Finished(outcomes) => Heard::Finished(outcomes),
            });
        }));
        if let Some(app) = self.root.application() {
            let kept_awake =
                gtk::ApplicationInhibitFlags::SUSPEND | gtk::ApplicationInhibitFlags::IDLE;
            let reason = i18n("Converting audio");
            let cookie = app.inhibit(Some(&self.root), kept_awake, Some(&reason));
            self.inhibited = Some(cookie);
        }
        self.parts.banner.set_revealed(false);
        self.show_running();
        self.show_summary();
    }

    fn cancel(&self) {
        if let Some(batch) = &self.batch {
            batch.cancel();
            self.parts.convert.set_label(&i18n("Cancelling…"));
            self.enable("cancel-conversion", false);
        }
    }

    fn finish(&mut self, outcomes: Vec<Outcome>) {
        let Some(batch) = self.batch.take() else {
            return;
        };
        if let (Some(app), Some(cookie)) = (self.root.application(), self.inhibited.take()) {
            app.uninhibit(cookie);
        }
        let mut unfinished = Vec::new();
        let mut output = None;
        let count = outcomes.len();
        for (entry, outcome) in batch.entries.iter().zip(outcomes) {
            let mut is_gone = false;
            match &outcome {
                Ok(made) => {
                    output = output.or_else(|| made.outputs.first().cloned());
                    is_gone = made
                        .original
                        .as_ref()
                        .is_some_and(|original| !original.is_kept);
                }
                Err(_) => unfinished.push(entry.clone()),
            }
            if is_gone {
                // Nothing is left to convert again.
                self.queue.remove(entry);
            } else {
                entry.update(|state| {
                    state.progress = None;
                    state.outcome = Some(outcome);
                });
            }
        }
        if self.closes_when_done {
            self.close();
            return;
        }
        self.show_running();
        self.show_choices();
        self.show_queue();
        self.show_outcome(count, unfinished, output);
    }

    fn show_outcome(&mut self, count: usize, unfinished: Vec<QueueEntry>, output: Option<PathBuf>) {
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
        banner.set_title(&title);
        banner.set_revealed(true);
        if !self.root.is_active()
            && let Some(app) = self.root.application()
        {
            app.send_notification(Some("conversion"), &gio::Notification::new(&title));
        }
    }

    fn close(&mut self) {
        self.choices.is_maximized = self.root.is_maximized();
        if !self.choices.is_maximized {
            self.choices.window_size = (self.root.width(), self.root.height());
        }
        self.save();
        let root = self.root.clone();
        let may_close = Rc::clone(&self.may_close);
        after_writes(move || {
            may_close.set(true);
            root.close();
        });
    }

    /// Name a file that could not be added, with those before it while their
    /// message is open.
    fn refuse(&mut self, name: String, reason: String) {
        let open = self
            .refusal
            .as_ref()
            .filter(|alert| alert.is_current() && alert.dialog().is_visible());
        if open.is_none() {
            self.refused.clear();
        }
        self.refused.push((name, reason));
        let from = self.refused.len().saturating_sub(MOST_NAMED);
        let mut told: Vec<_> = self.refused[from..]
            .iter()
            .map(|(name, reason)| format!("{name}\n{reason}"))
            .collect();
        told.push(i18n(
            "Other valid files remain in the queue. Check these files and add them again.",
        ));
        let body = told.join("\n\n");
        if let Some(alert) = open {
            alert.dialog().set_body(&body);
        } else {
            self.refusal = Some(self.tell(&i18n("Some Files Could Not Be Added"), &body));
        }
    }

    /// The queue has other files than the last conversion told of.
    fn queue_changed(&mut self) {
        self.parts.banner.set_revealed(false);
        self.show_choices();
        self.show_queue();
    }

    fn show_choices(&self) {
        let choices = self.applied();
        self.parts.sidebar.show(&choices, self.session());
        let count = if choices.format == Format::Original {
            0
        } else {
            usize::from(choices.standard_volume) + usize::from(choices.compressor > 0)
        };
        let adjustments = ni18n("{count} adjustment", "{count} adjustments", count as u64)
            .replace("{count}", &count.to_string());
        self.parts.adjustments.set_label(&adjustments);
        self.parts.adjustments.set_visible(count > 0);
        self.parts
            .sidebar_button
            .update_property(&[gtk::accessible::Property::Description(&adjustments)]);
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
        self.parts.place.set_selected(u32::from(folder.is_some()));
        self.parts.folder.set_visible(folder.is_some());
        let shown = folder.map(|folder| abbreviate_home(&path_text(folder)));
        self.parts
            .folder_name
            .set_label(shown.as_deref().unwrap_or_default());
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
        self.shared.is_converting.set(is_converting);
        if is_converting {
            self.parts.sidebar.close();
        }
        self.parts.sidebar.widget().set_sensitive(!is_converting);
        self.parts.destination.set_sensitive(!is_converting);
        for name in [
            "add-files",
            "reset-settings",
            actions::REMOVE,
            actions::DELETE,
        ] {
            self.enable(name, !is_converting);
        }
        self.enable("cancel-conversion", is_converting);
        self.show_convert();
    }

    fn enable(&self, name: &str, is_enabled: bool) {
        let action = self.root.lookup_action(name);
        if let Some(action) = action.and_downcast::<gio::SimpleAction>() {
            action.set_enabled(is_enabled);
        }
    }

    fn show_convert(&self) {
        let count = self.queue.len();
        let is_converting = self.batch.is_some();
        let button = &self.parts.convert;
        self.enable("clear-queue", count > 0 && !is_converting);
        self.enable(
            "convert",
            count > 0 && !is_converting && !self.queue.is_pending(),
        );
        button.set_visible(count > 0);
        if is_converting {
            button.set_action_name(Some("win.cancel-conversion"));
            button.set_label(&i18n("Cancel"));
            button.remove_css_class("suggested-action");
            return;
        }
        let label = if self.session().is_joining(self.choices.format) {
            ni18n("Join %d file", "Join %d files", count as u64)
        } else {
            ni18n("Convert %d file", "Convert %d files", count as u64)
        };
        button.set_label(&label.replace("%d", &count.to_string()));
        button.set_action_name(Some("win.convert"));
        button.add_css_class("suggested-action");
    }

    fn show_queue(&self) {
        let page = if self.queue.is_empty() {
            "empty"
        } else {
            "files"
        };
        self.parts.pages.set_visible_child_name(page);
        self.parts.clear.set_visible(self.queue.len() > 1);
        self.show_convert();
        self.show_summary();
    }

    /// The queue's size and length, or how far its conversion got.
    fn show_summary(&self) {
        let label = &self.parts.summary;
        if let Some(batch) = &self.batch {
            let total = batch.entries.len();
            let fraction = batch.fraction();
            let current = ((fraction * total as f64) as usize + 1).min(total);
            let text = i18n("Converting {current} of {total} · {percent}%")
                .replace("{current}", &current.to_string())
                .replace("{total}", &total.to_string())
                .replace("{percent}", &((fraction * 100.0) as u32).to_string());
            label.set_label(&text);
            label.set_visible(true);
            return;
        }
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
            !window.queue.is_empty() && !window.queue.is_pending()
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
        let title = window.model().parts.banner.title();
        assert_eq!(title, "1 file converted");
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
        assert!(model.refusal.is_some());
        assert!(!model.parts.sidebar.can_join());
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
        assert_eq!(
            window.model().parts.convert.label().as_deref(),
            Some("Cancel")
        );
        assert!(!window.model().parts.sidebar.widget().is_sensitive());
        WidgetExt::activate_action(window.widget(), "win.cancel-conversion", None).expect("cancel");
        wait(&window, "end", |window| window.batch.is_none());
        assert_eq!(names(folder.path()), ["song.flac"]);
        let model = window.model();
        assert!(model.parts.convert.is_sensitive());
        assert!(model.parts.sidebar.widget().is_sensitive());
        assert!(matches!(model.follow_up, Some(FollowUp::TryAgain(_))));
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn closing_while_converting_stops_first() {
        let folder = tempfile::tempdir().expect("folder");
        let song = folder.path().join("song.flac");
        tone(&song, 1200);
        let window = open_window();
        open(&window, &[&song], None);
        window.emit(Input::Convert);
        wait(&window, "start", |window| window.batch.is_some());
        window.widget().close();
        wait(&window, "question", |window| {
            window.root.visible_dialog().is_some()
        });
        assert!(window.widget().is_visible());
        let root = window.widget().clone();
        let question = root.visible_dialog().expect("question");
        descendants(&question)
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .find(|button| button.label().as_deref() == Some("Stop and Close"))
            .expect("button")
            .emit_clicked();
        wait(&window, "close", |_| !root.is_visible());
        assert_eq!(names(folder.path()), ["song.flac"]);
    }
}
