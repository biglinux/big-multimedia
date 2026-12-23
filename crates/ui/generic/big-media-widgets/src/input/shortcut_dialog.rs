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

use super::shortcut_capture::{
    BigShortcutCaptureHandlers, BigShortcutCaptureLabels, show_shortcut_capture_dialog,
};

const DEFAULT_WIDTH: i32 = 520;
const DEFAULT_HEIGHT: i32 = 580;
const DEFAULT_MAXIMUM_SIZE: i32 = 500;
const DEFAULT_MARGIN: i32 = 12;

/// Grouping header for a set of [`BigShortcutEntry`] rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigShortcutCategory {
    /// Id.
    pub id: String,
    /// Title.
    pub title: String,
    /// Description.
    pub description: Option<String>,
}

impl BigShortcutCategory {
    /// Creates a new instance.
    #[must_use]
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            description: None,
        }
    }

    /// Configure the `description` setting and return the updated builder.
    ///
    /// The supplied `description` overrides any previously stored value; chain
    /// further `with_*` / setter calls to compose the full [`BigShortcutCategory`].
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }
}

/// Single entry inside a big shortcut collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigShortcutEntry {
    /// Category id.
    pub category_id: String,
    /// Title.
    pub title: String,
    /// Subtitle.
    pub subtitle: Option<String>,
    /// Action id.
    pub action_id: String,
    /// Default accel.
    pub default_accel: String,
    /// Current label.
    pub current_label: String,
}

impl BigShortcutEntry {
    /// Creates a new instance.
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
            subtitle: None,
            action_id: action_id.into(),
            default_accel: default_accel.into(),
            current_label: current_label.into(),
        }
    }

    /// Configure the `subtitle` setting and return the updated builder.
    ///
    /// The supplied `subtitle` overrides any previously stored value; chain
    /// further `with_*` / setter calls to compose the full [`BigShortcutEntry`].
    #[must_use]
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }
}

/// Display-free specification describing big shortcut dialog behavior.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigShortcutDialogSpec {
    /// Title.
    pub title: String,
    /// Default width.
    pub default_width: i32,
    /// Default height.
    pub default_height: i32,
    /// Maximum size.
    pub maximum_size: i32,
    /// Margin.
    pub margin: i32,
}

impl BigShortcutDialogSpec {
    /// Creates a new instance.
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            default_width: DEFAULT_WIDTH,
            default_height: DEFAULT_HEIGHT,
            maximum_size: DEFAULT_MAXIMUM_SIZE,
            margin: DEFAULT_MARGIN,
        }
    }
}

/// Handle returned for every realized shortcut row so the host can
/// connect signals and update labels.
#[derive(Debug, Clone)]
pub struct BigShortcutRowHandle {
    /// Action id.
    pub action_id: String,
    /// Default accel.
    pub default_accel: String,
    /// Title.
    pub title: String,
    row: adw::ActionRow,
    key_label: gtk::Label,
}

impl BigShortcutRowHandle {
    /// Return a reference to the `row` exposed by this [`BigShortcutRowHandle`].
    ///
    /// Useful when callers need to bind signals, query state, or compose the
    /// widget into a larger surface without taking ownership.
    #[must_use]
    pub fn row(&self) -> &adw::ActionRow {
        &self.row
    }

    /// Return a reference to the `key label` exposed by this [`BigShortcutRowHandle`].
    ///
    /// Useful when callers need to bind signals, query state, or compose the
    /// widget into a larger surface without taking ownership.
    #[must_use]
    pub fn key_label(&self) -> &gtk::Label {
        &self.key_label
    }
}

/// Modeless preferences-style window listing every shortcut grouped
/// by category, with per-row reset and capture affordances.
#[derive(Debug, Clone)]
pub struct BigShortcutDialog {
    // this handle is the window's owner
    // (builds, presents, exposes it via `window()`); no signal handler captures
    // it, so there is no window ⇄ handler cycle. Consumers capture weakly.
    window: adw::Window,
    rows: Vec<BigShortcutRowHandle>,
}

impl BigShortcutDialog {
    /// Creates a new instance.
    #[must_use]
    pub fn new(
        spec: BigShortcutDialogSpec,
        categories: &[BigShortcutCategory],
        entries: &[BigShortcutEntry],
    ) -> Self {
        let window = secondary_window(|builder| {
            builder
                .title(&spec.title)
                .modal(false)
                .default_width(spec.default_width)
                .default_height(spec.default_height)
        });

        let toolbar_view = adw::ToolbarView::new();
        toolbar_view.add_top_bar(&big_relm4_components::layout::window_handle::header_bar(
            adw::HeaderBar::builder(),
        ));

        let scroll = gtk::ScrolledWindow::builder().vexpand(true).build();
        let clamp = adw::Clamp::builder()
            .maximum_size(spec.maximum_size)
            .margin_start(spec.margin)
            .margin_end(spec.margin)
            .margin_top(spec.margin)
            .margin_bottom(spec.margin)
            .build();
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .build();

        let mut rows = Vec::new();
        for category in categories {
            let group = preference_group(category);
            for entry in entries_for_category(entries, &category.id) {
                let (row, key_label) = shortcut_row(entry);
                rows.push(BigShortcutRowHandle {
                    action_id: entry.action_id.clone(),
                    default_accel: entry.default_accel.clone(),
                    title: entry.title.clone(),
                    row: row.clone(),
                    key_label,
                });
                group.add(&row);
            }
            content.append(&group);
        }

        clamp.set_child(Some(&content));
        scroll.set_child(Some(&clamp));
        toolbar_view.set_content(Some(&scroll));
        window.set_content(Some(&toolbar_view));

        Self { window, rows }
    }

    /// Return a reference to the `window` exposed by this [`BigShortcutDialog`].
    ///
    /// Useful when callers need to bind signals, query state, or compose the
    /// widget into a larger surface without taking ownership.
    #[must_use]
    pub fn window(&self) -> &adw::Window {
        &self.window
    }

    /// Return a reference to the `rows` exposed by this [`BigShortcutDialog`].
    ///
    /// Useful when callers need to bind signals, query state, or compose the
    /// widget into a larger surface without taking ownership.
    #[must_use]
    pub fn rows(&self) -> &[BigShortcutRowHandle] {
        &self.rows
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
    let shortcuts: Rc<[ListedShortcut]> = dialog
        .rows()
        .iter()
        .map(|row| ListedShortcut {
            action_id: row.action_id.clone(),
            title: row.title.clone(),
            default_accel: row.default_accel.clone(),
        })
        .collect();

    for shortcut_row in dialog.rows() {
        let display_name = shortcut_row.title.clone();
        let action_id = shortcut_row.action_id.clone();
        let default_accel = shortcut_row.default_accel.clone();
        let overrides = overrides.clone();
        let key_label = shortcut_row.key_label().clone();
        let labels = labels.clone();
        let key_to_binding = key_to_binding.clone();
        let format_binding = format_binding.clone();
        let on_serialized_changed = on_serialized_changed.clone();
        let parent_weak = parent_weak.clone();
        let shortcuts = shortcuts.clone();

        shortcut_row.row().connect_activated(move |_| {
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

/// What the search for a taken key needs of each row; the rows themselves
/// would hold the closures that keep this list.
struct ListedShortcut {
    action_id: String,
    title: String,
    default_accel: String,
}

/// The title of the shortcut other than `action_id` that pressing `binding`
/// reaches, read as the players read a press.
fn shortcut_using(
    shortcuts: &[ListedShortcut],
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

/// Collect the `entries for category` entries derived from the supplied inputs.
#[must_use]
pub fn entries_for_category<'a>(
    entries: &'a [BigShortcutEntry],
    category_id: &str,
) -> Vec<&'a BigShortcutEntry> {
    entries
        .iter()
        .filter(|entry| entry.category_id == category_id)
        .collect()
}

fn preference_group(category: &BigShortcutCategory) -> adw::PreferencesGroup {
    let mut builder = adw::PreferencesGroup::builder().title(&category.title);
    if let Some(description) = &category.description {
        builder = builder.description(description);
    }
    builder.build()
}

fn shortcut_row(entry: &BigShortcutEntry) -> (adw::ActionRow, gtk::Label) {
    let mut row_builder = adw::ActionRow::builder()
        .title(&entry.title)
        .activatable(true);
    if let Some(subtitle) = &entry.subtitle {
        row_builder = row_builder.subtitle(subtitle);
    }
    let row = row_builder.build();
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
    fn entries_for_category_preserves_order() {
        let entries = vec![
            BigShortcutEntry::new("Playback", "Play", "play", "Space", "Space"),
            BigShortcutEntry::new("Audio", "Mute", "mute", "M", "M"),
            BigShortcutEntry::new("Playback", "Next", "next", "N", "N"),
        ];

        let titles = entries_for_category(&entries, "Playback")
            .into_iter()
            .map(|entry| entry.title.as_str())
            .collect::<Vec<_>>();

        assert_eq!(titles, vec!["Play", "Next"]);
    }

    #[test]
    fn category_description_builder_sets_optional_text() {
        let category = BigShortcutCategory::new("Video", "Video").description("Fullscreen");

        assert_eq!(category.description.as_deref(), Some("Fullscreen"));
    }

    #[test]
    fn entry_subtitle_builder_sets_optional_text() {
        let entry = BigShortcutEntry::new("App", "Quit", "quit", "<Ctrl>q", "Ctrl+Q")
            .subtitle("Close the app");

        assert_eq!(entry.subtitle.as_deref(), Some("Close the app"));
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn taken_keys_name_their_shortcut() {
        gtk::init().expect("isolated GTK session");
        let listed = |action_id: &str, title: &str, default_accel: &str| ListedShortcut {
            action_id: action_id.to_string(),
            title: title.to_string(),
            default_accel: default_accel.to_string(),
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
            BigShortcutDialogSpec::new("Keyboard Shortcuts"),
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

        ActionRowExt::activate(dialog.rows()[0].row());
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
}
