//! The search field, the path of the folder, the kinds of file to show and the
//! count under the list.

use std::rc::Rc;

use adw::prelude::*;
use big_gtk_kit::tooltip;
use big_media_data::i18n::i18n;
use big_media_runtime::media::playlist;
use gtk::glib;

use super::super::{BrowserState, FilterKind, schedule_search};

/// Kind chips: All / Folders / Videos (session-local; not persisted).
pub(crate) fn build_chips(state: &Rc<BrowserState>) {
    let chips = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .css_classes(["linked"])
        .halign(gtk::Align::Center)
        .margin_start(8)
        .margin_end(8)
        .margin_bottom(4)
        .build();

    let active = state.filter_kind.get();
    let mut group: Option<gtk::ToggleButton> = None;
    for (kind, label) in [
        (FilterKind::All, i18n("All")),
        (FilterKind::Folders, i18n("Folders")),
        (FilterKind::Videos, i18n("Videos")),
    ] {
        let filter_chip_button = gtk::ToggleButton::builder()
            .label(&label)
            .active(kind == active)
            .css_classes(["flat"])
            .build();
        if let Some(first) = &group {
            filter_chip_button.set_group(Some(first));
        } else {
            group = Some(filter_chip_button.clone());
        }
        filter_chip_button.connect_toggled({
            let state = state.clone();
            move |button| {
                if button.is_active() {
                    state.filter_kind.set(kind);
                    state.refilter();
                }
            }
        });
        chips.append(&filter_chip_button);
    }
    if let Some(panel) = state.container() {
        panel.append(&chips);
    }
}

/// Dolphin-style breadcrumb, led by "Your folders", the way back to the
/// library's places.
pub(crate) fn build_breadcrumb(state: &Rc<BrowserState>, folder: &str) {
    let segments = playlist::breadcrumb_segments(folder);

    let bar = gtk::Box::builder().spacing(0).build();
    bar.add_css_class("breadcrumb-bar");

    let places = tooltip::icon_button(
        "user-bookmarks-symbolic",
        &i18n("Your folders"),
        &["flat", "breadcrumb-btn"],
    );
    {
        let state = state.clone();
        places.connect_clicked(move |_| state.show_places());
    }
    bar.append(&places);

    let last = segments.len() - 1;
    for (i, (name, path)) in segments.iter().enumerate() {
        let sep = gtk::Label::builder().label("›").build();
        sep.add_css_class("dimmed");
        sep.add_css_class("breadcrumb-sep");
        bar.append(&sep);
        // The folder shown is where the person is, not a way somewhere.
        if i == last {
            bar.append(
                &gtk::Label::builder()
                    .label(name)
                    .css_classes(["breadcrumb-current"])
                    .build(),
            );
            continue;
        }
        let breadcrumb_button = gtk::Button::builder().label(name).build();
        breadcrumb_button.add_css_class("flat");
        breadcrumb_button.add_css_class("breadcrumb-btn");
        let path = path.clone();
        let state = state.clone();
        breadcrumb_button.connect_clicked(move |_| state.navigate_to_folder(&path));
        bar.append(&breadcrumb_button);
    }

    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::External)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .margin_start(8)
        .margin_end(8)
        .margin_bottom(4)
        .child(&bar)
        .build();
    // Each layout, as the panel opens or widens, keeps the folder shown in
    // sight: it is the last one.
    scroll.hadjustment().connect_changed({
        let scroll = scroll.downgrade();
        move |_| {
            let scroll = scroll.clone();
            // The layout under way would keep the place it began with.
            glib::idle_add_local_once(move || {
                let Some(scroll) = scroll.upgrade() else {
                    return;
                };
                let place = scroll.hadjustment();
                place.set_value(match scroll.direction() {
                    gtk::TextDirection::Rtl => place.lower(),
                    _ => place.upper(),
                });
            });
        }
    });
    if let Some(panel) = state.container() {
        panel.append(&scroll);
    }
}

/// Debounced fuzzy search entry, with the tab's buttons at its end.
pub(crate) fn build_search(state: &Rc<BrowserState>) -> gtk::SearchEntry {
    let entry = gtk::SearchEntry::builder()
        .placeholder_text(i18n("Filter…"))
        .hexpand(true)
        // The buttons beside it keep their width, and the panel its own.
        .width_chars(6)
        .max_width_chars(6)
        .build();
    entry.connect_search_changed({
        let state = state.clone();
        move |e| schedule_search(&state, e.text().to_string().to_lowercase())
    });
    if let Some(panel) = state.container() {
        let row = gtk::Box::builder()
            .spacing(6)
            .margin_start(8)
            .margin_end(8)
            .margin_bottom(4)
            .build();
        row.append(&entry);
        row.append(&super::header::build_tools(state));
        panel.append(&row);
    }
    entry
}

/// Info row: the video count, or why there is none, and a warning when a
/// recursive scan reached its limit.
pub(crate) fn build_count_summary(state: &Rc<BrowserState>, count: usize) {
    let row = gtk::Box::builder()
        .spacing(6)
        .margin_start(12)
        .margin_end(12)
        .margin_bottom(4)
        .build();

    let count_label = caption_label(&folder_count_text(state, count));
    count_label.set_wrap(true);
    count_label.set_xalign(0.0);
    count_label.set_halign(gtk::Align::Start);
    row.append(&count_label);
    state.count_label.replace(Some(count_label.downgrade()));

    if let Some(total) = state.truncated_total.get() {
        let warn = gtk::Label::builder()
            .label(i18n("(of {total})").replace("{total}", &total.to_string()))
            .css_classes(["warning", "caption"])
            .build();
        warn.set_tooltip_text(Some(
            &i18n("Showing {shown} of {total} files found. Consider filtering by subfolder.")
                .replace("{shown}", &count.to_string())
                .replace("{total}", &total.to_string()),
        ));
        row.append(&warn);
    }

    if let Some(panel) = state.container() {
        panel.append(&row);
    }
}

/// How many videos the open folder has, or why there is none.
pub(crate) fn folder_count_text(state: &BrowserState, count: usize) -> String {
    if let Some(error) = state.unreadable.get() {
        big_player_ui::media_list::unreadable_folder_text(error)
    } else if count == 0 {
        i18n("No videos in this folder")
    } else {
        super::super::video_count_text(count)
    }
}

fn caption_label(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .css_classes(["dimmed", "caption"])
        .build()
}
