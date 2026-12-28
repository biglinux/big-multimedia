//! What is under the picture: the row of photos and videos, or the strip of one
//! of them with its marks.

use adw::prelude::*;
use big_gtk_kit::focus::holds_focus;
use big_media_convert::Music;

use super::Input;
use super::cards::Cards;
use super::music::SongBar;
use super::near::Near;
use super::transport::Transport;
use crate::i18n::i18n;

pub(super) struct Bottom {
    pub(super) root: gtk::Box,
    pub(super) transport: Transport,
    pub(super) cards: Cards,
    /// In place of the cards, where a person looks from nearer.
    pub(super) near: Near,
    song: SongBar,
    film: gtk::Box,
    parts: gtk::Box,
    /// Leads back from the parts of one to all of them.
    head: gtk::Box,
    title: gtk::Label,
}

impl Bottom {
    /// `tray` marks parts of what is open.
    pub(super) fn new(tray: &adw::BreakpointBin, input: &relm4::Sender<Input>) -> Self {
        let vertical = || {
            gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .build()
        };
        let (transport, cards) = (Transport::new(input), Cards::new(input));
        let film = vertical();
        film.append(&transport.root);
        film.append(&cards.root);
        let near = Near::new(input);
        film.append(&near.root);
        let look = &transport.look_closer;
        look.bind_property("active", &near.root, "visible")
            .sync_create()
            .build();
        look.bind_property("active", &cards.root, "visible")
            .invert_boolean()
            .sync_create()
            .build();
        let song = SongBar::new(input);
        film.append(&song.root);
        let title = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .css_classes(["heading"])
            .build();
        let done = gtk::Button::with_label(&i18n("Done"));
        done.connect_clicked({
            let input = input.clone();
            move |_| _ = input.send(Input::LeaveParts)
        });
        let head = gtk::Box::builder()
            .spacing(12)
            .css_classes(["parts-head"])
            .build();
        head.append(&title);
        head.append(&done);
        let parts = vertical();
        parts.append(&head);
        parts.append(tray);
        let root = vertical();
        root.append(&film);
        root.append(&parts);
        Self {
            root,
            transport,
            cards,
            near,
            song,
            film,
            parts,
            head,
            title,
        }
    }

    /// Whether the row is seen from nearer.
    pub(super) fn is_near(&self) -> bool {
        self.transport.look_closer.is_active()
    }

    /// Put the keyboard on the row.
    pub(super) fn focus(&self) {
        if self.is_near() {
            self.near.timeline.grab_focus();
        } else {
            self.cards.focus();
        }
    }

    pub(super) fn has_focus(&self) -> bool {
        self.cards.has_focus() || self.near.timeline.has_focus()
    }

    /// Show under the row the song that is heard along with it, for `total`
    /// seconds.
    pub(super) fn show_song(&self, music: Option<&Music>, total: f64) {
        self.song.show(music, total);
    }

    /// Show the row, or the parts of the clip `name`, which is one of several
    /// where `is_film`. Returns whether the row went with the keyboard on it.
    pub(super) fn show(&self, name: &str, is_film: bool, is_marking: bool) -> bool {
        let shows_parts = is_marking || !is_film;
        let had_focus = shows_parts && holds_focus(&self.film);
        self.film.set_visible(!shows_parts);
        self.parts.set_visible(shows_parts);
        self.head.set_visible(is_film);
        self.title
            .set_label(&i18n("Segments of {name}").replace("{name}", name));
        had_focus
    }
}
