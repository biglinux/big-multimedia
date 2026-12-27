//! The line under the picture of a video made of several: watching it, where it
//! is, marking parts of what is shown and the shape of the whole.

use adw::prelude::*;
use big_gtk_kit::tooltip::name_control;
use big_media_widgets::time::playback_time;
use big_video_converter::Shape;

use super::Input;
use super::shapes::ShapeButton;
use super::titles::TitleAct;
use crate::i18n::i18n;
use crate::video::ui::video_shell::cutting::CutAction;

pub(super) struct Transport {
    pub(super) root: gtk::CenterBox,
    /// What the buttons say beside their icons: the ones that add something,
    /// then the ones in the middle.
    pub(super) adding_words: [gtk::Label; 2],
    pub(super) middle_words: [gtk::Label; 2],
    pub(super) watch: gtk::Button,
    icon: gtk::Image,
    time: gtk::Label,
    mark: gtk::Button,
    shape: ShapeButton,
}

impl Transport {
    pub(super) fn new(input: &relm4::Sender<Input>) -> Self {
        let send = |action: CutAction| {
            let input = input.clone();
            move |_: &gtk::Button| _ = input.send(Input::Cut(action.clone()))
        };
        let named = |icon: &gtk::Image, name: &str| {
            let word = gtk::Label::new(Some(name));
            let face = gtk::Box::builder()
                .spacing(6)
                .halign(gtk::Align::Center)
                .build();
            face.append(icon);
            face.append(&word);
            (gtk::Button::builder().child(&face).build(), word)
        };
        let icon = gtk::Image::new();
        let (watch, watch_word) = named(&icon, "");
        // One width for both of its words, or what is beside it would move.
        watch.set_width_request(136);
        watch.connect_clicked(send(CutAction::TogglePlay));
        let time = gtk::Label::builder().css_classes(["numeric"]).build();
        let name = i18n("Mark From Here");
        let (mark, mark_word) = named(&gtk::Image::from_icon_name("edit-cut-symbolic"), &name);
        name_control(&mark, &name);
        mark.set_tooltip_text(Some(&i18n("Choose the parts that stay or that leave")));
        mark.connect_clicked(send(CutAction::Begin));
        let middle = gtk::Box::builder().spacing(12).build();
        middle.append(&watch);
        middle.append(&time);
        middle.append(&mark);
        let shape = ShapeButton::new(false, input);
        shape.root.set_margin_start(12);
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
        let name = i18n("Title");
        let (title, title_word) = named(&gtk::Image::from_icon_name("insert-text-symbolic"), &name);
        name_control(&title, &name);
        title.set_tooltip_text(Some(&i18n("Put words over the picture for a time")));
        title.connect_clicked({
            let input = input.clone();
            move |_| _ = input.send(Input::Title(TitleAct::Add))
        });
        let adding = gtk::Box::builder().spacing(8).margin_end(12).build();
        adding.append(&title);
        adding.append(&music);
        let root = gtk::CenterBox::builder()
            .start_widget(&adding)
            .center_widget(&middle)
            .end_widget(&shape.root)
            .css_classes(["film-transport"])
            .build();
        let transport = Self {
            root,
            adding_words: [title_word, music_word],
            middle_words: [watch_word, mark_word],
            watch,
            icon,
            time,
            mark,
            shape,
        };
        transport.set_paused(true);
        transport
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
        let time = i18n("{time} of {total}")
            .replace("{time}", &playback_time(seconds.min(total)))
            .replace("{total}", &playback_time(total));
        if self.time.label() != time {
            self.time.set_label(&time);
        }
    }

    /// What is shown is a photo, which has no parts, or a video.
    pub(super) fn show(&self, is_photo: bool, shape: Option<Shape>) {
        // Kept in its place, or the button beside it would move while it plays.
        self.mark.set_sensitive(!is_photo);
        self.shape.show(shape);
    }
}
