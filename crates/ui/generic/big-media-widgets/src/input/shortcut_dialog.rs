// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Keyboard shortcut editor dialog shell.

use adw::prelude::*;
use big_media_app::keybindings::{
    lookup_shortcut, parse_custom, serialize_custom, set_custom_override,
};
use big_media_app_core::keybindings::canonical_accel;
use relm4::gtk;
use relm4::gtk::{gdk, glib};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

use crate::layout::secondary_window::secondary_window;
use crate::list::row_core::plain;

use super::shortcut_capture::{
    BigShortcutCaptureHandlers, BigShortcutCaptureLabels, show_shortcut_capture_dialog,
};

/// Grouping header for a set of [`BigShortcutEntry`] rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigShortcutCategory {
    /// What each entry's `category_id` names.
    pub id: String,
    /// Title of the group.
    pub title: String,
    /// Line under the title.
    pub description: Option<String>,
}

impl BigShortcutCategory {
    /// A group without a description.
    #[must_use]
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            description: None,
        }
    }

    /// Add a line under the title.
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }
}

/// One shortcut of the dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigShortcutEntry {
    /// The group it is listed in.
    pub category_id: String,
    /// Name of the action, shown as plain text.
    pub title: String,
    /// The action a rebind is saved under.
    pub action_id: String,
    /// The keys Reset to Default gives back.
    pub default_accel: String,
    /// The keys it has now, as shown.
    pub current_label: String,
}

impl BigShortcutEntry {
    /// The entry of the action `action_id`.
    #[must_use]
    pub fn new(
        category_id: impl Into<String>,
        title: impl Into<String>,
        action_id: impl Into<String>,
        default_accel: impl Into<String>,
        current_label: impl Into<String>,
    ) -> Self {
        Self {
            category_id: category_id.into(),
            title: title.into(),
            action_id: action_id.into(),
            default_accel: default_accel.into(),
            current_label: current_label.into(),
        }
    }
}

/// A built row and the entry it shows.
#[derive(Debug, Clone)]
struct ShortcutRow {
    entry: BigShortcutEntry,
    row: adw::ActionRow,
    key_label: gtk::Label,
}

/// Modeless window listing every shortcut by category; activating a row opens
/// the prompt that changes it.
#[derive(Debug, Clone)]
pub struct BigShortcutDialog {
    window: adw::Window,
    rows: Vec<ShortcutRow>,
}

impl BigShortcutDialog {
    /// Build the window named `title`, with a group for each of `categories`.
    #[must_use]
    pub fn new(
        title: &str,
        categories: &[BigShortcutCategory],
        entries: &[BigShortcutEntry],
    ) -> Self {
        let window = secondary_window(|builder| {
            builder
                .title(title)
                .modal(false)
                .default_width(520)
                .default_height(580)
        });

        let toolbar_view = adw::ToolbarView::new();
        toolbar_view.add_top_bar(&big_relm4_components::layout::window_handle::header_bar(
            adw::HeaderBar::builder(),
        ));

        let scroll = gtk::ScrolledWindow::builder().vexpand(true).build();
        let clamp = adw::Clamp::builder()
            .maximum_size(500)
            .margin_start(12)
            .margin_end(12)
            .margin_top(12)
            .margin_bottom(12)
            .build();
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .build();

        let mut rows = Vec::new();
        for category in categories {
            let group = preference_group(category);
            let listed = entries
                .iter()
                .filter(|entry| entry.category_id == category.id);
            for entry in listed {
                let (row, key_label) = shortcut_row(entry);
                group.add(&row);
                rows.push(ShortcutRow {
                    entry: entry.clone(),
                    row,
                    key_label,
                });
            }
            content.append(&group);
        }

        clamp.set_child(Some(&content));
        scroll.set_child(Some(&clamp));
        toolbar_view.set_content(Some(&scroll));
        window.set_content(Some(&toolbar_view));

        Self { window, rows }
    }

    /// The window, to name, place and present.
    #[must_use]
    pub fn window(&self) -> &adw::Window {
        &self.window
    }
}

/// Wire every shortcut row to the shared shortcut-capture dialog.
///
/// `big-media-app` owns the pure accelerator serialization contract, while this
/// component owns the rendered row activation and capture dialog lifecycle.
/// After each reset or rebind, `on_serialized_changed` receives the full
/// serialized custom-override string so apps can persist it in their settings.
/// Keys that already reach another row's action are refused, naming it.
/// The capture prompt is modal over the shortcuts window, so one opens at a time.
pub fn connect_shortcut_dialog_rebinds<FK, FF, FS>(
    dialog: &BigShortcutDialog,
    custom_value: &str,
    labels: BigShortcutCaptureLabels,
    key_to_binding: FK,
    format_binding: FF,
    on_serialized_changed: FS,
) where
    FK: Fn(gdk::Key, gdk::ModifierType) -> String + Clone + 'static,
    FF: Fn(&str) -> String + Clone + 'static,
    FS: Fn(String) + Clone + 'static,
{
    let overrides = Rc::new(RefCell::new(parse_custom(custom_value)));
    let parent_weak = dialog.window().downgrade();
    // The entries alone: the rows would hold the closures that keep this list.
    let shortcuts: Rc<[BigShortcutEntry]> =
        dialog.rows.iter().map(|row| row.entry.clone()).collect();

    for shortcut_row in &dialog.rows {
        let display_name = shortcut_row.entry.title.clone();
        let action_id = shortcut_row.entry.action_id.clone();
        let default_accel = shortcut_row.entry.default_accel.clone();
        let overrides = overrides.clone();
        let key_label = shortcut_row.key_label.clone();
        let labels = labels.clone();
        let key_to_binding = key_to_binding.clone();
        let format_binding = format_binding.clone();
        let on_serialized_changed = on_serialized_changed.clone();
        let parent_weak = parent_weak.clone();
        let shortcuts = shortcuts.clone();

        shortcut_row.row.connect_activated(move |_| {
            let Some(parent) = parent_weak.upgrade() else {
                return;
            };

            let validate_binding = Rc::new(glib::clone!(
                #[strong]
                shortcuts,
                #[strong]
                overrides,
                #[strong]
                action_id,
                #[strong(rename_to = conflict)]
                labels.conflict,
                move |binding: &str| {
                    shortcut_using(&shortcuts, &overrides.borrow(), &action_id, binding)
                        .map(|owner| conflict.replace("{owner}", &owner))
                }
            ));
            let on_apply = glib::clone!(
                #[strong]
                overrides,
                #[strong]
                action_id,
                #[strong]
                default_accel,
                #[strong]
                key_label,
                #[strong]
                format_binding,
                #[strong]
                on_serialized_changed,
                move |new_accel: String| {
                    key_label.set_label(&format_binding(&new_accel));
                    let mut overrides = overrides.borrow_mut();
                    set_custom_override(
                        &mut overrides,
                        action_id.clone(),
                        new_accel,
                        &default_accel,
                    );
                    on_serialized_changed(serialize_custom(&overrides));
                }
            );

            show_shortcut_capture_dialog(
                &parent,
                &display_name,
                labels.clone(),
                BigShortcutCaptureHandlers {
                    key_to_binding: key_to_binding.clone(),
                    format_binding: format_binding.clone(),
                    default_binding: default_accel.clone(),
                    validate_binding,
                    on_apply,
                },
            );
        });
    }
}

/// The title of the shortcut other than `action_id` that pressing `binding`
/// reaches, read as the players read a press.
fn shortcut_using(
    shortcuts: &[BigShortcutEntry],
    overrides: &[(String, String)],
    action_id: &str,
    binding: &str,
) -> Option<String> {
    let (key, modifiers) = gtk::accelerator_parse(binding)?;
    let others: HashMap<String, String> = shortcuts
        .iter()
        .filter(|shortcut| shortcut.action_id != action_id)
        .map(|shortcut| {
            let accel = overrides
                .iter()
                .find(|(action, _)| *action == shortcut.action_id)
                .map_or(&shortcut.default_accel, |(_, accel)| accel);
            (canonical_accel(accel), shortcut.title.clone())
        })
        .collect();
    lookup_shortcut(&others, key, modifiers).map(str::to_owned)
}

fn preference_group(category: &BigShortcutCategory) -> adw::PreferencesGroup {
    let mut builder = adw::PreferencesGroup::builder().title(&category.title);
    if let Some(description) = &category.description {
        builder = builder.description(description);
    }
    builder.build()
}

fn shortcut_row(entry: &BigShortcutEntry) -> (adw::ActionRow, gtk::Label) {
    let row = adw::ActionRow::builder()
        .title(plain(&entry.title))
        .activatable(true)
        .build();
    big_gtk_kit::list::offer_activation(&row);

    let key_label = gtk::Label::builder().label(&entry.current_label).build();
    key_label.add_css_class("dim-label");
    key_label.add_css_class("monospace");
    row.add_suffix(&key_label);
    // A screen reader reads the row, not the labels inside it.
    row.update_property(&[gtk::accessible::Property::Description(&entry.current_label)]);
    let described = row.downgrade();
    key_label.connect_label_notify(move |keys| {
        if let Some(row) = described.upgrade() {
            row.update_property(&[gtk::accessible::Property::Description(&keys.label())]);
        }
    });

    let edit_icon = gtk::Image::from_icon_name("document-edit-symbolic");
    edit_icon.add_css_class("dim-label");
    row.add_suffix(&edit_icon);

    (row, key_label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn taken_keys_name_their_shortcut() {
        gtk::init().expect("isolated GTK session");
        let listed = |action_id: &str, title: &str, default_accel: &str| {
            BigShortcutEntry::new("Playback", title, action_id, default_accel, default_accel)
        };
        let shortcuts = [
            listed("next-track", "Next Track", "<Ctrl>Right"),
            listed("show-equalizer", "Equalizer", "<Ctrl>e"),
            listed("redo", "Redo", "<Ctrl><Shift>z"),
            listed("playlist-next", "Next in Playlist", "greater"),
        ];
        let custom = parse_custom("redo=<Primary>y");
        for (binding, owner) in [
            ("<Ctrl>e", Some("Equalizer")),
            // Caps Lock gives the capital letter; the players read both.
            ("<Ctrl>E", Some("Equalizer")),
            ("<Ctrl>y", Some("Redo")),
            ("<Shift>greater", Some("Next in Playlist")),
            ("<Ctrl><Shift>z", None),
            ("<Ctrl>Right", None),
            ("F8", None),
        ] {
            assert_eq!(
                shortcut_using(&shortcuts, &custom, "next-track", binding).as_deref(),
                owner,
                "{binding}"
            );
        }
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    #[expect(
        clippy::disallowed_methods,
        reason = "tests the dialog the owner builds"
    )]
    fn capture_prompt_modal_over_shortcuts() {
        gtk::init().expect("isolated GTK session");
        adw::init().expect("libadwaita");
        let main_window = adw::Window::new();
        let dialog = BigShortcutDialog::new(
            "Keyboard Shortcuts",
            &[BigShortcutCategory::new("Playback", "Playback")],
            &[BigShortcutEntry::new(
                "Playback", "Play", "play", "space", "Space",
            )],
        );
        dialog.window().set_transient_for(Some(&main_window));
        connect_shortcut_dialog_rebinds(
            &dialog,
            "",
            BigShortcutCaptureLabels::new(
                "Set Shortcut",
                "Press keys",
                "Waiting",
                "Reset",
                "{owner}",
            ),
            |_, _| String::new(),
            str::to_owned,
            |_| {},
        );
        main_window.present();
        dialog.window().present();

        ActionRowExt::activate(&dialog.rows[0].row);
        let shortcuts_window = dialog.window().upcast_ref::<gtk::Window>();
        let prompts: Vec<gtk::Window> = gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Window>().ok())
            .filter(|window| window.title().as_deref() == Some("Set Shortcut"))
            .collect();

        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0].transient_for().as_ref(), Some(shortcuts_window));
        assert!(prompts[0].is_modal());
        for window in prompts {
            window.destroy();
        }
        dialog.window().destroy();
        main_window.destroy();
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn row_shows_markup_characters() {
        gtk::init().expect("isolated GTK session");
        adw::init().expect("libadwaita");
        let entry = BigShortcutEntry::new("Playback", "Cut & <Paste>", "cut", "x", "X");
        let (row, _) = shortcut_row(&entry);
        let shown = big_gtk_kit::widget_tree::subtree(&row)
            .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
            .any(|label| label.text() == "Cut & <Paste>");
        assert!(shown);
    }
}
