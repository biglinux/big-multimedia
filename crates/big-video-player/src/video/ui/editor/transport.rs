//! The line under the picture of a video made of several: watching it, where it
//! is, marking parts of what is shown and the shape of the whole.

use adw::prelude::*;
use big_gtk_kit::tooltip::name_control;
use big_media_components::key_answer::KeyAnswer;
use big_media_widgets::time::playback_time;
use big_video_converter::Shape;

use super::Input;
use super::put_on_menu;
use super::shapes::ShapeButton;
use crate::i18n::i18n;
use crate::video::ui::video_shell::cutting::CutAction;
use crate::video::ui::video_shell::cutting::clock::keep_left_to_right;
use crate::video::ui::video_shell::cutting::time_entry::TimeEntry;

pub(super) struct Transport {
    pub(super) root: gtk::CenterBox,
    /// What the buttons say beside their icons: the ones that add something,
    /// then the ones in the middle.
    pub(super) adding_words: [gtk::Label; 2],
    pub(super) middle_words: [gtk::Label; 2],
    pub(super) middle: gtk::Box,
    pub(super) watch: gtk::Button,
    icon: gtk::Image,
    pub(super) time: TimeEntry,
    total: gtk::Label,
    mark: gtk::Button,
    pub(super) shape: ShapeButton,
    pub(super) look_closer: gtk::ToggleButton,
    pub(super) closer_word: gtk::Label,
    key_answer: KeyAnswer,
}

impl Transport {
    pub(super) fn new(input: &relm4::Sender<Input>) -> Self {
        let send = |action: CutAction| {
            let input = input.clone();
            move |_: &gtk::Button| _ = input.send(Input::Cut(action.clone()))
        };
        let named = |icon: &gtk::Image, name: &str| {
            let (face, word) = face(icon, name);
            (gtk::Button::builder().child(&face).build(), word)
        };
        let icon = gtk::Image::new();
        keep_left_to_right(&icon);
        let (watch, watch_word) = named(&icon, "");
        // One width for both of its words, or what is beside it would move.
        watch.set_width_request(136);
        watch.connect_clicked(send(CutAction::TogglePlay));
        let total = gtk::Label::builder()
            .css_classes(["numeric", "dimmed"])
            .build();
        let time = TimeEntry::new(
            &i18n("Go to Time"),
            {
                let input = input.clone();
                move |action| _ = input.send(Input::Cut(action))
            },
            {
                let (input, watch) = (input.clone(), watch.downgrade());
                move |time| {
                    _ = input.send(Input::Cut(CutAction::Seek(time)));
                    // The field follows the video again, and Space plays it.
                    if let Some(watch) = watch.upgrade() {
                        watch.grab_focus();
                    }
                }
            },
        );
        time.entry.set_tooltip_text(Some(&i18n("Go to Time")));
        let times = gtk::Box::builder().spacing(6).build();
        times.append(&time.entry);
        times.append(&total);
        keep_left_to_right(&times);
        let name = i18n("Mark From Here");
        let (mark, mark_word) = named(&gtk::Image::from_icon_name("edit-cut-symbolic"), &name);
        name_control(&mark, &name);
        mark.set_tooltip_text(Some(&i18n("Choose the parts that stay or that leave")));
        mark.connect_clicked(send(CutAction::Begin));
        let middle = gtk::Box::builder().spacing(12).build();
        middle.append(&watch);
        middle.append(&times);
        middle.append(&mark);
        let shape = ShapeButton::new(false, input);
        let (closer_face, closer_word) = face(
            &gtk::Image::from_icon_name("zoom-in-symbolic"),
            &i18n("Look Closer"),
        );
        let look_closer = gtk::ToggleButton::builder().child(&closer_face).build();
        name_control(&look_closer, &i18n("Look Closer"));
        look_closer.set_tooltip_text(Some(&i18n(
            "See the photos and videos as wide as they last, with their sound",
        )));
        let end = gtk::Box::builder().spacing(8).margin_start(12).build();
        end.append(&shape.root);
        end.append(&look_closer);
        let name = i18n("Music");
        let (music, music_word) = named(
            &gtk::Image::from_icon_name("audio-x-generic-symbolic"),
            &name,
        );
        name_control(&music, &name);
        music.set_tooltip_text(Some(&i18n("Choose a song for all of the video")));
        music.connect_clicked({
            let input = input.clone();
            move |_| _ = input.send(Input::Music)
        });
        let (face, put_on_word) = face(
            &gtk::Image::from_icon_name("insert-image-symbolic"),
            &put_on_menu::name(),
        );
        let put_on = put_on_menu::button(face.upcast_ref(), input);
        let adding = gtk::Box::builder().spacing(8).margin_end(12).build();
        adding.append(&put_on);
        adding.append(&music);
        let root = gtk::CenterBox::builder()
            .start_widget(&adding)
            .center_widget(&middle)
            .end_widget(&end)
            .css_classes(["film-transport"])
            .build();
        let transport = Self {
            root,
            adding_words: [put_on_word, music_word],
            middle_words: [watch_word, mark_word],
            middle,
            watch,
            icon,
            time,
            total,
            mark,
            shape,
            look_closer,
            closer_word,
            key_answer: KeyAnswer::default(),
        };
        transport.set_paused(true);
        transport
    }

    /// Tell a screen reader where a step took the playhead.
    pub(super) fn tell_time(&self) {
        self.key_answer
            .say_rested(&self.time.entry, |entry| Some(entry.text().into()));
    }

    pub(super) fn set_paused(&self, is_paused: bool) {
        let (icon, word) = if is_paused {
            ("media-playback-start-symbolic", i18n("Watch"))
        } else {
            ("media-playback-pause-symbolic", i18n("Pause"))
        };
        self.icon.set_icon_name(Some(icon));
        self.middle_words[0].set_label(&word);
        name_control(&self.watch, &word);
    }

    /// Say that `seconds` of the `total` are over.
    pub(super) fn set_time(&self, seconds: f64, total: f64) {
        self.time.follow(seconds.min(total));
        let total = format!("/ {}", playback_time(total));
        if self.total.label() != total {
            self.total.set_label(&total);
        }
    }

    /// What is shown is a photo, which has no parts, or a video.
    pub(super) fn show(&self, is_photo: bool, shape: Option<Shape>) {
        // Kept in its place, or the button beside it would move while it plays.
        self.mark.set_sensitive(!is_photo);
        self.shape.show(shape);
    }
}

/// What a button says, and the word of it.
fn face(icon: &gtk::Image, name: &str) -> (gtk::Box, gtk::Label) {
    let word = gtk::Label::new(Some(name));
    let face = gtk::Box::builder()
        .spacing(6)
        .halign(gtk::Align::Center)
        .build();
    face.append(icon);
    face.append(&word);
    (face, word)
}
