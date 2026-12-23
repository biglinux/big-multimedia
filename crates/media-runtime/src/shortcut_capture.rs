//! Binds shortcut capture labels to app i18n.

use crate::i18n::i18n;

/// Tells the Keyboard Shortcuts window from a player's other windows.
const SHORTCUTS_WINDOW_NAME: &str = "keyboard-shortcuts";

fn shortcut_capture_labels() -> big_media_widgets::input::shortcut_capture::BigShortcutCaptureLabels
{
    big_media_widgets::input::shortcut_capture::BigShortcutCaptureLabels::new(
        i18n("Set Shortcut"),
        i18n("Press the desired key combination…"),
        i18n("Waiting…"),
        i18n("Reset to Default"),
        i18n("“{owner}” already uses this shortcut."),
    )
}

/// A player's Keyboard Shortcuts dialog over `parent`: `shortcuts` under
/// `categories` (msgids, each with the line `describe` gives it), with the
/// person's rebinds saved to `CUSTOM_KEYBINDINGS` and `rebound` called after
/// each. One already open over `parent` comes forward instead: each keeps its
/// own copy of the rebinds and saves all of them.
pub fn present_shortcuts_dialog(
    parent: &impl gtk::prelude::IsA<gtk::Window>,
    settings: &crate::settings::Settings,
    shortcuts: &[big_media_app::keybindings::ShortcutDef],
    categories: &[&str],
    describe: fn(&str) -> String,
    rebound: impl Fn() + Clone + 'static,
) {
    use big_media_app::keybindings::{display_accel, key_to_accel_string, resolve_accels};
    use big_media_widgets::input::shortcut_dialog::{
        BigShortcutCategory, BigShortcutDialog, BigShortcutDialogSpec,
        connect_shortcut_dialog_rebinds,
    };
    use gtk::prelude::{Cast, GtkWindowExt, WidgetExt};

    use crate::settings::keys;

    let open = gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|toplevel| toplevel.downcast::<gtk::Window>().ok())
        .find(|window| {
            window.widget_name() == SHORTCUTS_WINDOW_NAME
                && window.transient_for().as_ref() == Some(parent.upcast_ref())
        });
    if let Some(window) = open {
        window.present();
        return;
    }

    let custom = settings.get_string(keys::CUSTOM_KEYBINDINGS);
    let resolved = resolve_accels(shortcuts, &custom);
    let categories: Vec<BigShortcutCategory> = categories
        .iter()
        .map(|category| {
            BigShortcutCategory::new(*category, i18n(category)).description(describe(category))
        })
        .collect();
    let entries = shortcut_entries(&resolved);
    #[expect(
        clippy::disallowed_methods,
        reason = "the owner of the shortcuts dialog"
    )]
    let dialog = BigShortcutDialog::new(
        BigShortcutDialogSpec::new(i18n("Keyboard Shortcuts")),
        &categories,
        &entries,
    );
    dialog.window().set_widget_name(SHORTCUTS_WINDOW_NAME);
    dialog.window().set_transient_for(Some(parent));

    let settings = settings.clone();
    #[expect(
        clippy::disallowed_methods,
        reason = "the owner of the shortcuts dialog"
    )]
    connect_shortcut_dialog_rebinds(
        &dialog,
        &custom,
        shortcut_capture_labels(),
        key_to_accel_string,
        display_accel,
        move |serialized| {
            let _ = settings.put_string(keys::CUSTOM_KEYBINDINGS, &serialized);
            rebound();
        },
    );

    dialog.window().present();
}

/// Each shortcut's row: its translated name and the key it is bound to now.
fn shortcut_entries(
    resolved: &[(&big_media_app::keybindings::ShortcutDef, String)],
) -> Vec<big_media_widgets::input::shortcut_dialog::BigShortcutEntry> {
    resolved
        .iter()
        .map(|(shortcut, accel)| {
            big_media_widgets::input::shortcut_dialog::BigShortcutEntry::new(
                shortcut.category,
                i18n(shortcut.display_name),
                shortcut.action,
                shortcut.default_accel,
                big_media_app::keybindings::display_accel(accel),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::prelude::*;

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn shortcuts_window_opens_once() {
        gtk::init().expect("isolated GTK session");
        adw::init().expect("libadwaita");
        let parent = gtk::Window::new();
        parent.present();
        let settings = crate::settings::Settings::memory_only();
        let shortcuts = &[crate::playback_shortcuts::PLAY_PAUSE];
        let present = || {
            present_shortcuts_dialog(
                &parent,
                &settings,
                shortcuts,
                &["Playback"],
                |_| String::new(),
                || {},
            );
        };
        let open = || -> Vec<gtk::Window> {
            gtk::Window::list_toplevels()
                .into_iter()
                .filter_map(|toplevel| toplevel.downcast::<gtk::Window>().ok())
                .filter(|window| window.transient_for().as_ref() == Some(&parent))
                .collect()
        };

        present();
        present();
        let windows = open();
        assert_eq!(windows.len(), 1);

        windows[0].close();
        assert!(open().is_empty());
        present();
        assert_eq!(open().len(), 1, "a closed window opens again");
        parent.destroy();
    }
}
