//! Converting the list, and what became of it.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use big_converter_ui::{Batch, KeepAwake, Log, enable_action, notify_when_away};
use big_gtk_kit::notice::Kind;
use big_media_app::desktop::{BigSystemPowerAction, reveal_in_file_manager};
use big_media_convert::{Call, News, Pace, Removal, Running, VideoJob, remove_sources};
use big_media_data::i18n::i18n;
use big_media_runtime::media::playlist::take_away;
use big_media_runtime::power::{COUNTDOWN_SECS, countdown_text};
use gtk::gio;
use relm4::ComponentSender;

use super::{Heard, Input, Window};
use crate::app::{ABOUT, SHOW_ACTION};
use crate::done::Done;
use crate::estimates::{lacking, needed};
use crate::layout::Widgets;
use crate::originals;
use crate::queue::{Outcome, QueueEntry, Work};
use crate::shut_down::count_down;
use crate::unfinished::Rest;

impl Window {
    /// Look for the borders of `entry`, once.
    pub(super) fn look_for_borders(&self, entry: &QueueEntry) {
        let state = entry.state();
        let is_new = state.inside.is_none() && !state.looks_for_borders.replace(true);
        if let Some(source) = state.source().filter(|_| is_new) {
            self.borders.add(vec![(entry.id(), Arc::clone(source))]);
        }
    }

    /// Look at the videos whose size and time are not known, while nothing else
    /// needs the computer.
    pub(super) fn estimate(&mut self, sender: &ComponentSender<Self>) {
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
    pub(super) fn measure_room(&self, sender: &ComponentSender<Self>) {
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

    /// Encode `entries` even though they already are as wanted.
    pub(super) fn force(&self, entries: &[QueueEntry]) {
        for entry in entries {
            entry.update(|state| {
                state.is_forced = true;
                state.plan(&self.choices);
            });
        }
    }

    pub(super) fn convert(&mut self, entries: Vec<QueueEntry>, sender: &ComponentSender<Self>) {
        if self.batch.is_some() || entries.is_empty() {
            return;
        }
        self.stop_editing();
        self.run(entries, self.choices.removes_originals, sender);
    }

    /// Convert `entries` while nothing else is. Their originals leave if this
    /// `removes_originals`.
    pub(super) fn run(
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
        self.widgets.say(None);
        self.show_running();
    }

    /// Whether a video is being converted, or copied to a drive.
    pub(super) fn is_at_work(&self) -> bool {
        self.batch.is_some() || self.saving.is_copying()
    }

    pub(super) fn cancel(&mut self) {
        if let Some(batch) = &mut self.batch {
            let Widgets {
                band,
                convert,
                pages,
                ..
            } = &self.widgets;
            band.cancel(batch, convert, pages);
            enable_action(&self.root, "cancel-conversion", false);
        }
    }

    /// Show what is new since the last time in the videos it is about.
    pub(super) fn show_news(&mut self, sender: &ComponentSender<Self>) {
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
        self.widgets.band.show(Some(batch.work()));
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
    pub(super) fn keep_rest(&mut self) {
        let is_ready = |entry: &&QueueEntry| entry.state().made().is_some();
        let ready = self.converting.iter().filter(is_ready).count();
        let mut left = self.converting.clone();
        left.retain(|entry| entry.state().work.is_some() && self.queue.find(entry.id()).is_some());
        left.extend(self.edited_but(&self.converting));
        self.unfinished.keep(&Rest::new(ready, &left, None));
    }

    pub(super) fn finish(&mut self, outcomes: Vec<Outcome>, sender: &ComponentSender<Self>) {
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
    pub(super) fn count_down(&mut self, title: &str, done: &Done) {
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
    pub(super) fn show_outcome(&self) {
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

    /// Take the originals of `entries` out. Unless that `is_confirmed`, one stays
    /// where its new video lacks something.
    pub(super) fn remove_originals(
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

    pub(super) fn delete(&self, path: PathBuf, sender: &ComponentSender<Self>) {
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
