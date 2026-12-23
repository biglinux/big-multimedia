//! Library-panel file IO + folder-management dialogs (push-model).
//!
//! Free functions the panel calls when the user opens the watch-folder
//! manager. The panel never touches the DB or the scanner:
//! every action emits an `Output` intent and the shell runs the query/scan.
//! `parent` is the toplevel window, which both the file dialog and the alerts
//! take.

use std::cell::RefCell;
use std::rc::Rc;

use big_gtk_kit::tooltip;

use adw::prelude::*;
use gtk::glib;

use big_gtk_kit::file_dialog::{self, FileRequest};
use big_media_widgets::input::button_content::{BigButtonContentSpec, build_button};
use big_media_widgets::list::detail_row::{BigDetailRow, BigDetailRowSpec};
use big_relm4_components::layout::dialog_page::BigDialogPage;
use big_relm4_components::list::button_strip_row::{BigButtonStripRow, BigButtonStripRowSpec};
use relm4::ComponentSender;

use crate::db::models::WatchFolder;
use crate::i18n::i18n;

use super::library_panel::{LibraryPanel, LibraryPanelOutput};

const MUSIC_FOLDERS_DIALOG_WIDTH: i32 = 600;
const MUSIC_FOLDERS_DIALOG_HEIGHT: i32 = 560;
const MUSIC_FOLDERS_CONTENT_WIDTH: i32 = 560;
const MUSIC_FOLDERS_TIGHTENING_WIDTH: i32 = 420;

/// A scan opens its own progress dialog. Stacked over this one, Escape closed
/// the progress (cancelling the scan) and left this identical-looking dialog,
/// so it read as Escape doing nothing: leave before the scan starts.
fn close_enclosing_dialog(widget: &impl IsA<gtk::Widget>) {
    if let Some(dialog) = widget
        .ancestor(adw::Dialog::static_type())
        .and_downcast::<adw::Dialog>()
    {
        dialog.close();
    }
}

/// Present the "Manage Music Folders" dialog: lists the shell-supplied watch
/// folders, an add-folder picker, a remove button per row, and a scan-now
/// button. Add/remove/scan emit `Output` intents; the shell owns the DB +
/// scanner and tells the returned list how a removal went.
pub(super) fn show_manage_folders(
    parent: &gtk::Window,
    folders: &[WatchFolder],
    sender: &ComponentSender<LibraryPanel>,
) -> WatchFolderList {
    let page = BigDialogPage::scrolled_clamped(
        MUSIC_FOLDERS_CONTENT_WIDTH,
        MUSIC_FOLDERS_TIGHTENING_WIDTH,
    );
    page.root()
        .update_property(&[gtk::accessible::Property::Label(&i18n("Music Folders"))]);

    let content = page.content();
    content.set_spacing(14);
    content.append(&build_intro_label());
    let (folders_card, folder_list) = build_folders_card(parent, folders, sender);
    content.append(&folders_card);
    content.append(&build_tips_card());
    let review = gtk::Button::with_label(&i18n("Review Unavailable Files"));
    let out = sender.clone();
    review.connect_clicked(move |_| {
        let _ = out.output(LibraryPanelOutput::ReviewUnavailable);
    });
    content.append(&review);

    let dialog = big_gtk_kit::dialog::Dialog::builder(Some(parent))
        .title(i18n("Music Folders"))
        .content_width(MUSIC_FOLDERS_DIALOG_WIDTH)
        .content_height(MUSIC_FOLDERS_DIALOG_HEIGHT)
        .build();
    dialog.set_child(Some(&page.into_root()));
    dialog.present();
    folder_list
}

/// The folder rows of an open dialog, which a removal's end changes.
#[derive(Clone)]
pub(super) struct WatchFolderList {
    list: glib::WeakRef<gtk::ListBox>,
    add_folder: glib::WeakRef<gtk::Button>,
    failure: glib::WeakRef<gtk::Label>,
    /// The folder's DB id and its remove button, in row order.
    rows: Rc<RefCell<Vec<(i64, glib::WeakRef<gtk::Button>)>>>,
}

impl WatchFolderList {
    /// Take out the row of a folder no longer watched, moving the focus it had
    /// to the next one, or say that folder `id` is still watched.
    pub(super) fn removal_ended(&self, id: i64, removed: bool) {
        let (Some(list), Some(add_folder), Some(failure)) = (
            self.list.upgrade(),
            self.add_folder.upgrade(),
            self.failure.upgrade(),
        ) else {
            return;
        };
        let Some(index) = self.rows.borrow().iter().position(|row| row.0 == id) else {
            return;
        };
        failure.set_visible(!removed);
        let button = self.rows.borrow()[index].1.upgrade();
        let row = i32::try_from(index)
            .ok()
            .and_then(|at| list.row_at_index(at));
        let (Some(button), Some(row)) = (button, row) else {
            return;
        };
        if !removed {
            row.remove_css_class("dimmed");
            failure.announce(&failure.text(), gtk::AccessibleAnnouncementPriority::Medium);
            return;
        }
        let had_focus = button.is_focus();
        let next = {
            let mut rows = self.rows.borrow_mut();
            rows.remove(index);
            let next = rows.get(index).or(rows.last());
            next.and_then(|row| row.1.upgrade())
        };
        list.remove(&row);
        if next.is_none() {
            list.append(&no_folders_row());
        }
        if had_focus {
            next.unwrap_or(add_folder).grab_focus();
        }
    }
}

/// A framed card with an icon and heading on top; returns the card and the
/// padded box below the heading that takes its content.
fn titled_card(icon_name: &str, title: &str, spacing: i32) -> (gtk::Box, gtk::Box) {
    let inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(spacing)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();
    let header = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(10)
        .build();
    let icon = gtk::Image::from_icon_name(icon_name);
    icon.set_pixel_size(24);
    icon.set_valign(gtk::Align::Center);
    header.append(&icon);
    let title = gtk::Label::builder()
        .label(title)
        .hexpand(true)
        .xalign(0.0)
        .build();
    title.add_css_class("heading");
    header.append(&title);
    inner.append(&header);

    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["card"])
        .build();
    card.append(&inner);
    (card, inner)
}

/// The framed "Monitored Folders" card: header, description, the folder list,
/// and the add/scan button strip.
fn build_folders_card(
    parent: &gtk::Window,
    folders: &[WatchFolder],
    sender: &ComponentSender<LibraryPanel>,
) -> (gtk::Box, WatchFolderList) {
    let (card, inner) = titled_card("folder-music-symbolic", &i18n("Monitored Folders"), 12);

    let desc = gtk::Label::builder()
        .label(i18n(
            "These folders are scanned for audio files. \
             Removing a folder stops monitoring it. Tracks and ratings are kept until you explicitly review unavailable files.",
        ))
        .wrap(true)
        .xalign(0.0)
        .build();
    desc.add_css_class("dim-label");
    inner.append(&desc);

    let (list, rows) = build_folders_list(folders, sender);
    inner.append(&list);
    let failure = gtk::Label::builder()
        .label(i18n("The folder could not be removed. Try again."))
        .css_classes(["error"])
        .wrap(true)
        .xalign(0.0)
        .visible(false)
        .build();
    inner.append(&failure);
    let (buttons, add_folder) = build_folder_buttons(parent, sender);
    inner.append(&buttons);

    let folder_list = WatchFolderList {
        list: list.downgrade(),
        add_folder: add_folder.downgrade(),
        failure: failure.downgrade(),
        rows: Rc::new(RefCell::new(rows)),
    };
    (card, folder_list)
}

/// What the list shows without folders.
fn no_folders_row() -> adw::ActionRow {
    let empty = BigDetailRow::new(
        BigDetailRowSpec::new(i18n("No Folders Added Yet"))
            .subtitle(i18n(
                "Click the button below to add your first music folder",
            ))
            .prefix_icon_name("folder-new-symbolic"),
    )
    .into_root();
    empty.add_css_class("dim-label");
    empty
}

/// The boxed-list of watch folders (or an empty-state row) and each row's
/// remove button, which emits `RemoveWatchFolder`.
fn build_folders_list(
    folders: &[WatchFolder],
    sender: &ComponentSender<LibraryPanel>,
) -> (gtk::ListBox, Vec<(i64, glib::WeakRef<gtk::Button>)>) {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list".to_string()])
        .build();
    list.update_property(&[gtk::accessible::Property::Label(&i18n("Music Folders"))]);

    if folders.is_empty() {
        list.append(&no_folders_row());
    }

    let mut rows = Vec::with_capacity(folders.len());
    for folder in folders {
        let folder_label = abbreviate_home(&folder.path);
        let strip = BigButtonStripRow::new(
            BigButtonStripRowSpec::new(&folder_label).prefix_icon_name("folder-symbolic"),
        );
        let remove_folder_button = build_remove_button(&folder_label);
        let folder_id = folder.id;
        let out = sender.clone();
        remove_folder_button.connect_clicked(move |button| {
            let _ = out.output(LibraryPanelOutput::RemoveWatchFolder { id: folder_id });
            if let Some(row) = button.ancestor(gtk::ListBoxRow::static_type()) {
                row.add_css_class("dimmed");
            }
        });
        strip.append(&remove_folder_button);
        rows.push((folder_id, remove_folder_button.downgrade()));
        list.append(&strip.into_root());
    }
    (list, rows)
}

/// The add-folder + scan-now button row under the folder list, and the first.
fn build_folder_buttons(
    parent: &gtk::Window,
    sender: &ComponentSender<LibraryPanel>,
) -> (gtk::Box, gtk::Button) {
    let buttons = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .margin_top(4)
        .build();

    let add_folder_button = build_button(
        &BigButtonContentSpec::new("folder-new-symbolic", i18n("Add Folder"))
            .accessible_label(i18n("Add music folder"))
            .css_classes(["suggested-action", "pill"]),
    );
    add_folder_button.set_halign(gtk::Align::Start);
    let out_add = sender.clone();
    let parent_weak = parent.downgrade();
    add_folder_button.connect_clicked(move |button| {
        let Some(window) = parent_weak.upgrade() else {
            return;
        };
        let out = out_add.clone();
        let button = button.downgrade();
        file_dialog::present(
            Some(window.upcast_ref::<gtk::Window>()),
            FileRequest::select_folder().titled(i18n("Select Music Folder")),
            move |answer| {
                let Some(path) = file_dialog::local_path(answer) else {
                    return;
                };
                if let Some(button) = button.upgrade() {
                    close_enclosing_dialog(&button);
                }
                let _ = out.output(LibraryPanelOutput::AddWatchFolder { path });
            },
        );
    });
    buttons.append(&add_folder_button);

    let scan_now_button = build_button(
        &BigButtonContentSpec::new("view-refresh-symbolic", i18n("Scan Now"))
            .accessible_description(i18n("Scan all monitored folders now"))
            .css_class("pill"),
    );
    let out_scan = sender.clone();
    scan_now_button.connect_clicked(move |button| {
        close_enclosing_dialog(button);
        let _ = out_scan.output(LibraryPanelOutput::ScanNow);
    });
    buttons.append(&scan_now_button);
    (buttons, add_folder_button)
}

/// Rewrite a path inside the home folder to a `~`-abbreviated display form.
pub(super) fn abbreviate_home(path: &str) -> String {
    let Some(home) = big_os_kit::settings::home_dir() else {
        return path.to_string();
    };
    let path = big_media_engines::url::media_path(path);
    match path.strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// Error-styled circular trash button used for each folder row.
fn build_remove_button(folder_label: &str) -> gtk::Button {
    let remove_folder_button = tooltip::icon_button(
        "user-trash-symbolic",
        &i18n("Stop monitoring this folder; keep its tracks"),
        &["flat", "circular", "error"],
    );
    remove_folder_button.set_valign(gtk::Align::Center);
    remove_folder_button.update_property(&[gtk::accessible::Property::Label(&format!(
        "{}: {folder_label}",
        i18n("Remove folder")
    ))]);
    remove_folder_button
}

/// The dialog's lead-in paragraph.
fn build_intro_label() -> gtk::Label {
    let intro = gtk::Label::builder()
        .label(i18n(
            "Add folders where your music files are stored. \
             The player scans these folders to build your library, \
             organizing tracks by artist, album, and genre automatically.",
        ))
        .wrap(true)
        .xalign(0.0)
        .build();
    intro.add_css_class("dim-label");
    intro.set_margin_bottom(4);
    intro
}

/// The framed "Tips" card at the bottom of the dialog.
fn build_tips_card() -> gtk::Box {
    let (card, inner) = titled_card("dialog-information-symbolic", &i18n("Tips"), 8);

    for text in [
        i18n("• Supported formats: MP3, FLAC, OGG, Opus, M4A, WAV, WMA, AAC, APE, WavPack"),
        i18n("• Subfolders are included automatically; no need to add each one"),
        i18n(
            "• Use the Files tab to play files from any folder without adding them to the library",
        ),
    ] {
        let tip = gtk::Label::builder()
            .label(text)
            .wrap(true)
            .xalign(0.0)
            .build();
        tip.add_css_class("dim-label");
        inner.append(&tip);
    }

    card
}

#[cfg(test)]
mod tests {
    use super::*;
    use relm4::{Component, ComponentController};

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn removed_folder_leaves_the_list() {
        use crate::audio::ui::library_panel::LibraryPanelInput;
        gtk::init().expect("isolated GTK session");
        adw::init().expect("libadwaita");
        let panel = LibraryPanel::builder().launch(()).detach();
        let window = big_media_widgets::layout::secondary_window::secondary_window(|builder| {
            builder
                .default_width(800)
                .default_height(700)
                .content(panel.widget())
        });
        window.present();
        let folder = |id, path: &str| WatchFolder {
            id,
            path: path.to_owned(),
            enabled: true,
        };
        let folders = vec![folder(1, "/music/a"), folder(2, "/music/b")];
        panel.emit(LibraryPanelInput::ShowManageFolders(folders));
        let context = glib::MainContext::default();
        let settle = || {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(600);
            while std::time::Instant::now() < until {
                context.iteration(false);
            }
        };
        settle();
        let open = panel.model().watch_folders.clone().expect("folder list");
        let removed = |id, removed| {
            panel.emit(LibraryPanelInput::WatchFolderRemoved { id, removed });
            settle();
        };
        let button = |index: usize| open.rows.borrow()[index].1.upgrade().expect("button");
        let failure = open.failure.upgrade().expect("failure label");

        assert!(button(0).grab_focus());
        removed(1, false);
        assert!(failure.is_visible() && button(0).is_focus());
        removed(1, true);
        assert!(!failure.is_visible() && button(0).is_focus());
        assert_eq!(open.rows.borrow().len(), 1);
        removed(2, true);
        let list = open.list.upgrade().expect("list");
        assert!(list.row_at_index(0).is_some() && list.row_at_index(1).is_none());
        assert!(open.add_folder.upgrade().expect("button").is_focus());
        window.destroy();
    }

    #[cfg(not(miri))]
    #[test]
    fn abbreviate_home_rewrites_prefix() {
        let home = big_os_kit::settings::home_dir().expect("an absolute home folder");
        let input = home.join("Music/Albums");
        assert_eq!(
            abbreviate_home(&input.to_string_lossy()),
            "~/Music/Albums".to_string()
        );
    }

    #[cfg(not(miri))]
    #[test]
    fn abbreviate_home_keeps_external_path() {
        assert_eq!(
            abbreviate_home("/mnt/media/lib"),
            "/mnt/media/lib".to_string()
        );
        let home = big_os_kit::settings::home_dir().expect("an absolute home folder");
        let sibling = format!("{}2/Music", home.display());
        assert_eq!(abbreviate_home(&sibling), sibling);
    }
}
