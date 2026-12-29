//! The queue on screen. Only the rows that show have widgets.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use big_converter_ui::{Ordering, QueueRow, RowContent};
use big_gtk_kit::tooltip::{icon_button, name_control};
use big_media_components::player_chrome::percent_text;
use big_media_convert::Error;
use big_media_data::i18n::i18n;
use big_media_widgets::theme::set_class;
use gtk::{glib, pango};

use crate::conversion_details::{status, went_well};
use crate::queue::{EntryState, Queue, QueueEntry};

/// The window's actions on one entry, each taking its [`QueueEntry::id`].
pub mod actions {
    /// Take it out of the queue.
    pub const REMOVE: &str = "remove-entry";
    /// Show the source in the file manager.
    pub const SHOW_SOURCE: &str = "show-source";
    /// Show what was made of it in the file manager.
    pub const SHOW_OUTPUT: &str = "show-output";
    /// Tell how its conversion goes, or went.
    pub const SHOW_DETAILS: &str = "show-details";
    /// Tell all about the file.
    pub const DESCRIBE: &str = "describe-entry";
    /// Move the file to the Trash, or delete it.
    pub const DELETE: &str = "delete-entry";
    /// Show its waveform.
    pub const SHOW: &str = "show-entry";
    /// Hear it, or pause.
    pub const PLAY: &str = "play-entry";
}

/// What the rows follow besides their entries.
pub struct Shared {
    /// Deleting a file does not go through the Trash.
    pub skips_trash: Cell<bool>,
    /// How the queue is put in order.
    pub ordering: Rc<Ordering<QueueEntry>>,
}

/// A list of the entries of `queue`.
#[must_use]
pub fn queue_list(queue: &Queue, shared: &Rc<Shared>) -> gtk::ListView {
    let name = i18n("Files to convert");
    let list = big_converter_ui::queue_list(queue, &shared.ordering, &name, {
        let shared = Rc::clone(shared);
        move |row, item| EntryRow::fill(row, item, &shared)
    });
    list.set_single_click_activate(true);
    list.connect_activate(|list, position| {
        let item = list.model().and_then(|model| model.item(position));
        if let Some(entry) = item.as_ref().and_then(QueueEntry::of) {
            let name = format!("win.{}", actions::SHOW);
            let _ = list.activate_action(&name, Some(&entry.id().to_variant()));
        }
    });
    list
}

/// One entry: its name, what it holds, and what may be done with it.
struct EntryRow {
    shared: Rc<Shared>,
    row: glib::WeakRef<QueueRow>,
    /// What a screen reader stops at.
    item: glib::WeakRef<gtk::ListItem>,
    title: gtk::Label,
    subtitle: gtk::Label,
    progress: gtk::ProgressBar,
    /// Says how its conversion went, and opens the details.
    told: gtk::Button,
    output: gtk::Button,
    delete: gtk::Button,
    play: gtk::Button,
    /// The buttons that act on the entry.
    acting: Vec<gtk::Button>,
}

impl EntryRow {
    fn fill(row: &QueueRow, item: &gtk::ListItem, shared: &Rc<Shared>) -> Self {
        row.set_spacing(6);
        let label = |classes: &[&str]| {
            gtk::Label::builder()
                .xalign(0.0)
                .wrap(true)
                .wrap_mode(pango::WrapMode::WordChar)
                .lines(2)
                .ellipsize(pango::EllipsizeMode::End)
                .css_classes(classes)
                .build()
        };
        let acting = |icon: &str, name: &str, action: &str, classes: &[&str]| {
            let button = icon_button(icon, name, classes);
            button.set_valign(gtk::Align::Center);
            button.set_action_name(Some(&format!("win.{action}")));
            button
        };
        let remove = acting(
            "window-close-symbolic",
            &i18n("Remove from the List"),
            actions::REMOVE,
            &["flat", "image-button"],
        );
        let play = acting(
            "media-playback-start-symbolic",
            &i18n("Play this file"),
            actions::PLAY,
            &["flat", "image-button"],
        );
        let text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(3)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        let title = label(&[]);
        let subtitle = label(&["caption", "dimmed"]);
        text.append(&title);
        text.append(&subtitle);
        let progress = gtk::ProgressBar::builder()
            .show_text(true)
            .valign(gtk::Align::Center)
            .visible(false)
            .build();
        let told = acting(
            "dialog-information-symbolic",
            &i18n("Details"),
            actions::SHOW_DETAILS,
            &[],
        );
        let output = acting(
            "folder-music-symbolic",
            &i18n("Show output file"),
            actions::SHOW_OUTPUT,
            &["flat", "circular", "image-button"],
        );
        let source = acting(
            "folder-open-symbolic",
            &i18n("Open Containing Folder"),
            actions::SHOW_SOURCE,
            &["flat", "image-button"],
        );
        let describe = acting(
            "help-about-symbolic",
            &i18n("More Information..."),
            actions::DESCRIBE,
            &["flat", "image-button"],
        );
        let delete = acting(
            "user-trash-symbolic",
            &i18n("Move to Trash"),
            actions::DELETE,
            &["flat", "image-button", "error"],
        );
        // Shown under the pointer or the focus, which a click leaves where it
        // was: a dialog that closes would give it back and keep them shown.
        let hidden = gtk::Box::builder().css_classes(["row-actions"]).build();
        for button in [&source, &describe, &delete] {
            button.set_focus_on_click(false);
            hidden.append(button);
        }
        for part in [
            play.upcast_ref::<gtk::Widget>(),
            text.upcast_ref(),
            progress.upcast_ref(),
            told.upcast_ref(),
            output.upcast_ref(),
            hidden.upcast_ref(),
            remove.upcast_ref(),
        ] {
            row.append(part);
        }
        let acting = vec![
            remove,
            play.clone(),
            told.clone(),
            source,
            describe,
            delete.clone(),
            output.clone(),
        ];
        Self {
            shared: Rc::clone(shared),
            row: row.downgrade(),
            item: item.downgrade(),
            title,
            subtitle,
            progress,
            told,
            output,
            delete,
            play,
            acting,
        }
    }
}

impl RowContent for EntryRow {
    type State = EntryState;

    fn acting(&self) -> &[gtk::Button] {
        &self.acting
    }

    fn show(self: &Rc<Self>, state: &EntryState) {
        self.title.set_label(state.title());
        self.subtitle.set_label(&state.subtitle());
        if let Some(item) = self.item.upgrade() {
            item.set_accessible_label(state.title());
            let shown = if state.is_active {
                i18n("Shown in the waveform")
            } else {
                String::new()
            };
            item.set_accessible_description(&shown);
        }
        if let Some(row) = self.row.upgrade() {
            set_class(&row, "active-entry", state.is_active);
        }
        self.play.set_sensitive(state.sound.is_some());
        let (icon, name) = if state.is_playing {
            ("media-playback-pause-symbolic", i18n("Pause"))
        } else {
            ("media-playback-start-symbolic", i18n("Play this file"))
        };
        if self.play.icon_name().as_deref() != Some(icon) {
            self.play.set_icon_name(icon);
            name_control(&self.play, &name);
        }
        self.progress.set_visible(state.progress.is_some());
        if let Some(progress) = state.progress {
            self.progress.set_fraction(progress);
            let percent = (progress * 100.0).floor();
            self.progress.set_text(Some(&percent_text(percent)));
        }
        let outcome = state.outcome.as_ref();
        self.told
            .set_visible(outcome.is_some() || state.progress.is_some());
        let (icon, class) = match outcome {
            None => ("dialog-information-symbolic", "dimmed"),
            Some(outcome) if went_well(outcome) => ("object-select-symbolic", "success"),
            Some(Err(Error::Failed { .. })) => ("dialog-error-symbolic", "error"),
            Some(_) => ("dialog-warning-symbolic", "warning"),
        };
        if self.told.icon_name().as_deref() != Some(icon) || outcome.is_some() {
            self.told.set_icon_name(icon);
            self.told
                .set_css_classes(&["flat", "circular", "image-button", class]);
            // How far it got is in the bar beside it.
            let name = match outcome {
                Some(_) => i18n("Details: {status}").replace("{status}", &status(state)),
                None => i18n("Details"),
            };
            name_control(&self.told, &name);
        }
        let has_output = matches!(outcome, Some(Ok(made)) if !made.outputs.is_empty());
        self.output.set_visible(has_output);
        let deleting = if self.shared.skips_trash.get() {
            i18n("Delete Permanently")
        } else {
            i18n("Move to Trash")
        };
        name_control(&self.delete, &deleting);
    }
}
