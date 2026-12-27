//! What is under the picture: the row of photos and videos, or the strip of one
//! of them with its marks.

use adw::prelude::*;

use super::Input;
use super::cards::Cards;
use super::transport::Transport;
use crate::i18n::i18n;

pub(super) struct Bottom {
    pub(super) root: gtk::Box,
    pub(super) transport: Transport,
    pub(super) cards: Cards,
    film: gtk::Box,
    parts: gtk::Box,
    /// Leads back from the parts of one to all of them.
    head: gtk::Box,
    title: gtk::Label,
    done: gtk::Button,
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
            film,
            parts,
            head,
            title,
            done,
        }
    }

    /// Show the row, or the parts of the clip `name`, which is one of several
    /// where `is_film`.
    pub(super) fn show(&self, name: &str, is_film: bool, is_marking: bool) {
        let shows_parts = is_marking || !is_film;
        let had_focus = shows_parts && self.cards.has_focus();
        self.film.set_visible(!shows_parts);
        self.parts.set_visible(shows_parts);
        self.head.set_visible(is_film);
        self.title
            .set_label(&i18n("Parts of {name}").replace("{name}", name));
        if had_focus {
            self.done.grab_focus();
        }
    }
}
