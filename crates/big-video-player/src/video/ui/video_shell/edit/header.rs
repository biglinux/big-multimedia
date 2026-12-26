//! The header in edit mode: Close Editor, the title and Save in place of the
//! player's buttons and status pills.

use std::rc::Rc;

use adw::prelude::*;

use super::EditAction;
use crate::i18n::{i18n, ni18n};

pub(super) struct EditHeader {
    header: adw::HeaderBar,
    close: gtk::Button,
    save: gtk::Button,
    /// "Edit Video", over the player's changes the saved video leaves out.
    title: adw::WindowTitle,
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
        let close = gtk::Button::builder()
            .label(i18n("Close Editor"))
            .tooltip_text(i18n("Back to playing; the cuts stay for this video"))
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .visible(false)
            .build();
        close.connect_clicked({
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
        header.pack_start(&close);
        header.pack_end(&save);
        let title = adw::WindowTitle::new(&i18n("Edit Video"), "");
        Self {
            header: header.clone(),
            close,
            save,
            title,
            player,
        }
    }

    pub(super) fn set_editing(&self, editing: bool) {
        for widget in &self.player {
            widget.set_visible(!editing);
        }
        self.close.set_visible(editing);
        self.save.set_visible(editing);
        self.header.set_title_widget(editing.then_some(&self.title));
    }

    /// Close Editor and Save, which the editor's opening flies in.
    pub(super) fn buttons(&self) -> [gtk::Widget; 2] {
        [self.close.clone().upcast(), self.save.clone().upcast()]
    }

    pub(super) fn has_focus(&self) -> bool {
        self.close.has_focus() || self.save.has_focus()
    }

    /// Say under the title that the player shows `changes` (their names)
    /// the saved video will not have.
    pub(super) fn set_left_out(&self, changes: &[String]) {
        let note = match changes {
            [] => String::new(),
            [only] => i18n("{change}: not in the saved video").replace("{change}", only),
            many => ni18n(
                "{count} player change not in the saved video",
                "{count} player changes not in the saved video",
                many.len() as u64,
            )
            .replace("{count}", &many.len().to_string()),
        };
        self.title.set_subtitle(&note);
        self.title
            .set_tooltip_text((!changes.is_empty()).then(|| changes.join("\n")).as_deref());
    }
}
