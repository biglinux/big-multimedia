//! The header while cutting: the way back, the editor, the title and the
//! button that saves, in place of the player's buttons.

use std::rc::Rc;

use adw::prelude::*;

use super::CutAction;
use super::saving::Saving;
use big_media_data::i18n::i18n;

pub(super) struct CutHeader {
    header: adw::HeaderBar,
    back: gtk::Button,
    editor: gtk::Button,
    save: gtk::Button,
    pub(super) title: adw::WindowTitle,
    /// The player's own header content, put away while cutting.
    player: Vec<gtk::Widget>,
}

impl CutHeader {
    /// Add the buttons to `header`, hidden; `player` is what they replace.
    pub(super) fn install(
        header: &adw::HeaderBar,
        player: Vec<gtk::Widget>,
        act: &Rc<dyn Fn(CutAction)>,
    ) -> Self {
        let button = |action: fn() -> CutAction| {
            let button = gtk::Button::builder()
                .valign(gtk::Align::Center)
                .visible(false)
                .build();
            let act = Rc::clone(act);
            button.connect_clicked(move |_| act(action()));
            button
        };
        let [back, editor] = [
            (
                button(|| CutAction::Leave),
                "go-previous-symbolic",
                i18n("Back"),
            ),
            (
                button(|| CutAction::OpenEditor),
                "document-edit-symbolic",
                i18n("Open in the Editor"),
            ),
        ]
        .map(|(button, icon, label)| {
            let content = adw::ButtonContent::builder()
                .icon_name(icon)
                .label(label)
                .can_shrink(true)
                .build();
            button.set_child(Some(&content));
            button.add_css_class("flat");
            button
        });
        let save = button(|| CutAction::Save);
        save.add_css_class("suggested-action");
        header.pack_start(&back);
        header.pack_start(&editor);
        header.pack_end(&save);
        Self {
            header: header.clone(),
            back,
            editor,
            save,
            title: adw::WindowTitle::new(&i18n("Cut Video"), ""),
            player,
        }
    }

    pub(super) fn set_cutting(&self, on: bool) {
        for widget in &self.player {
            widget.set_visible(!on);
        }
        for button in [&self.back, &self.editor, &self.save] {
            button.set_visible(on);
        }
        self.header.set_title_widget(on.then_some(&self.title));
    }

    /// Offer to save what the marks left, if anything, or to look at what is
    /// being saved.
    pub(super) fn show(&self, can_save: bool, saving: Option<&Saving>) {
        self.save.set_label(&match saving {
            Some(Saving::Writing { fraction, .. }) => {
                i18n("Saving… {percent}%").replace("{percent}", &format!("{:.0}", fraction * 100.0))
            }
            _ => i18n("Save New Video…"),
        });
        self.save.set_sensitive(can_save || saving.is_some());
    }

    pub(super) fn has_focus(&self) -> bool {
        self.back.is_focus() || self.editor.is_focus() || self.save.is_focus()
    }
}
