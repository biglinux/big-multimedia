//! The dialog that presents the converter the first time.

use adw::prelude::*;
use big_gtk_kit::dialog::Dialog;
use big_gtk_kit::dialog_page::BigDialogPage;
use big_media_data::i18n::i18n;

use crate::app::ABOUT;

/// Tell it over `parent`.
pub fn show(parent: &adw::ApplicationWindow) {
    let title = i18n("Welcome to Big Video Converter");
    let dialog = Dialog::builder(Some(parent))
        .title(&title)
        .content_width(560)
        .content_height(640)
        .build();
    let page = BigDialogPage::scrolled();
    page.header()
        .set_title_widget(Some(&adw::WindowTitle::new("", "")));
    let content = page.content();
    content.set_spacing(16);
    let icon = gtk::Image::builder()
        .icon_name(ABOUT.app_icon)
        .pixel_size(96)
        .accessible_role(gtk::AccessibleRole::Presentation)
        .build();
    content.append(&icon);
    let heading = gtk::Label::builder()
        .label(&title)
        .wrap(true)
        .justify(gtk::Justification::Center)
        .accessible_role(gtk::AccessibleRole::Heading)
        .css_classes(["title-1"])
        .build();
    content.append(&heading);
    content.append(&uses());

    let start = gtk::Button::builder()
        .label(i18n("Let's Start"))
        .halign(gtk::Align::Center)
        .margin_top(8)
        .margin_bottom(16)
        .css_classes(["suggested-action", "pill"])
        .build();
    start.connect_clicked({
        let dialog = dialog.downgrade();
        move |_| {
            if let Some(dialog) = dialog.upgrade() {
                dialog.close();
            }
        }
    });
    let root = page.into_root();
    root.add_bottom_bar(&start);
    dialog.set_child(Some(&root));
    dialog.set_default_widget(Some(&start));
    dialog.set_focus(Some(&start));
    dialog.present();
}

fn uses() -> gtk::ListBox {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    for (icon, title, text) in [
        (
            "video-x-generic-symbolic",
            i18n("Videos That Play Anywhere"),
            i18n("MP4, MKV, WebM and others, with the help of the video card when there is one"),
        ),
        (
            "mail-send-symbolic",
            i18n("Ready to Send"),
            i18n("Presets for WhatsApp, YouTube and other places, and a maximum size for the file"),
        ),
        (
            "view-list-symbolic",
            i18n("Many Videos at a Time"),
            i18n("Whole folders too, with the size and time told before it starts"),
        ),
        (
            "edit-copy-symbolic",
            i18n("Fast Copy"),
            i18n("Changes the kind of file in seconds, without losing quality"),
        ),
        (
            "audio-speakers-symbolic",
            i18n("Sound and Subtitles"),
            i18n(
                "Less noise behind the voice, an even volume, and subtitles inside or beside the video",
            ),
        ),
        (
            "security-high-symbolic",
            i18n("Your Originals Are Kept"),
            i18n("One is only deleted if you ask, after its new video was checked"),
        ),
    ] {
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(title)
            .subtitle(text)
            .build();
        row.add_prefix(&gtk::Image::from_icon_name(icon));
        list.append(&row);
    }
    list
}
