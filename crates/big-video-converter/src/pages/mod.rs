//! The pages that the rows of the sidebar open.

mod assistant;
mod effects;
mod extra;
mod picture;
mod presets;
mod size;
mod sound;

use adw::prelude::*;
use big_converter_ui::current_choice;
use big_gtk_kit::dialog::{Dialog, WeakDialog};
use big_gtk_kit::dialog_page::BigDialogPage;
use big_media_convert::VideoCard;
use big_media_data::i18n::i18n;
use big_relm4_components::feedback::announce::announce;
use big_relm4_components::feedback::confirm::confirm_destructive;
use gtk::glib;

use crate::choices::Choices;
use crate::controls::Controls;
use crate::sidebar::{Event, Page};

/// Where a page opens.
pub enum Place<'a> {
    /// In a dialog over this window.
    Over(&'a gtk::Window),
    /// Beside the rows that open it, on the first page of this.
    Beside(&'a adw::NavigationView),
}

/// What holds an open page.
enum Holder {
    Dialog(WeakDialog),
    Page(glib::WeakRef<adw::NavigationPage>),
}

/// A page that shows some of the choices.
pub struct OpenPage {
    holder: Holder,
    controls: Controls,
}

impl OpenPage {
    /// Show `page` in `place`, at `choices`. `cards` are those of this
    /// computer, each with its name.
    pub fn new(
        page: Page,
        place: &Place<'_>,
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
            Page::Presets => (i18n("Presets"), 640),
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
            Page::Presets | Page::Size => None,
            Page::Extra => Some(i18n(
                "Additional options for advanced users. The defaults work well for most cases.",
            )),
        };
        if let Some(about) = about {
            view.append_description(&about);
        }
        match page {
            Page::Picture => picture::fill(content, &mut controls, cards),
            Page::Presets => presets::fill(&view, &mut controls, emit),
            Page::Sound => sound::fill(content, &mut controls, choices.format),
            Page::Effects => effects::fill(content, &mut controls, choices, emit),
            Page::Size => size::fill(content, &mut controls),
            Page::Extra => extra::fill(content, &mut controls, emit),
        }
        controls.show(choices);
        let holder = match place {
            Place::Over(parent) => {
                let dialog = Dialog::builder(Some(*parent))
                    .title(title)
                    .content_width(700)
                    .content_height(height)
                    .child(view.root())
                    .build();
                // Else a field in another row takes the keys.
                if let Some(chosen) = current_choice(content) {
                    dialog.set_focus(Some(&chosen));
                }
                dialog.present();
                Holder::Dialog(dialog.downgrade())
            }
            Place::Beside(pages) => {
                let header = view.header();
                header.set_show_start_title_buttons(false);
                header.set_show_end_title_buttons(false);
                let page = adw::NavigationPage::new(view.root(), &title);
                let row = pages.root().and_then(|root| RootExt::focus(&root));
                let row = row.map(|row| row.downgrade());
                page.connect_hidden(move |_| {
                    if let Some(row) = row.as_ref().and_then(glib::WeakRef::upgrade) {
                        row.grab_focus();
                    }
                });
                match pages
                    .visible_page()
                    .and_then(|open| pages.previous_page(&open))
                {
                    Some(first) => pages.replace(&[first, page.clone()]),
                    None => pages.push(&page),
                }
                // The keys go on there, and Escape leaves it alone.
                page.child_focus(gtk::DirectionType::TabForward);
                Holder::Page(page.downgrade())
            }
        };
        Self { holder, controls }
    }

    /// Bring it to `choices`; false once it was closed.
    #[must_use]
    pub fn show(&self, choices: &Choices) -> bool {
        let is_open = match &self.holder {
            Holder::Dialog(dialog) => dialog.upgrade().is_some(),
            Holder::Page(page) => page.upgrade().is_some(),
        };
        if is_open {
            self.controls.show(choices);
        }
        is_open
    }
}

/// Close the page that holds `widget`.
fn close(widget: &impl IsA<gtk::Widget>) {
    let pages = widget.ancestor(adw::NavigationView::static_type());
    if let Some(pages) = pages.and_downcast::<adw::NavigationView>() {
        pages.pop();
        return;
    }
    let dialog = widget.ancestor(adw::Dialog::static_type());
    if let Some(dialog) = dialog.and_downcast::<adw::Dialog>() {
        dialog.close();
    }
}

fn window_of(widget: &impl IsA<gtk::Widget>) -> Option<gtk::Window> {
    widget.root().and_downcast()
}

/// Where [`say`] says something.
pub fn told() -> gtk::Label {
    gtk::Label::builder()
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .xalign(0.0)
        .visible(false)
        .build()
}

/// Say `text` beside the buttons that were pressed.
pub fn say(told: &glib::WeakRef<gtk::Label>, text: &str) {
    if let Some(told) = told.upgrade() {
        told.set_label(text);
        told.set_visible(true);
        announce(&told, text, gtk::AccessibleAnnouncementPriority::Medium);
    }
}

/// Run `accept`, once a person agrees where someone else's file has settings
/// `reaching` files or the network, which `body` lists.
fn trusted(
    window: Option<&gtk::Window>,
    heading: &str,
    body: &str,
    reaching: &[String],
    accept: impl FnOnce() + 'static,
) {
    if reaching.is_empty() {
        accept();
        return;
    }
    confirm_destructive(
        window,
        heading,
        &body.replace("{settings}", &reaching.join("\n")),
        &i18n("Import Anyway"),
        &i18n("Cancel"),
        move |is_sure| {
            if is_sure {
                accept();
            }
        },
    );
}
