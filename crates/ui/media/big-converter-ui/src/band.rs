//! The area over the list of a converter: "Converting 2 of 5", the progress,
//! the time left and the button that cancels.

use std::cell::Cell;
use std::time::Duration;

use big_gtk_kit::focus::holds_focus;
use big_gtk_kit::widget_tree::descendants;
use big_media_components::player_chrome::percent_text;
use big_media_data::i18n::i18n;
use big_media_widgets::time::time_left;
use big_relm4_components::feedback::announce::announce_from_window;
use gtk::glib;
use gtk::prelude::*;

use crate::batch::Batch;

/// Where a conversion is.
#[derive(Debug, Clone, Copy)]
pub struct Work {
    /// The file being converted, from 1.
    pub current: usize,
    /// How many files there are.
    pub total: usize,
    /// From 0 to 1.
    pub fraction: f64,
    /// How long the rest takes, once that can be told.
    pub left: Option<Duration>,
    /// It was told to stop and is on its way.
    pub is_cancelling: bool,
}

/// A card with the file being converted, the time left, how far it got and a
/// button that cancels all of it. Shown only while it is told of a [`Work`].
#[derive(Debug)]
pub struct WorkBand {
    widget: gtk::Box,
    title: gtk::Label,
    left: gtk::Label,
    progress: gtk::ProgressBar,
    percent: gtk::Label,
    /// What comes after the last file.
    ending: gtk::Label,
    /// The file last announced, and that all of it is being cancelled.
    announced: Cell<(usize, bool)>,
}

impl WorkBand {
    /// `cancel` is the action of its button, with its group.
    #[must_use]
    pub fn new(cancel: &str) -> Self {
        let label = |classes: &[&str]| {
            gtk::Label::builder()
                .xalign(0.0)
                .wrap(true)
                .css_classes(classes)
                .build()
        };
        let title = label(&["heading", "numeric"]);
        let left = label(&["numeric"]);
        let told = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        told.append(&title);
        told.append(&left);
        let cancel = gtk::Button::builder()
            .label(i18n("Cancel All"))
            .action_name(cancel)
            .valign(gtk::Align::Center)
            .build();
        let head = gtk::Box::builder().spacing(12).build();
        head.append(&told);
        head.append(&cancel);

        let progress = gtk::ProgressBar::builder()
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        progress.update_property(&[gtk::accessible::Property::Label(&i18n("Converting"))]);
        // As wide at the start as at the end, so the bar keeps its length.
        let percent = gtk::Label::builder()
            .width_chars(5)
            .xalign(1.0)
            .css_classes(["numeric"])
            .build();
        let far = gtk::Box::builder().spacing(12).build();
        far.append(&progress);
        far.append(&percent);

        let ending = label(&["dimmed"]);
        let column = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_start(16)
            .margin_end(16)
            .margin_top(16)
            .margin_bottom(16)
            .build();
        column.append(&head);
        column.append(&far);
        column.append(&ending);
        let widget = gtk::Box::builder()
            .css_classes(["card"])
            .margin_start(12)
            .margin_end(12)
            .margin_top(6)
            .margin_bottom(6)
            .visible(false)
            .build();
        widget.append(&column);
        let band = Self {
            widget,
            title,
            left,
            progress,
            percent,
            ending,
            announced: Cell::default(),
        };
        band.show_ending(false);
        band
    }

    /// Say what comes after the last file: the computer shuts down, or the
    /// person is told.
    pub fn show_ending(&self, shuts_down: bool) {
        self.ending.set_label(&if shuts_down {
            i18n("The computer shuts down when it is done.")
        } else {
            i18n("You can close the window: you will be told when it is done.")
        });
    }

    /// The card.
    #[must_use]
    pub fn widget(&self) -> &gtk::Box {
        &self.widget
    }

    /// Hand the keyboard to a row of `queue` before what holds it goes:
    /// `convert` as a conversion begins, this card once it is cancelled or over.
    pub fn hand_focus(
        &self,
        is_converting: bool,
        convert: &gtk::Button,
        queue: &impl IsA<gtk::Widget>,
    ) {
        let going: &gtk::Widget = if is_converting {
            convert.upcast_ref()
        } else {
            self.widget.upcast_ref()
        };
        // Not to a button of a row, which the row may hide while it converts.
        let list = descendants(queue).find_map(|part| part.downcast::<gtk::ListView>().ok());
        if let Some(list) = list.filter(|_| holds_focus(going)) {
            list.grab_focus();
        }
    }

    /// Stop `batch`, and hand the keyboard on as [`Self::hand_focus`] does.
    pub fn cancel<Made: Send + 'static>(
        &self,
        batch: &mut Batch<Made>,
        convert: &gtk::Button,
        queue: &impl IsA<gtk::Widget>,
    ) {
        batch.cancel();
        self.show(Some(batch.work()));
        self.hand_focus(false, convert, queue);
    }

    /// Show where the conversion is, or nothing once there is none.
    pub fn show(&self, work: Option<Work>) {
        self.widget.set_visible(work.is_some());
        let Some(work) = work else {
            self.announced.take();
            return;
        };
        let title = i18n("Converting {current} of {total}")
            .replace("{current}", &work.current.to_string())
            .replace("{total}", &work.total.to_string());
        self.title.set_label(&title);
        let cancelling = i18n("Cancelling…");
        let news = if work.is_cancelling {
            (0, true)
        } else {
            (work.current, false)
        };
        if self.announced.replace(news) != news {
            let told = if work.is_cancelling {
                &cancelling
            } else {
                &title
            };
            let priority = gtk::AccessibleAnnouncementPriority::Low;
            announce_from_window(&self.widget, told, priority);
        }
        self.left.set_label(&match work.left {
            _ if work.is_cancelling => cancelling,
            Some(left) => time_to_end(left),
            None => i18n("Working out how long it takes…"),
        });
        self.progress.set_fraction(work.fraction);
        let percent = (work.fraction * 100.0).floor();
        self.percent.set_label(&percent_text(percent));
    }
}

/// "About 12 min left, ends at 15:42"; no time of day for the last minute.
#[must_use]
pub fn time_to_end(left: Duration) -> String {
    let told = time_left(left);
    let end = glib::DateTime::now_local()
        .and_then(|now| now.add_seconds(left.as_secs_f64()))
        .and_then(|end| end.format("%H:%M"));
    match end {
        Ok(end) if left > Duration::from_mins(1) => i18n("{left}, ends at {time}")
            .replace("{left}", &told)
            .replace("{time}", &end),
        _ => told,
    }
}
