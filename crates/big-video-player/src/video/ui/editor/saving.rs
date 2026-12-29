//! What ends the work in the editor: back to the list, or a new video saved
//! from here, and how far that one is.

use adw::prelude::*;
use big_gtk_kit::tooltip::name_control;
use big_media_components::player_chrome::percent_text;
use big_media_data::i18n::i18n;
use big_video_converter::Saving;
use gtk::glib;

use super::{Editor, Input};

/// The one button in blue. What it says is `short` where the window is narrow.
pub(super) struct Finish {
    pub(super) button: gtk::Button,
    pub(super) long: gtk::Label,
    pub(super) short: gtk::Label,
}

impl Finish {
    pub(super) fn new(input: &relm4::Sender<Input>) -> Self {
        let word = |is_shown| {
            gtk::Label::builder()
                .css_classes(["numeric"])
                .visible(is_shown)
                .build()
        };
        let (long, short) = (word(true), word(false));
        let words = gtk::Box::builder().build();
        words.append(&long);
        words.append(&short);
        let button = gtk::Button::builder()
            .child(&words)
            .css_classes(["text-button", "suggested-action"])
            .build();
        let input = input.clone();
        button.connect_clicked(move |_| _ = input.send(Input::Finish));
        Self {
            button,
            long,
            short,
        }
    }

    fn say(&self, long: &str, short: &str) {
        if self.long.label() != long {
            self.long.set_label(long);
            self.short.set_label(short);
            name_control(&self.button, long);
        }
    }
}

impl Editor {
    pub(super) fn save_or_finish(&mut self, message: Input) {
        if self.news.saving == Saving::No && matches!(message, Input::Finish | Input::Save) {
            self.end_begun_part();
        }
        match message {
            Input::News(news) => {
                self.news = news;
                self.show_title();
                self.show_saved();
                self.show_making_way();
            }
            Input::Finish if self.goes_to_list() => {
                let _ = self.input.send(Input::Close { shows_list: true });
            }
            Input::Finish | Input::Save if self.is_whole() => {
                self.hold_clip();
                let input = self.input.clone();
                glib::timeout_add_local_once(self.rows_wait(), move || {
                    let _ = input.send(Input::SaveNow);
                });
            }
            Input::SaveNow => {
                self.finish_changes();
                if let Some(request) = &self.request {
                    (request.save)(self.root.upcast_ref());
                }
            }
            _ => {}
        }
    }

    /// What is saved is what the tray shows, a part without its end included.
    pub(super) fn end_begun_part(&mut self) {
        let mpv = self.mpv();
        if let Some(position) = self.marking.end_begun(mpv.as_deref()) {
            if self.marking.is_open() {
                self.marking.show(position);
            }
            self.show_steps();
        }
    }

    /// Tell which kept edit the first change to this video deletes.
    pub(super) fn show_making_way(&self) {
        let banner = &self.widgets.making_way;
        if let Some(name) = &self.news.making_way {
            let told = i18n("Changing this video deletes your oldest edit, “{name}”");
            banner.set_title(&told.replace("{name}", name));
        }
        banner.set_revealed(self.news.making_way.is_some());
    }

    /// Whether the person came from the list, which converts the video, and has
    /// nothing being saved here.
    fn goes_to_list(&self) -> bool {
        let request = self.request.as_ref();
        self.news.saving == Saving::No && request.is_some_and(|request| request.is_from_list)
    }

    /// Whether every file was read and leaves something to see.
    fn is_whole(&self) -> bool {
        let marks = &self.marking.marks;
        self.adding.is_none()
            && (0..self.film.len()).all(|place| !self.film.leaves_nothing(place, marks))
    }

    pub(super) fn show_finish(&self) {
        let is_whole = self.is_whole();
        self.widgets.finish.button.set_sensitive(is_whole);
        self.root.action_set_enabled("win.save", is_whole);
        let (long, short) = match self.news.saving {
            Saving::No if self.goes_to_list() => {
                (i18n("Finish and Return to the List"), i18n("Finish"))
            }
            Saving::No => (i18n("Save New Video…"), i18n("Save…")),
            Saving::Running(part) => {
                let percent = (part * 100.0).floor();
                let whole = i18n("Saving: {percent}%");
                (
                    whole.replace("{percent}", &format!("{percent:.0}")),
                    percent_text(percent),
                )
            }
            Saving::Ready => (i18n("Video Ready"), i18n("Video Ready")),
        };
        self.widgets.finish.say(&long, &short);
    }
}
