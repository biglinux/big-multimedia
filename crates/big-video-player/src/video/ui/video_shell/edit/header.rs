//! The header in edit mode: Cancel, the title and Save in place of the
//! player's buttons and status pills.

use std::rc::Rc;

use adw::prelude::*;

use super::EditAction;
use crate::i18n::i18n;

pub(super) struct EditHeader {
    header: adw::HeaderBar,
    cancel: gtk::Button,
    save: gtk::Button,
    title: gtk::Label,
    /// The player's own header content, put away while editing.
    player: Vec<gtk::Widget>,
}

impl EditHeader {
    /// Add the edit buttons to `header`, hidden; `player` is what they replace.
    pub(super) fn install(
        header: &adw::HeaderBar,
        player: Vec<gtk::Widget>,
        act: &Rc<dyn Fn(EditAction)>,
    ) -> Self {
        let cancel = gtk::Button::builder()
            .label(i18n("Cancel"))
            .tooltip_text(i18n("Stop editing; the marked parts stay for this video"))
            .css_classes(["flat"])
            .visible(false)
            .build();
        cancel.connect_clicked({
            let act = Rc::clone(act);
            move |_| act(EditAction::Leave)
        });
        let save = gtk::Button::builder()
            .label(i18n("Save…"))
            .css_classes(["suggested-action"])
            .valign(gtk::Align::Center)
            .visible(false)
            .build();
        save.connect_clicked({
            let act = Rc::clone(act);
            move |_| act(EditAction::Save)
        });
        header.pack_start(&cancel);
        header.pack_end(&save);
        let title = gtk::Label::builder()
            .label(i18n("Edit Video"))
            .css_classes(["heading"])
            .build();
        Self {
            header: header.clone(),
            cancel,
            save,
            title,
            player,
        }
    }

    pub(super) fn set_editing(&self, editing: bool) {
        for widget in &self.player {
            widget.set_visible(!editing);
        }
        self.cancel.set_visible(editing);
        self.save.set_visible(editing);
        self.header.set_title_widget(editing.then_some(&self.title));
    }
}
