use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use super::super::BrowserState;
use super::model::{build_selection, child_factory, finish_list_view};
use super::rows::{
    RowMarks, attach_context_menu, attach_context_menu_keys, folder_row_name, mark_unbound_rows,
    set_accent, video_row_name,
};
use crate::media::playlist::{self, EntryKind, PlaylistEntry};

/// ListView factory: icon + name + a metadata caption line per row.
pub(crate) fn build_list_view(
    state: &Rc<BrowserState>,
    store: gio::ListStore,
    folder_count: u32,
) -> gtk::ScrolledWindow {
    let (selection, filter) = build_selection(state, &store);

    let factory = child_factory(state, build_list_row);
    let generation = state.scan_generation.get();

    factory.connect_bind({
        let state = state.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(obj) = item.item().and_downcast::<glib::BoxedAnyObject>() else {
                return;
            };
            let entry: std::cell::Ref<PlaylistEntry> = obj.borrow();
            let Some(row) = item.child().and_downcast::<gtk::Box>() else {
                return;
            };
            let Some((icon, label, meta)) = row_parts(&row) else {
                return;
            };

            match entry.kind {
                EntryKind::ParentFolder | EntryKind::Folder => {
                    let folder_icon = if entry.kind == EntryKind::ParentFolder {
                        "go-up-symbolic"
                    } else {
                        "folder-symbolic"
                    };
                    icon.set_icon_name(Some(folder_icon));
                    icon.remove_css_class("accent");
                    label.set_label(&entry.display_name);
                    label.remove_css_class("accent");
                    meta.set_visible(false);
                    RowMarks::default().apply_to_row(&row);
                    row.set_widget_name(&folder_row_name(&entry.path));
                    item.set_accessible_label(&entry.display_name);
                }
                EntryKind::Video => {
                    paint_marks(&state, &row, &icon, &label, &entry);
                    label.set_label(&entry.display_name);
                    item.set_accessible_label(&entry.display_name);
                    meta.set_visible(true);
                    meta.set_label("");

                    let token = video_row_name(entry.index);
                    row.set_widget_name(&token);
                    if state.scan_generation.get() != generation {
                        return;
                    }
                    spawn_meta_probe(entry.path.clone(), token, row.downgrade(), meta.downgrade());
                }
            }
        }
    });

    mark_unbound_rows(&factory);

    let list = gtk::ListView::new(Some(selection.clone()), Some(factory));
    attach_context_menu_keys(state, &list);
    list.set_single_click_activate(true);
    list.add_css_class("navigation-sidebar");
    finish_list_view(state, &list, &selection, store, filter, folder_count)
}

/// A row's icon, name and caption, as [`build_list_row`] lays them out.
fn row_parts(row: &gtk::Box) -> Option<(gtk::Image, gtk::Label, gtk::Label)> {
    let hbox = row.first_child()?;
    let icon = hbox.first_child()?;
    let label = icon.next_sibling()?;
    let meta = hbox.next_sibling()?;
    Some((
        icon.downcast().ok()?,
        label.downcast().ok()?,
        meta.downcast().ok()?,
    ))
}

/// Show whether the video `entry` plays and, in select mode, is chosen.
fn paint_marks(
    state: &BrowserState,
    row: &gtk::Box,
    icon: &gtk::Image,
    label: &gtk::Label,
    entry: &PlaylistEntry,
) {
    let marks = RowMarks::of(state, entry);
    // In select mode the leading icon becomes a checkbox.
    icon.set_icon_name(Some(if marks.selecting {
        marks.checkbox_icon()
    } else if marks.current {
        "media-playback-start-symbolic"
    } else {
        "video-x-generic-symbolic"
    }));
    set_accent(icon, marks.current || marks.selected);
    set_accent(label, marks.current);
    marks.apply_to_row(row);
}

/// [`paint_marks`] again on a row already bound to `entry`.
pub(super) fn repaint(state: &BrowserState, row: &gtk::Box, entry: &PlaylistEntry) {
    if let Some((icon, label, _)) = row_parts(row) {
        paint_marks(state, row, &icon, &label, entry);
    }
}

/// Probe a video's metadata off-thread; paint the caption only if the row still
/// holds the same bind token.
fn spawn_meta_probe(
    path: String,
    token: String,
    row_weak: glib::WeakRef<gtk::Box>,
    meta_weak: glib::WeakRef<gtk::Label>,
) {
    glib::spawn_future_local(async move {
        let meta = gio::spawn_blocking(move || playlist::probe_metadata_cached(&path))
            .await
            .ok()
            .flatten();
        if row_weak.upgrade().map(|r| r.widget_name()) != Some(token.into()) {
            return;
        }
        if let (Some(meta), Some(label)) = (meta, meta_weak.upgrade()) {
            let summary = playlist::meta_summary(&meta);
            if !summary.is_empty() {
                label.set_label(&summary);
            }
        }
    });
}

/// A row: icon and name, with a metadata caption line below.
fn build_list_row(state: &Rc<BrowserState>) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Vertical, 0);

    let hbox = gtk::Box::builder()
        .spacing(8)
        .margin_start(8)
        .margin_end(8)
        .margin_top(6)
        .margin_bottom(2)
        .build();
    let icon = gtk::Image::builder()
        .icon_name("video-x-generic-symbolic")
        .pixel_size(16)
        .build();
    hbox.append(&icon);
    let label = gtk::Label::builder()
        .halign(gtk::Align::Start)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    hbox.append(&label);
    row.append(&hbox);

    let meta = gtk::Label::builder()
        .halign(gtk::Align::Start)
        .margin_start(32)
        .margin_end(8)
        .margin_bottom(4)
        .css_classes(["dim-label", "caption"])
        .build();
    row.append(&meta);

    attach_context_menu(state, &row);
    row
}
