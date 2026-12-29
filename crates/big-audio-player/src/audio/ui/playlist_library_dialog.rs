//! Playlist library dialog: one dialog for everything playlist-related.
//!
//! Sidebar + content split. The sidebar holds the actions:
//! 1. **Save** the current queue as a new playlist.
//! 2. **Generate** from listening stats (most played / recently added / never
//!    played): loads the set into the queue (save it with "Save Queue as Playlist").
//! 3. **Import / Export**: single-file import, batch folder import, export-all.
//!
//! The content pane lists the saved playlists (load / rename / export / delete).
//!
//! Push-model Relm4 `Component`: the shell owns the DB + queue, so every action
//! is an `Output` intent; the shell performs it and pushes the refreshed list
//! back via `PlaylistLibraryDialogInput::SetPlaylists`.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use big_media_widgets::input::button_content::{BigButtonContentSpec, build_button};
use big_media_widgets::layout::{
    dialog_footer::{BigDialogFooter, BigDialogFooterSpec},
    media_window::MediaNotice,
    name_prompt::{BigNamePromptSpec, prompt_free_name},
    secondary_window::secondary_window,
    sidebar_dialog::{BigSidebarDialog, BigSidebarDialogSpec},
};
use big_media_widgets::list::{
    list_box_rows::FocusedRow,
    navigation_row::{BigNavigationRow, BigNavigationRowSpec},
};
use big_relm4_components::layout::{
    dialog_page::BigDialogPage, preferences::BigPreferencesGroupSpec,
    widget_container::clear_box_children,
};
use gtk::glib;
use relm4::{Component, ComponentParts, ComponentSender};

use big_media_data::i18n::i18n;

use super::track_count_duration_text;

/// `(id, name, track_count, total_secs)` for one saved playlist.
pub type PlaylistEntry = (i64, String, i64, f64);

/// Inputs pushed by the shell.
#[derive(Debug)]
pub enum PlaylistLibraryDialogInput {
    /// Replace the displayed list with the shell-resolved playlists.
    SetPlaylists(Vec<PlaylistEntry>),
    /// Say what the last action did, or clear what is said.
    SetNotice(Option<String>),
}

/// The names a new playlist cannot have, shared with the save button.
type PlaylistNames = Rc<RefCell<Vec<String>>>;

/// Ask a playlist's name, refusing those in `taken`.
pub(super) fn prompt_playlist_name(
    parent: Option<&gtk::Widget>,
    spec: &BigNamePromptSpec,
    taken: Vec<String>,
    on_accept: impl Fn(String) + 'static,
) {
    let hint = i18n("A playlist with this name already exists");
    prompt_free_name(parent, spec, taken, &hint, on_accept);
}

/// The prompt that names the playlist the queue is saved as.
pub(super) fn save_queue_prompt_spec() -> BigNamePromptSpec {
    BigNamePromptSpec {
        title: i18n("Save Queue as Playlist"),
        description: Some(i18n("Name for the new playlist")),
        entry_title: i18n("Playlist name"),
        prefill: String::new(),
        accept_label: i18n("Save"),
        content_width: 420,
        content_height: 240,
    }
}

fn rename_playlist_prompt_spec(current_name: &str) -> BigNamePromptSpec {
    BigNamePromptSpec {
        title: i18n("Rename Playlist"),
        description: Some(i18n("New name")),
        entry_title: i18n("Playlist name"),
        prefill: current_name.to_string(),
        accept_label: i18n("Save"),
        content_width: 420,
        content_height: 240,
    }
}

/// A set of songs chosen by the listening stats.
#[derive(Debug, Clone, Copy)]
pub enum SmartPlaylist {
    MostPlayed,
    RecentlyAdded,
    NeverPlayed,
}

/// Action intents emitted to the shell.
#[derive(Debug, Clone)]
pub enum PlaylistLibraryDialogOutput {
    /// Ask the name to save the current queue under.
    NameQueue,
    /// Load this playlist into the queue and play it.
    Load(i64),
    /// Rename this playlist.
    Rename { id: i64, name: String },
    /// Delete this playlist.
    Delete(i64),
    /// Export this playlist to a file (shell opens the save picker).
    Export(i64),
    /// Import a single playlist file as a new saved playlist.
    Import,
    /// Import every playlist file in a chosen folder.
    ImportFolder,
    /// Export all saved playlists to a chosen folder.
    ExportAll,
    /// Load this set into the queue and play.
    GenerateLoad(SmartPlaylist),
}

/// The playlist library dialog component.
pub struct PlaylistLibraryDialog {
    /// Container holding the (rebuilt) saved-playlists list / empty state.
    list_slot: gtk::Box,
    /// The reusable sidebar-dialog scaffold (for the live content title).
    layout: BigSidebarDialog,
    /// Over the list: the main window's own notice is behind this one.
    notice: MediaNotice,
    names: PlaylistNames,
    save_button: gtk::Button,
}

impl Component for PlaylistLibraryDialog {
    type Init = ();
    type Input = PlaylistLibraryDialogInput;
    type Output = PlaylistLibraryDialogOutput;
    type Root = adw::Window;
    type Widgets = adw::Window;
    type CommandOutput = ();

    fn init_root() -> Self::Root {
        // A resizable `adw::Window` (like the Preferences window), not the fixed
        // `adw::Dialog`, so users can size the playlist list to taste.
        secondary_window(|builder| {
            builder
                .title(i18n("Manage Playlists"))
                .default_width(820)
                .default_height(640)
                .width_request(360)
                .height_request(300)
                .modal(true)
                .destroy_with_parent(true)
        })
    }

    fn init(
        _init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        // Hide while the controller is reused; shutdown destroys the window.
        // Signal arg, no capture: a strong `root` clone here is a self-cycle
        // that pins the window past controller drop.
        root.connect_close_request(|win| {
            win.set_visible(false);
            glib::Propagation::Stop
        });

        // Canonical Adwaita sidebar layout, from the shared scaffold (no direct
        // NavigationSplitView assembly here).
        let layout = BigSidebarDialog::install(
            &root,
            &BigSidebarDialogSpec::new(i18n("Manage Playlists"))
                .content_title(i18n("Your Playlists")),
        );
        // Too narrow for both, the playlists stay and Back leads to the actions.
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            700.0,
            adw::LengthUnit::Sp,
        ));
        narrow.add_setter(layout.root(), "collapsed", Some(&true.to_value()));
        big_gtk_kit::breakpoint::add(&root, narrow);
        big_gtk_kit::split_view::set_show_content(layout.root(), true);
        let names = PlaylistNames::default();

        // Sidebar: save action sits in the (flat, title-less) header; the
        // generate + import/export groups fill the body.
        let save_button = build_save_button(&sender);
        layout.set_sidebar_header(&save_button);

        let sidebar_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .build();
        sidebar_box.append(&build_generate_group(&sender));
        sidebar_box.append(&build_io_group(&sender));
        layout.set_sidebar(
            &gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .vexpand(true)
                .child(&sidebar_box)
                .build(),
        );

        // Content: the saved playlists (rebuilt on SetPlaylists).
        let list_slot = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .vexpand(true)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .build();
        let notice = MediaNotice::new();
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .build();
        content.append(notice.widget());
        content.append(
            &gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .vexpand(true)
                .child(&list_slot)
                .build(),
        );
        layout.set_content(&content);

        ComponentParts {
            model: Self {
                list_slot,
                layout,
                notice,
                names,
                save_button,
            },
            widgets: root,
        }
    }

    fn shutdown(&mut self, window: &mut Self::Widgets, _output: relm4::Sender<Self::Output>) {
        window.destroy();
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        match message {
            PlaylistLibraryDialogInput::SetPlaylists(entries) => {
                self.names
                    .replace(entries.iter().map(|entry| entry.1.clone()).collect());
                self.rebuild(&entries, &sender, root);
            }
            PlaylistLibraryDialogInput::SetNotice(Some(message)) => {
                self.notice.show(&message);
                big_gtk_kit::split_view::set_show_content(self.layout.root(), true);
            }
            PlaylistLibraryDialogInput::SetNotice(None) => {
                self.notice.widget().set_revealed(false);
            }
        }
    }
}

impl PlaylistLibraryDialog {
    /// Rebuild the saved-playlists section: a titled boxed-list, or empty state.
    fn rebuild(
        &self,
        entries: &[PlaylistEntry],
        sender: &ComponentSender<Self>,
        root: &adw::Window,
    ) {
        let focused = self
            .list_slot
            .first_child()
            .and_downcast::<gtk::ListBox>()
            .and_then(|list| FocusedRow::of(&list));
        clear_box_children(&self.list_slot);

        if entries.is_empty() {
            self.layout.set_content_title(&i18n("Your Playlists"));
            let empty = adw::StatusPage::builder()
                .icon_name("view-list-symbolic")
                .title(i18n("No Saved Playlists"))
                .description(i18n(
                    "Save the current queue, generate one from your stats, or import a file",
                ))
                .vexpand(true)
                .build();
            empty.add_css_class("compact");
            self.list_slot.append(&empty);
            // The page has nothing to press. Folded, the actions show instead,
            // unless a notice above it is still to be read.
            let split = self.layout.root();
            let notice = self.notice.widget();
            if !notice.is_revealed() {
                big_gtk_kit::split_view::set_show_content(split, false);
            }
            let held = gtk::prelude::RootExt::focus(root).is_some_and(|focus| {
                let actions = split.sidebar();
                focus.is_mapped()
                    && (focus.is_ancestor(notice)
                        || actions.is_some_and(|actions| focus.is_ancestor(&actions)))
            });
            if !held {
                self.save_button.grab_focus();
            }
            return;
        }

        big_gtk_kit::split_view::set_show_content(self.layout.root(), true);
        // The page header carries the count; the list itself is untitled.
        self.layout
            .set_content_title(&format!("{} ({})", i18n("Your Playlists"), entries.len()));
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        list.update_property(&[gtk::accessible::Property::Label(&i18n("Saved playlists"))]);
        for entry in entries {
            list.append(&build_playlist_row(entry, &self.names, sender, root));
        }
        self.list_slot.append(&list);
        if let Some(focused) = focused {
            focused.restore(&list);
        }
    }
}

/// "Import & Export" group, shown directly in the dialog (no overflow menu):
/// single-file import, batch folder import, and export-all.
fn build_io_group(sender: &ComponentSender<PlaylistLibraryDialog>) -> adw::PreferencesGroup {
    let group = BigPreferencesGroupSpec::new(i18n("Import / Export")).build();

    for (icon_name, title, output) in [
        (
            "document-import-symbolic",
            i18n("Import File…"),
            PlaylistLibraryDialogOutput::Import,
        ),
        (
            "folder-open-symbolic",
            i18n("Import Folder…"),
            PlaylistLibraryDialogOutput::ImportFolder,
        ),
        (
            "document-save-symbolic",
            i18n("Export All…"),
            PlaylistLibraryDialogOutput::ExportAll,
        ),
    ] {
        group.add(&action_row(icon_name, &title, output, sender));
    }
    group
}

/// Prominent "save current queue" pill.
fn build_save_button(sender: &ComponentSender<PlaylistLibraryDialog>) -> gtk::Button {
    let save_button = build_button(
        &BigButtonContentSpec::new("list-add-symbolic", i18n("Save Queue as Playlist"))
            .css_classes(["suggested-action", "pill"]),
    );
    save_button.set_halign(gtk::Align::Center);
    let out = sender.clone();
    save_button.connect_clicked(move |_| {
        let _ = out.output(PlaylistLibraryDialogOutput::NameQueue);
    });
    save_button
}

/// "Generate" group: smart playlists from listening stats. Row activate loads
/// the set into the queue (save it afterwards with "Save Queue as Playlist").
fn build_generate_group(sender: &ComponentSender<PlaylistLibraryDialog>) -> adw::PreferencesGroup {
    let group = BigPreferencesGroupSpec::new(i18n("Generate"))
        .description(i18n("Build a playlist from your listening stats"))
        .build();

    for (icon_name, title, songs) in [
        (
            "starred-symbolic",
            i18n("Most Played"),
            SmartPlaylist::MostPlayed,
        ),
        (
            "document-open-recent-symbolic",
            i18n("Recently Added"),
            SmartPlaylist::RecentlyAdded,
        ),
        (
            "audio-x-generic-symbolic",
            i18n("Never Played"),
            SmartPlaylist::NeverPlayed,
        ),
    ] {
        let output = PlaylistLibraryDialogOutput::GenerateLoad(songs);
        group.add(&action_row(icon_name, &title, output, sender));
    }
    group
}

/// A row that sends `output` when activated.
fn action_row(
    icon_name: &str,
    title: &str,
    output: PlaylistLibraryDialogOutput,
    sender: &ComponentSender<PlaylistLibraryDialog>,
) -> adw::ActionRow {
    let row = BigNavigationRow::new(
        BigNavigationRowSpec::new(title)
            .prefix_icon_name(icon_name)
            .action_label(title),
    )
    .into_root();
    let out = sender.clone();
    row.connect_activated(move |_| {
        let _ = out.output(output.clone());
    });
    row
}

/// One saved-playlist row: title + stats, activatable to load, with rename /
/// export / delete suffix buttons.
fn build_playlist_row(
    entry: &PlaylistEntry,
    names: &PlaylistNames,
    sender: &ComponentSender<PlaylistLibraryDialog>,
    root: &adw::Window,
) -> adw::ActionRow {
    let (id, name, count, secs) = (entry.0, entry.1.as_str(), entry.2, entry.3);
    let row = BigNavigationRow::new(
        BigNavigationRowSpec::new(name)
            .subtitle(track_count_duration_text(count.unsigned_abs(), secs))
            .action_label(i18n("Load")),
    )
    .into_root();
    row.set_widget_name(&format!("playlist-{id}"));
    {
        let out = sender.clone();
        row.connect_activated(move |_| {
            let _ = out.output(PlaylistLibraryDialogOutput::Load(id));
        });
    }

    let rename_button = suffix_button("document-edit-symbolic", &i18n("Rename Playlist"), name);
    {
        let out = sender.clone();
        let root_weak = root.downgrade();
        let current_name = name.to_string();
        let names = Rc::clone(names);
        rename_button.connect_clicked(move |_| {
            let out = out.clone();
            let mut taken = names.borrow().clone();
            taken.retain(|name| *name != current_name);
            prompt_playlist_name(
                root_weak.upgrade().as_ref().map(AsRef::as_ref),
                &rename_playlist_prompt_spec(&current_name),
                taken,
                move |name| {
                    let _ = out.output(PlaylistLibraryDialogOutput::Rename { id, name });
                },
            );
        });
    }
    row.add_suffix(&rename_button);

    let export_button = suffix_button("document-save-symbolic", &i18n("Export Playlist"), name);
    {
        let out = sender.clone();
        export_button.connect_clicked(move |_| {
            let _ = out.output(PlaylistLibraryDialogOutput::Export(id));
        });
    }
    row.add_suffix(&export_button);

    let delete_button = suffix_button("user-trash-symbolic", &i18n("Delete Playlist"), name);
    delete_button.add_css_class("destructive-action");
    {
        let out = sender.clone();
        let root_weak = root.downgrade();
        let label = name.to_string();
        delete_button.connect_clicked(move |_| {
            confirm_delete(root_weak.upgrade().as_ref(), &label, {
                let out = out.clone();
                move || {
                    let _ = out.output(PlaylistLibraryDialogOutput::Delete(id));
                }
            });
        });
    }
    row.add_suffix(&delete_button);

    row
}

/// Flat, vertically-centered icon button that does `action` to the playlist `name`.
fn suffix_button(icon: &str, action: &str, name: &str) -> gtk::Button {
    let tooltip = format!("{action}: {name}");
    let suffix_button = big_gtk_kit::tooltip::icon_button(icon, &tooltip, &["flat"]);
    suffix_button.set_valign(gtk::Align::Center);
    suffix_button
}

/// Present a destructive confirmation; `on_confirm` fires on accept.
fn confirm_delete(parent: Option<&adw::Window>, name: &str, on_confirm: impl Fn() + 'static) {
    let dialog = big_gtk_kit::dialog::Dialog::builder(parent)
        .title(i18n("Delete Playlist?"))
        .content_width(420)
        .content_height(220)
        .build();
    let page = BigDialogPage::plain();
    page.content().set_spacing(12);
    page.append_description(
        &i18n("This will permanently delete “{name}”.").replace("{name}", name),
    );

    let footer = BigDialogFooter::new(
        &BigDialogFooterSpec::new(i18n("Cancel"), i18n("Delete"))
            .with_accept_css_classes(&["destructive-action"]),
    );
    page.root().add_bottom_bar(footer.root());
    dialog.set_child(Some(page.root()));

    let dialog_weak = dialog.downgrade();
    footer.accept_button().connect_clicked(move |_| {
        on_confirm();
        if let Some(dialog) = dialog_weak.upgrade() {
            dialog.close();
        }
    });

    footer.close_on_cancel(&dialog);
    dialog.present();
}

#[cfg(test)]
mod tests;
