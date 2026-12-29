//! What shows in place of an empty playlist, and the hint that rows can be
//! dragged.

use std::rc::Rc;

use adw::prelude::*;
use big_gtk_kit::tooltip;
use big_media_data::i18n::i18n;
use big_media_data::settings::keys;

use super::super::{BrowserState, SidebarMode, VideoBrowserSidebarOutput};
use super::header::{add_files, build_tools_row};

/// Playlist mode empty state: the queue has nothing in it. Add files, go
/// to a folder in the other tab, or drop videos on the panel.
pub(crate) fn build_playlist_empty_state(state: &Rc<BrowserState>) {
    build_tools_row(state);
    let add = pill_button(&i18n("Add Files"), &["pill", "suggested-action"], {
        let state = state.clone();
        move || add_files(&state)
    });
    let folder = pill_button(&i18n("Choose From a Folder"), &["pill"], {
        let state = state.clone();
        move || {
            let _ = state
                .sender
                .output(VideoBrowserSidebarOutput::ShowTab(SidebarMode::Files));
        }
    });
    build_status_page(
        state,
        "view-list-symbolic",
        &i18n("Your Playlist Is Empty"),
        &i18n("Drop videos here, or pick them in a folder"),
        &[add, folder],
    );
}

/// Shown once the playlist has two videos, until closed: how to reorder.
pub(crate) fn build_reorder_hint(state: &Rc<BrowserState>) {
    let row = gtk::Box::builder()
        .spacing(8)
        .margin_start(8)
        .margin_end(8)
        .margin_bottom(4)
        .css_classes(["panel-backed"])
        .build();
    row.append(&gtk::Image::from_icon_name("list-drag-handle-symbolic"));
    row.append(
        &gtk::Label::builder()
            .label(i18n(
                "Drag a video by its handle to change the order, or use Alt+Up and Alt+Down",
            ))
            .wrap(true)
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["caption"])
            .build(),
    );
    let close = tooltip::icon_button(
        "window-close-symbolic",
        &i18n("Got it"),
        &["flat", "circular"],
    );
    close.set_valign(gtk::Align::Center);
    {
        let state = state.clone();
        let row = row.downgrade();
        close.connect_clicked(move |_| {
            let _ = state
                .settings
                .put_bool(keys::PLAYLIST_REORDER_HINT_SEEN, true);
            if let Some(row) = row.upgrade() {
                row.set_visible(false);
            }
        });
    }
    row.append(&close);
    if let Some(panel) = state.container() {
        panel.append(&row);
    }
}

/// Centered status page with an icon, title, description, and a row of pills.
fn build_status_page(
    state: &Rc<BrowserState>,
    icon: &str,
    title: &str,
    description: &str,
    buttons: &[gtk::Button],
) {
    let status = adw::StatusPage::builder()
        .icon_name(icon)
        .title(title)
        .description(description)
        .css_classes(["compact"])
        .build();

    // Stacked: side by side they did not fit the panel's width.
    let button_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .halign(gtk::Align::Center)
        .margin_top(8)
        .build();
    for btn in buttons {
        button_row.append(btn);
    }

    let container = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .vexpand(true)
        .valign(gtk::Align::Center)
        .build();
    container.append(&status);
    container.append(&button_row);
    if let Some(panel) = state.container() {
        panel.append(&container);
    }
}

/// A pill button wired to `on_click`.
fn pill_button(label: &str, classes: &[&str], on_click: impl Fn() + 'static) -> gtk::Button {
    let pill_button = gtk::Button::builder()
        .label(label)
        .css_classes(classes)
        .build();
    pill_button.connect_clicked(move |_| on_click());
    pill_button
}
