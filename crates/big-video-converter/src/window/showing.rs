//! What the window shows of the list, and what it says.

use adw::prelude::*;
use big_converter_ui::{Batch, MOST_FILES, enable_action};
use big_gtk_kit::notice::{Kind, build as build_notice};
use big_media_data::i18n::{i18n, ni18n};
use big_relm4_components::feedback::announce::announce_from_window;
use big_relm4_components::feedback::confirm::confirm_destructive;
use big_relm4_components::text::file_size;

use super::{Input, Window};
use crate::estimates::{Lacking, Sum};
use crate::plan::Fate;
use crate::queue::QueueEntry;
use crate::queue_view::{Mark, actions};
use crate::{conversion_details, names, originals};

impl Window {
    /// Ask before `act`, named `verb`, is sent.
    pub(super) fn ask(&self, heading: &str, body: &str, verb: &str, act: Input) {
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
    pub(super) fn announce(&self, text: &str) {
        let priority = gtk::AccessibleAnnouncementPriority::Medium;
        announce_from_window(&self.root, text, priority);
    }

    /// Say `title` and `text` over the queue, with `buttons` to act on it.
    pub(super) fn say(&self, kind: Kind, title: &str, text: Option<&str>, buttons: &[gtk::Button]) {
        let notice = build_notice(kind, title, text, buttons.first());
        for button in buttons.iter().skip(1) {
            button.set_valign(gtk::Align::Center);
            notice.append(button);
        }
        let words = text.map_or_else(|| title.to_owned(), |text| format!("{title}. {text}"));
        self.widgets.say(Some((&notice, &words)));
    }

    /// What may be done while converting, and what waits.
    pub(super) fn show_running(&mut self) {
        let is_converting = self.batch.is_some();
        let (convert, pages) = (&self.widgets.convert, &self.widgets.pages);
        self.widgets.band.hand_focus(is_converting, convert, pages);
        self.shared.ordering.is_open.set(!is_converting);
        if is_converting {
            self.widgets.sidebar.close();
            self.close_equalizer();
        }
        self.widgets.sidebar.widget().set_sensitive(!is_converting);
        self.widgets.foot.options.set_sensitive(!is_converting);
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
        self.widgets.band.show(self.batch.as_ref().map(Batch::work));
        self.show_details();
        self.show_queue();
    }

    /// Bring open details up to date.
    pub(super) fn show_details(&mut self) {
        self.details
            .take_if(|(entry, details)| !details.tell(&conversion_details::text(&entry.state())));
    }

    pub(super) fn show_queue(&self) {
        let is_empty = self.queue.is_empty();
        let is_converting = self.batch.is_some();
        let page = if is_empty { "empty" } else { "videos" };
        self.widgets.pages.set_visible_child_name(page);
        self.widgets.acting.set_visible(!is_empty);
        self.widgets.foot.widget.set_visible(!is_empty);
        enable_action(&self.root, "clear-queue", !is_empty && !is_converting);

        let ready = self.queue.to_convert();
        let count = ready.entries.len();
        let can_convert = count > 0 && !is_converting;
        // The band over the queue cancels it.
        self.widgets.convert.set_visible(can_convert);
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
            ni18n("Copy {count} Video", "Copy {count} Videos", count as u64)
        } else {
            ni18n(
                "Convert {count} Video",
                "Convert {count} Videos",
                count as u64,
            )
        };
        let label = label.replace("{count}", &count.to_string());
        self.widgets.convert.set_label(&label);
        self.show_spare();
        let ready = if can_convert { &*ready.entries } else { &[] };
        self.show_sum(ready);
        let input = self.input.clone();
        self.estimates.changed(move || {
            let _ = input.send(Input::Estimate);
        });
        self.show_saving();
    }

    /// Offer to move the converted originals to the trash, unless the queue
    /// deletes them by itself.
    pub(super) fn show_spare(&self) {
        let is_idle = self.batch.is_none() && self.removing == 0;
        let is_offered = is_idle
            && !self.choices.removes_originals
            && !originals::spare(&self.queue, &self.kept).is_empty();
        let foot = &self.widgets.foot;
        foot.spare.set_visible(is_offered);
        foot.spare.set_label(&if self.choices.skips_trash {
            i18n("Delete Originals…")
        } else {
            i18n("Move Originals to the Trash…")
        });
    }

    /// Say what the videos to convert come to, `ready`, and how many stay.
    pub(super) fn show_sum(&self, ready: &[QueueEntry]) {
        let foot = &self.widgets.foot;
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
pub(super) fn too_many() -> String {
    i18n("The list holds up to {count} videos. The others were left out.")
        .replace("{count}", &MOST_FILES.to_string())
}
