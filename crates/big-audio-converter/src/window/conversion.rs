//! Converting the list, and what became of it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use big_converter_ui::{Batch, KeepAwake, Log, enable_action, notify_when_away, originals_told};
use big_media_convert::{Call, News, Outcome, Pace, Running};
use big_media_data::i18n::{i18n, ni18n};
use big_media_runtime::media::playlist::take_away;
use gtk::gio;
use relm4::ComponentSender;

use super::{FollowUp, Heard, Window};
use crate::app::{ABOUT, SHOW_ACTION};
use crate::layout::Widgets;
use crate::queue::{Queue, QueueEntry, to_convert};

impl Window {
    pub(super) fn convert(&mut self, entries: Vec<QueueEntry>, sender: &ComponentSender<Self>) {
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
        self.widgets.banner.set_revealed(false);
        self.show_running();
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

    /// Show what is new since the last time in the entries it is about.
    pub(super) fn show_news(&mut self) {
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
        self.widgets.band.show(Some(batch.work()));
        self.show_details();
    }

    pub(super) fn finish(&mut self, outcomes: Vec<Outcome>, sender: &ComponentSender<Self>) {
        self.show_news();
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
        self.show_details();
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
        let banner = &self.widgets.banner;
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

    pub(super) fn list_outputs(&mut self) {
        let outputs = match self.preview.outputs() {
            Ok(outputs) => outputs,
            Err(problem) => {
                log::warn!("the audio outputs are not known: {problem}");
                return;
            }
        };
        let menu = &self.widgets.outputs;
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
