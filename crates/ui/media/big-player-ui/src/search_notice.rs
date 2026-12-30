//! What a search panel shows in place of the results it could not list: the
//! directory had none, or did not answer. It takes only its own height, so a
//! list of saved rows can stay below it.

use adw::prelude::*;
use big_media_data::i18n::i18n;
use big_relm4_components::feedback::announce::announce_from_window;
use gtk::pango;

/// Hidden until [`show_empty`](Self::show_empty) or
/// [`show_failed`](Self::show_failed).
pub(crate) struct SearchNotice {
    pub(crate) root: gtk::Box,
    title: gtk::Label,
    description: gtk::Label,
    try_again: gtk::Button,
}

impl SearchNotice {
    pub(crate) fn new(on_try_again: impl Fn() + 'static) -> Self {
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_top(24)
            .margin_bottom(24)
            .margin_start(24)
            .margin_end(24)
            .visible(false)
            .build();
        let label = |classes: &[&str]| {
            gtk::Label::builder()
                .wrap(true)
                .wrap_mode(pango::WrapMode::WordChar)
                .justify(gtk::Justification::Center)
                .css_classes(classes.to_vec())
                .build()
        };
        let title = label(&["title-3"]);
        let description = label(&[]);
        let try_again = gtk::Button::builder()
            .label(i18n("Try Again"))
            .css_classes(["pill"])
            .halign(gtk::Align::Center)
            .build();
        try_again.connect_clicked(move |_| on_try_again());
        root.append(&title);
        root.append(&description);
        root.append(&try_again);
        Self {
            root,
            title,
            description,
            try_again,
        }
    }

    pub(crate) fn hide(&self) {
        self.root.set_visible(false);
    }

    /// The directory answered and had nothing; `description` says for what.
    pub(crate) fn show_empty(&self, title: &str, description: &str) {
        self.show(title, description, false);
    }

    /// The directory did not answer.
    pub(crate) fn show_failed(&self, title: &str, description: &str) {
        self.show(title, description, true);
    }

    fn show(&self, title: &str, description: &str, can_retry: bool) {
        self.title.set_label(title);
        self.description.set_label(description);
        self.try_again.set_visible(can_retry);
        self.root.set_visible(true);
        announce_from_window(
            &self.title,
            &format!("{title}. {description}"),
            gtk::AccessibleAnnouncementPriority::Medium,
        );
    }
}
