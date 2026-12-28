//! Relm4 file-system browser tab: flat directory listing with a `..` parent,
//! instant filter, and a right-click "add to library" menu.
//!
//! Generic: the playable-file predicate, settings store, start directory and
//! menu labels come from a `FileBrowserConfig` at launch, so it serves any
//! media app (audio, video, …).
//!
//! Push-model: navigation, filtering and last-dir persistence are internal;
//! activating a file emits `FileBrowserOutput::PlayFile` and the library menu
//! emits `FileBrowserOutput::ScanFolder` for the shell to act on (queue/mpv
//! and the library scan live in the shell). Manual `impl Component` idiom.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use big_media_app::actions::install_action;
use big_media_widgets::feedback::context_popover::{
    open_context_menu_on_keys, open_context_menu_on_pointer,
};
use big_relm4_components::feedback::announce::announce_from_window;
use big_relm4_components::feedback::popover_lifecycle::unparent_popover_on_parent_teardown;
use big_relm4_components::layout::hamburger_menu::popover_menu;
use gtk::{gio, glib};
use relm4::{Component, ComponentParts, ComponentSender};

use crate::browser_node::{BrowserNode, BrowserNodeKind};
use crate::media_list::unreadable_folder_text;
use big_media_components::player_chrome::spawn_blocking_result;
use big_media_components::playlist_order::natural_cmp;
use big_media_components::text::search_text;
use big_media_data::i18n::i18n;
use big_media_data::settings::{Settings, keys};

/// Launch-time configuration making the browser media-kind agnostic.
pub struct FileBrowserConfig {
    /// Predicate deciding which files are listed and playable
    /// (e.g. `is_audio_file` / `is_video_file`).
    pub is_media_file: fn(&str) -> bool,
    /// Settings store persisting the last-visited directory.
    pub settings: Settings,
    /// Directory shown when there is no saved last directory
    /// (e.g. the XDG Music or Videos dir); the home when it does not exist.
    pub fallback_dir: PathBuf,
    /// Context-menu label: add the *current* folder to the library.
    pub add_current_label: String,
    /// Context-menu label: add the *selected* folder to the library.
    pub add_selected_label: String,
    /// Placeholder text for the filter entry.
    pub filter_placeholder: String,
}

/// Intents emitted by the file browser.
#[derive(Debug)]
pub enum FileBrowserOutput {
    /// Activated a media file: queue and (if idle) play it.
    PlayFile {
        /// Absolute file path.
        path: String,
        /// Display title (file name).
        title: String,
    },
    /// Add a folder to the library (recursive scan).
    ScanFolder(String),
}

/// Relm4 file-browser component.
///
/// Stateless model: the directory store lives via the widget tree
/// (filter model → selection → list view) and the current-dir / settings
/// handles live in the navigation closures, so nothing needs holding here.
pub struct FileBrowser;

impl Component for FileBrowser {
    type Init = FileBrowserConfig;
    type Input = ();
    type Output = FileBrowserOutput;
    type CommandOutput = ();
    type Root = gtk::Box;
    type Widgets = ();

    fn init_root() -> Self::Root {
        gtk::Box::new(gtk::Orientation::Vertical, 0)
    }

    fn init(
        config: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let FileBrowserConfig {
            is_media_file,
            settings,
            fallback_dir,
            add_current_label,
            add_selected_label,
            filter_placeholder,
        } = config;
        let filter_text = Rc::new(RefCell::new(String::new()));
        let current_dir = Rc::new(RefCell::new(PathBuf::new()));
        // Monotonic scan generation: each populate_dir bumps it so a slow scan
        // superseded by a newer navigation (incl. A→B→A back to the same dir)
        // drops its result instead of double-appending to the store.
        let scan_gen = Rc::new(Cell::new(0_u64));

        let path_label = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::Start)
            .margin_start(4)
            .css_classes(["caption"])
            .build();
        let filter_entry = gtk::SearchEntry::builder()
            .hexpand(true)
            .placeholder_text(&filter_placeholder)
            .build();
        filter_entry.update_property(&[gtk::accessible::Property::Label(&i18n("Filter files"))]);

        let toolbar = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_start(8)
            .margin_end(8)
            .margin_top(4)
            .margin_bottom(4)
            .build();
        toolbar.append(&path_label);
        toolbar.append(&filter_entry);
        root.append(&toolbar);
        let unreadable = gtk::Label::builder()
            .wrap(true)
            .margin_start(12)
            .margin_end(12)
            .margin_top(12)
            .margin_bottom(12)
            .visible(false)
            .build();
        root.append(&unreadable);

        let store = gio::ListStore::new::<BrowserNode>();

        let filter = gtk::CustomFilter::new(glib::clone!(
            #[strong] // strong: Rc filter-text data that the filter must keep alive
            filter_text,
            move |obj| {
                let needle = filter_text.borrow();
                if needle.is_empty() {
                    return true;
                }
                let Some(node) = obj.downcast_ref::<BrowserNode>() else {
                    return false;
                };
                // The way up stays, whatever the filter leaves.
                node.kind() == BrowserNodeKind::ParentFolder
                    || search_text(&node.label()).contains(needle.as_str())
            }
        ));
        let filter_model = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
        let selection = gtk::SingleSelection::new(Some(filter_model.clone()));
        let list_view = build_list_view(&selection);

        // Restore last directory from settings; fall back to the configured dir.
        // Checked off the main loop: a stale network mount can hang `stat`.
        let saved = settings.get_string(keys::FILES_LAST_DIR);
        spawn_blocking_result(
            move || {
                let saved = big_media_engines::url::media_path(&saved);
                if !saved.as_os_str().is_empty() && saved.is_dir() {
                    saved.into_owned()
                } else if fallback_dir.is_dir() {
                    fallback_dir
                } else {
                    // With no home folder at all the browser starts at the root.
                    big_os_kit::settings::home_dir().unwrap_or_else(|| PathBuf::from("/"))
                }
            },
            glib::clone!(
                #[strong]
                store,
                #[strong]
                scan_gen,
                #[strong]
                current_dir,
                #[weak]
                path_label,
                #[weak]
                unreadable,
                move |start_dir: PathBuf| {
                    current_dir.replace(start_dir.clone());
                    populate_dir(&store, &scan_gen, &start_dir, is_media_file, &unreadable);
                    path_label.set_label(&start_dir.to_string_lossy());
                }
            ),
        );

        // A folder that could not be read may be back, its drive connected again.
        root.connect_map(glib::clone!(
            #[strong]
            store,
            #[strong]
            scan_gen,
            #[strong]
            current_dir,
            #[weak]
            unreadable,
            move |_| {
                if unreadable.get_visible() {
                    let dir = current_dir.borrow().clone();
                    populate_dir(&store, &scan_gen, &dir, is_media_file, &unreadable);
                }
            }
        ));

        wire_activate(
            &list_view,
            &filter_model,
            &store,
            &current_dir,
            &scan_gen,
            &filter_entry,
            &filter_text,
            &path_label,
            &unreadable,
            &settings,
            is_media_file,
            &sender,
        );

        filter_entry.connect_search_changed(glib::clone!(
            #[strong] // strong: Rc filter-text data, so no widget⇄closure cycle
            filter_text,
            move |entry| {
                filter_text.replace(search_text(entry.text().trim()));
                filter.changed(gtk::FilterChange::Different);
            }
        ));

        install_library_menu(
            &list_view,
            &selection,
            &current_dir,
            &add_current_label,
            &add_selected_label,
            &sender,
        );

        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&list_view)
            .build();
        root.append(&scroll);

        ComponentParts {
            model: Self,
            widgets: (),
        }
    }

    fn update(
        &mut self,
        _message: Self::Input,
        _sender: ComponentSender<Self>,
        _root: &Self::Root,
    ) {
        // No inbound messages: the browser is self-driven.
    }
}

/// Build the list view with an icon+label row factory.
fn build_list_view(selection: &gtk::SingleSelection) -> gtk::ListView {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, list_item| {
        let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_top(2)
            .margin_bottom(2)
            .margin_start(8)
            .margin_end(8)
            .build();
        row.append(&gtk::Image::new());
        row.append(
            &gtk::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build(),
        );
        list_item.set_child(Some(&row));
    });
    factory.connect_bind(|_, list_item| {
        let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let Some(node) = list_item.item().and_downcast::<BrowserNode>() else {
            return;
        };
        let Some(row) = list_item.child().and_downcast::<gtk::Box>() else {
            return;
        };
        let Some(icon) = row.first_child().and_downcast::<gtk::Image>() else {
            return;
        };
        let Some(label) = icon.next_sibling().and_downcast::<gtk::Label>() else {
            return;
        };
        icon.set_icon_name(Some(&node.icon_name()));
        label.set_label(&node.label());
        list_item.set_accessible_label(&node.label());
    });

    let list_view = gtk::ListView::builder()
        .model(selection)
        .factory(&factory)
        .vexpand(true)
        .build();
    list_view.add_css_class("navigation-sidebar");
    list_view.update_property(&[gtk::accessible::Property::Label(&i18n("File browser"))]);
    list_view
}

/// Wire row activation: folders navigate in-place, files emit `PlayFile`.
#[expect(
    clippy::too_many_arguments,
    reason = "each argument is a widget or state the activation reaches"
)]
fn wire_activate(
    list_view: &gtk::ListView,
    filter_model: &gtk::FilterListModel,
    store: &gio::ListStore,
    current_dir: &Rc<RefCell<PathBuf>>,
    scan_gen: &Rc<Cell<u64>>,
    filter_entry: &gtk::SearchEntry,
    filter_text: &Rc<RefCell<String>>,
    path_label: &gtk::Label,
    unreadable: &gtk::Label,
    settings: &Settings,
    is_media_file: fn(&str) -> bool,
    sender: &ComponentSender<FileBrowser>,
) {
    let filter_model = filter_model.clone();
    let store = store.clone();
    let current_dir = current_dir.clone();
    let scan_gen = scan_gen.clone();
    let filter_entry = filter_entry.clone();
    let filter_text = filter_text.clone();
    let path_label = path_label.clone();
    let unreadable = unreadable.clone();
    let settings = settings.clone();
    let sender = sender.clone();
    list_view.connect_activate(move |_lv, pos| {
        let Some(obj) = filter_model.item(pos) else {
            return;
        };
        let Some(node) = obj.downcast_ref::<BrowserNode>() else {
            return;
        };
        match node.kind() {
            BrowserNodeKind::Folder | BrowserNodeKind::ParentFolder => {
                let new_dir = big_media_engines::url::media_path(&node.key()).into_owned();
                filter_entry.set_text("");
                filter_text.replace(String::new());
                current_dir.replace(new_dir.clone());
                populate_dir(&store, &scan_gen, &new_dir, is_media_file, &unreadable);
                path_label.set_label(&new_dir.to_string_lossy());
                let _ = settings.put_string(
                    keys::FILES_LAST_DIR,
                    &big_media_engines::url::path_text(&new_dir),
                );
            }
            _ => {
                let _ = sender.output(FileBrowserOutput::PlayFile {
                    path: node.key(),
                    title: node.label(),
                });
            }
        }
    });
}

/// Attach the "add to library" context menu: right-click, touch long-press,
/// Menu or Shift+F10.
fn install_library_menu(
    list_view: &gtk::ListView,
    selection: &gtk::SingleSelection,
    current_dir: &Rc<RefCell<PathBuf>>,
    add_current_label: &str,
    add_selected_label: &str,
    sender: &ComponentSender<FileBrowser>,
) {
    let context_menu = gio::Menu::new();
    context_menu.append(
        Some(add_current_label),
        Some("files.add-current-to-library"),
    );
    context_menu.append(
        Some(add_selected_label),
        Some("files.add-selected-to-library"),
    );
    // GtkListView does not unparent foreign children at dispose, so the
    // context menu parented on it is detached by the teardown owner.
    let popover = popover_menu(Some(context_menu.upcast_ref()));
    popover.set_parent(list_view);
    popover.set_has_arrow(false);
    unparent_popover_on_parent_teardown(list_view.upcast_ref(), &popover);

    let action_group = gio::SimpleActionGroup::new();
    let dir_ref = current_dir.clone();
    let s = sender.clone();
    install_action(&action_group, "add-current-to-library", move || {
        let dir = big_media_engines::url::path_text(&dir_ref.borrow()).into_owned();
        if !dir.is_empty() {
            let _ = s.output(FileBrowserOutput::ScanFolder(dir));
        }
    });

    let context_selected_path = Rc::new(RefCell::new(String::new()));
    let path_ref = context_selected_path.clone();
    let s = sender.clone();
    let add_selected = install_action(&action_group, "add-selected-to-library", move || {
        let path = path_ref.borrow().clone();
        if !path.is_empty() {
            let _ = s.output(FileBrowserOutput::ScanFolder(path));
        }
    });
    list_view.insert_action_group("files", Some(&action_group));

    // Opening the menu selects the row at the point, so "Add this folder" acts
    // on the row the menu opened from rather than on an earlier selection.
    let selection = selection.clone();
    let list = list_view.downgrade();
    let open_menu = Rc::new(move |x: f64, y: f64| {
        if let Some(picked) = list
            .upgrade()
            .and_then(|list| list.pick(x, y, gtk::PickFlags::DEFAULT))
        {
            // Outside a row nothing provides `listitem.select`, and the
            // selection stays.
            let _ = picked.activate_action("listitem.select", Some(&(false, false).to_variant()));
        }
        let mut on_folder = false;
        if let Some(obj) = selection.item(selection.selected())
            && let Some(node) = obj.downcast_ref::<BrowserNode>()
            && node.kind() == BrowserNodeKind::Folder
        {
            on_folder = true;
            context_selected_path.replace(node.key());
        }
        add_selected.set_enabled(on_folder);
        let point = gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1);
        popover.set_pointing_to(Some(&point));
        popover.popup();
    });

    open_context_menu_on_pointer(list_view, {
        let open_menu = open_menu.clone();
        move |_, x, y| {
            open_menu(x, y);
            true
        }
    });

    let list = list_view.downgrade();
    open_context_menu_on_keys(list_view, move |row| {
        let Some(point) = list
            .upgrade()
            .and_then(|list| row.compute_point(&list, &gtk::graphene::Point::new(0.0, 0.0)))
        else {
            return false;
        };
        let x = f64::from(point.x()) + f64::from(row.width()) / 2.0;
        let y = f64::from(point.y()) + f64::from(row.height()) / 2.0;
        open_menu(x, y);
        true
    });
}

/// Populate `store` with the media files (per `is_media_file`) and sub-folders
/// of `dir` (folders first, then case-insensitive alphabetical; `.` files
/// skipped), and show `unreadable` when `dir` cannot be read.
///
/// The `read_dir` + per-entry `stat` walk runs OFF the main thread (it can hit
/// a network mount or a huge directory and would otherwise freeze the UI on
/// every folder activation); the store is repopulated back on the main thread.
/// A stale-scan guard drops results once `current_dir` has moved on (rapid
/// folder navigation), so a slow scan never overwrites a newer directory.
fn populate_dir(
    store: &gio::ListStore,
    scan_gen: &Rc<Cell<u64>>,
    dir: &Path,
    is_media_file: fn(&str) -> bool,
    unreadable: &gtk::Label,
) {
    store.remove_all();
    unreadable.set_visible(false);

    if let Some(parent) = dir.parent() {
        store.append(&BrowserNode::parent_folder(
            &big_media_engines::url::path_text(parent),
        ));
    }

    // Bump the generation and capture it; only this scan's result is current.
    // A path comparison is not enough: navigating A→B→A spawns two scans of
    // the same dir, and both would pass a `current_dir == A` check and double
    // the store. The generation uniquely identifies each populate_dir call.
    let generation = scan_gen.get().wrapping_add(1);
    scan_gen.set(generation);

    let dir = dir.to_path_buf();
    let store = store.clone();
    let scan_gen = scan_gen.clone();
    let unreadable = unreadable.clone();
    spawn_blocking_result(
        move || scan_dir_entries(&dir, is_media_file),
        move |entries| {
            if scan_gen.get() != generation {
                return;
            }
            let entries = match entries {
                Ok(entries) => entries,
                Err(error) => {
                    log::warn!("[files] folder not read: {error}");
                    unreadable.set_label(&unreadable_folder_text(error.kind()));
                    unreadable.set_visible(true);
                    announce_from_window(
                        &unreadable,
                        &unreadable.label(),
                        gtk::AccessibleAnnouncementPriority::Medium,
                    );
                    return;
                }
            };
            for (name, path_str, is_dir) in entries {
                if is_dir {
                    store.append(&BrowserNode::folder(&name, &path_str));
                } else {
                    store.append(&BrowserNode::file_node(&name, &path_str));
                }
            }
        },
    );
}

/// Blocking directory walk run off the main thread: returns
/// `(name, path, is_dir)` for each visible sub-folder and media file, folders
/// first, then in [`natural_cmp`] order.
fn scan_dir_entries(
    dir: &Path,
    is_media_file: fn(&str) -> bool,
) -> std::io::Result<Vec<(String, String, bool)>> {
    let mut entries: Vec<(String, PathBuf, bool)> = Vec::new();
    for entry in std::fs::read_dir(dir)?.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            entries.push((name, path, true));
        } else if is_media_file(&path.to_string_lossy()) {
            entries.push((name, path, false));
        }
    }

    entries.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| natural_cmp(&a.0, &b.0)));

    Ok(entries
        .into_iter()
        .map(|(name, path, is_dir)| {
            (
                name,
                big_media_engines::url::path_text(&path).into_owned(),
                is_dir,
            )
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use relm4::ComponentController;

    #[test]
    fn folders_then_natural_order() {
        let dir = tempfile::tempdir().expect("temporary folder");
        for name in ["faixa 10.mp3", "Faixa 2.mp3", "notes.txt", ".hidden.mp3"] {
            std::fs::write(dir.path().join(name), b"").expect("write a file");
        }
        std::fs::create_dir(dir.path().join("z album")).expect("create a folder");
        let names: Vec<_> =
            scan_dir_entries(dir.path(), big_media_engines::media_files::is_audio_file)
                .expect("readable folder")
                .into_iter()
                .map(|(name, _, _)| name)
                .collect();
        assert_eq!(names, ["z album", "Faixa 2.mp3", "faixa 10.mp3"]);
        let missing = dir.path().join("missing");
        scan_dir_entries(&missing, big_media_engines::media_files::is_audio_file)
            .expect_err("an unread folder is not an empty one");
    }

    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn missing_folder_opens_home_with_way_up() {
        fn settled_labels(browser: &gtk::Box) -> Vec<String> {
            let context = glib::MainContext::default();
            for _ in 0..50 {
                while context.pending() {
                    context.iteration(false);
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            big_gtk_kit::widget_tree::descendants(browser)
                .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
                .filter(gtk::Label::is_mapped)
                .map(|label| label.label().into())
                .collect()
        }

        gtk::init().unwrap();
        let home = big_os_kit::settings::home_dir().unwrap();
        std::fs::create_dir_all(home.join("Discos")).unwrap();
        let browser = FileBrowser::builder()
            .launch(FileBrowserConfig {
                is_media_file: big_media_engines::media_files::is_audio_file,
                settings: Settings::for_audio(),
                fallback_dir: home.join("missing"),
                add_current_label: String::new(),
                add_selected_label: String::new(),
                filter_placeholder: String::new(),
            })
            .detach();
        let window = gtk::Window::builder()
            .default_width(360)
            .default_height(480)
            .child(browser.widget())
            .build();
        window.present();

        let shown = settled_labels(browser.widget());
        assert!(
            shown.contains(&home.to_string_lossy().into_owned()),
            "{shown:?}"
        );
        assert!(shown.contains(&"Discos".to_owned()), "{shown:?}");

        let filter = browser
            .widget()
            .first_child()
            .and_then(|toolbar| toolbar.last_child())
            .and_downcast::<gtk::SearchEntry>()
            .unwrap();
        filter.set_text("no such name");
        let shown = settled_labels(browser.widget());
        assert!(shown.contains(&i18n("Parent folder")), "{shown:?}");
        assert!(!shown.contains(&"Discos".to_owned()), "{shown:?}");
        window.destroy();
    }
}
