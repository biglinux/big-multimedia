//! The dialogs that the rows of the sidebar open.

mod effects;
mod extra;
mod picture;
mod size;
mod sound;

use big_gtk_kit::dialog::{Dialog, WeakDialog};
use big_gtk_kit::dialog_page::BigDialogPage;
use big_media_convert::VideoCard;
use big_media_data::i18n::i18n;
use gtk::prelude::*;

use crate::choices::Choices;
use crate::controls::Controls;
use crate::sidebar::{Event, Page};

/// A dialog that shows some of the choices.
pub struct OpenPage {
    dialog: WeakDialog,
    controls: Controls,
}

impl OpenPage {
    /// Show `page` over `parent`, at `choices`. `cards` are those of this
    /// computer, each with its name.
    pub fn new(
        page: Page,
        parent: &impl IsA<gtk::Widget>,
        choices: &Choices,
        cards: &[(VideoCard, String)],
        emit: impl Fn(Event) + Clone + 'static,
    ) -> Self {
        let mut controls = Controls::new({
            let emit = emit.clone();
            move |change| emit(Event::Change(change))
        });
        let view = BigDialogPage::scrolled();
        let content = view.content();
        let (title, height) = match page {
            Page::Picture => (i18n("Video Encoding"), 640),
            Page::Sound => (i18n("Audio"), 360),
            Page::Effects => (i18n("Audio Settings"), 640),
            Page::Size => (i18n("Maximum size"), 640),
            Page::Extra => (i18n("Extra"), 520),
        };
        let about = match page {
            Page::Picture => Some(i18n(
                "Configure how your video will be encoded. The defaults work well for most cases.",
            )),
            Page::Sound => Some(i18n("Audio will be converted using the settings below.")),
            Page::Effects => Some(i18n(
                "Improve your audio by removing noise, controlling volume and enhancing voice clarity.",
            )),
            Page::Size => None,
            Page::Extra => Some(i18n(
                "Additional options for advanced users. The defaults work well for most cases.",
            )),
        };
        if let Some(about) = about {
            view.append_description(&about);
        }
        match page {
            Page::Picture => picture::fill(content, &mut controls, cards),
            Page::Sound => sound::fill(content, &mut controls, choices.format),
            Page::Effects => effects::fill(content, &mut controls, choices, emit),
            Page::Size => size::fill(content, &mut controls),
            Page::Extra => extra::fill(content, &mut controls, emit),
        }
        controls.show(choices);
        let dialog = Dialog::builder(Some(parent))
            .title(title)
            .content_width(700)
            .content_height(height)
            .child(view.root())
            .build();
        dialog.present();
        Self {
            dialog: dialog.downgrade(),
            controls,
        }
    }

    /// Bring it to `choices`; false once it was closed.
    #[must_use]
    pub fn show(&self, choices: &Choices) -> bool {
        let is_open = self.dialog.upgrade().is_some();
        if is_open {
            self.controls.show(choices);
        }
        is_open
    }
}
