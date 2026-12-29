//! The menu with what goes on the picture: words, photos, videos,
//! marks, and what hides a part of it.

use adw::prelude::*;
use big_media_data::i18n::{i18n, pi18n};

use super::covers::CoverAct;
use super::on_top::OnTopAct;
use super::titles::TitleAct;
use crate::video::ui::editor::Input;
use crate::video::ui::editor::tools::side::boxed_list;

pub fn name() -> String {
    i18n("Put on the Picture")
}

/// A button that says `face` and opens the menu.
pub fn button(face: &gtk::Widget, input: &relm4::Sender<Input>) -> gtk::MenuButton {
    let popover = gtk::Popover::new();
    let row = |icon: &str, title: String, line: String, act: fn() -> Input| {
        let row = adw::ActionRow::builder()
            .title(title)
            .subtitle(line)
            .activatable(true)
            .build();
        row.add_prefix(&gtk::Image::from_icon_name(icon));
        let (input, popover) = (input.clone(), popover.downgrade());
        row.connect_activated(move |_| {
            if let Some(popover) = popover.upgrade() {
                popover.popdown();
            }
            let _ = input.send(act());
        });
        row
    };
    let title = row(
        "insert-text-symbolic",
        pi18n("words over the picture", "Title"),
        i18n("Words over the picture for a time"),
        || Input::Title(TitleAct::Add),
    );
    let file = row(
        "image-x-generic-symbolic",
        i18n("Photo or Video on Top"),
        i18n("In a corner, in half of the picture or all over it"),
        || Input::OnTop(OnTopAct::AskFile),
    );
    let mark = row(
        "mark-location-symbolic",
        i18n("Arrow or Circle"),
        i18n("Points out a part of the picture"),
        || Input::OnTop(OnTopAct::AddMark),
    );
    let cover = row(
        "view-conceal-symbolic",
        i18n("Cover or Blur"),
        i18n("Hides a face, a plate or an address"),
        || Input::Cover(CoverAct::Add),
    );
    popover.set_child(Some(&boxed_list(&[
        title.upcast_ref(),
        file.upcast_ref(),
        mark.upcast_ref(),
        cover.upcast_ref(),
    ])));
    let button = gtk::MenuButton::builder()
        .child(face)
        .popover(&popover)
        .build();
    big_gtk_kit::tooltip::name_control(&button, &name());
    button
}
