//! Binds shortcut capture labels to app i18n.

use crate::i18n::i18n;

fn shortcut_capture_labels()
-> big_relm4_components::input::shortcut_capture::BigShortcutCaptureLabels {
    big_relm4_components::input::shortcut_capture::BigShortcutCaptureLabels::new(
        i18n("Set Shortcut"),
        i18n("Press the desired key combination…"),
        i18n("Waiting…"),
        i18n("Reset to Default"),
    )
}

/// A player's Keyboard Shortcuts dialog over `parent`: `shortcuts` under
/// `categories` (msgids, each with the line `describe` gives it), with the
/// person's rebinds saved to `CUSTOM_KEYBINDINGS`.
pub fn present_shortcuts_dialog(
    parent: &impl gtk::prelude::IsA<gtk::Window>,
    settings: &crate::settings::Settings,
    shortcuts: &[big_app_kit::keybindings::ShortcutDef],
    categories: &[&str],
    describe: fn(&str) -> String,
) {
    use big_app_kit::keybindings::{display_accel, key_to_accel_string, resolve_accels};
    use big_relm4_components::input::shortcut_dialog::{
        BigShortcutCategory, BigShortcutDialog, BigShortcutDialogSpec,
        connect_shortcut_dialog_rebinds,
    };
    use gtk::prelude::GtkWindowExt;

    use crate::settings::keys;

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
        },
    );

    dialog.window().present();
}

/// Each shortcut's row: its translated name and the key it is bound to now.
fn shortcut_entries(
    resolved: &[(&big_app_kit::keybindings::ShortcutDef, String)],
) -> Vec<big_relm4_components::input::shortcut_dialog::BigShortcutEntry> {
    resolved
        .iter()
        .map(|(shortcut, accel)| {
            big_relm4_components::input::shortcut_dialog::BigShortcutEntry::new(
                shortcut.category,
                i18n(shortcut.display_name),
                shortcut.action,
                shortcut.default_accel,
                big_app_kit::keybindings::display_accel(accel),
            )
        })
        .collect()
}
