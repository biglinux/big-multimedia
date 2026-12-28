// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Shortcut specs, the person's overrides of them, and the accelerator text of
//! a key press and of a label.

use std::collections::HashMap;

use gtk::gdk;
use gtk::prelude::IsA;

/// Compile-time description of one keyboard shortcut the app declares.
///
/// Apps assemble a `&'static [ShortcutDef]` and feed it through
/// [`resolve_accels`] to combine defaults with any user overrides.
pub struct ShortcutDef {
    /// Scoped action name (`"win.play-pause"`).
    pub action: &'static str,
    /// Localized title for the shortcut dialog row.
    pub display_name: &'static str,
    /// Grouping label shown above the row in the shortcut dialog.
    pub category: &'static str,
    /// Canonical GTK accelerator (`"<Ctrl>m"`, `"space"`) used when
    /// the user has not customized it.
    pub default_accel: &'static str,
    /// `true` when the binding is a bare key (no modifiers) and must
    /// be suppressed while a text entry has focus.
    pub single_key: bool,
}

/// Pair each [`ShortcutDef`] with its effective accelerator string.
///
/// Parses `custom` via [`parse_custom`] and overlays the overrides on top
/// of each shortcut's `default_accel`. Returned vector preserves the input
/// order so it can drive a settings UI directly.
#[must_use]
pub fn resolve_accels<'a>(
    shortcuts: &'a [ShortcutDef],
    custom: &str,
) -> Vec<(&'a ShortcutDef, String)> {
    let overrides: HashMap<String, String> = parse_custom(custom).into_iter().collect();
    shortcuts
        .iter()
        .map(|shortcut| {
            let accel = overrides
                .get(shortcut.action)
                .cloned()
                .unwrap_or_else(|| shortcut.default_accel.to_string());
            (shortcut, accel)
        })
        .collect()
}

/// Build an accel-string -> action-id map for the active shortcut set.
///
/// When `only_single_key` is true, only shortcuts marked `single_key` are
/// included (used for typing-mode bindings that should not fire while a
/// text entry has focus).
#[must_use]
pub fn build_accel_map(
    shortcuts: &[ShortcutDef],
    custom: &str,
    only_single_key: bool,
) -> HashMap<String, String> {
    resolve_accels(shortcuts, custom)
        .into_iter()
        .filter(|(shortcut, _)| !only_single_key || shortcut.single_key)
        .map(|(shortcut, accel)| (canonical_accel(&accel), shortcut.action.to_string()))
        .collect()
}

/// The modifiers a shortcut lookup tells apart.
#[derive(Clone, Copy, Debug, Default)]
pub struct AccelModifiers {
    /// Control, written `<Ctrl>`.
    pub ctrl: bool,
    /// Shift, written `<Shift>`.
    pub shift: bool,
    /// Alt, written `<Alt>`.
    pub alt: bool,
}

/// The accelerator text for `key` held with `modifiers`, in the one order every
/// lookup uses: `<Ctrl>`, `<Shift>`, `<Alt>`, then the key name.
#[must_use]
pub fn accel_text(modifiers: AccelModifiers, key: &str) -> String {
    let mut text = String::new();
    if modifiers.ctrl {
        text.push_str("<Ctrl>");
    }
    if modifiers.shift {
        text.push_str("<Shift>");
    }
    if modifiers.alt {
        text.push_str("<Alt>");
    }
    text.push_str(key);
    text
}

/// `accel` in [`accel_text`]'s order. `<Control>` and `<Primary>` read as
/// `<Ctrl>` and `<Mod1>` as `<Alt>`, in any case; other modifiers follow these.
/// A letter without Shift is in lower case, as a key press gives it.
#[must_use]
pub fn canonical_accel(accel: &str) -> String {
    let mut modifiers = AccelModifiers::default();
    let mut key = String::new();
    let mut rest = accel;
    while let Some(after) = rest.strip_prefix('<')
        && let Some((name, tail)) = after.split_once('>')
    {
        match name.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "primary" => modifiers.ctrl = true,
            "shift" => modifiers.shift = true,
            "alt" | "mod1" => modifiers.alt = true,
            _ => key.push_str(&rest[..name.len() + 2]),
        }
        rest = tail;
    }
    // A letter saved with Caps Lock on is the same key.
    if !modifiers.shift && rest.len() == 1 {
        key.push_str(&rest.to_ascii_lowercase());
    } else {
        key.push_str(rest);
    }
    accel_text(modifiers, &key)
}

/// Decode the serialized custom-overrides string into `(action, accel)` pairs.
///
/// Expected format is `action=accel;action=accel`, each accel a GTK
/// accelerator such as `<Ctrl>m`.
#[must_use]
pub fn parse_custom(value: &str) -> Vec<(String, String)> {
    let mut result = Vec::new();
    for entry in value.split(';') {
        let entry = entry.trim();
        if let Some((action, accel)) = entry.split_once('=') {
            let action = action.trim().to_string();
            let accel = accel.trim().to_string();
            if !action.is_empty() && !accel.is_empty() {
                result.push((action, accel));
            }
        }
    }
    result
}

/// Encode `(action, accel)` overrides as the on-disk `action=accel;...` form.
///
/// Inverse of [`parse_custom`]; safe to feed back through it.
#[must_use]
pub fn serialize_custom(overrides: &[(String, String)]) -> String {
    overrides
        .iter()
        .map(|(action, key)| format!("{action}={key}"))
        .collect::<Vec<_>>()
        .join(";")
}

/// Drop any override for `action_id` from the in-memory list.
///
/// No-op when the action is not currently customized. Paired with
/// [`set_custom_override`] to implement the "reset to default" path.
pub fn remove_custom_override(overrides: &mut Vec<(String, String)>, action_id: &str) {
    overrides.retain(|(action, _)| action != action_id);
}

/// Update the custom override field in place.
pub fn set_custom_override(
    overrides: &mut Vec<(String, String)>,
    action_id: impl Into<String>,
    accel: impl Into<String>,
    default_accel: &str,
) {
    let action_id = action_id.into();
    let accel = accel.into();
    remove_custom_override(overrides, &action_id);
    if accel != default_accel {
        overrides.push((action_id, accel));
    }
}

/// Format a `(keyval, modifiers)` pair as the GTK accelerator string, in
/// [`accel_text`]'s modifier order, a letter without Shift in lower case
/// whatever Caps Lock says. Use the result with [`gtk::accelerator_parse`] or
/// shortcut controllers.
#[must_use]
pub fn key_to_accel_string(keyval: gdk::Key, state: gdk::ModifierType) -> String {
    let modifiers = AccelModifiers {
        ctrl: state.contains(gdk::ModifierType::CONTROL_MASK),
        shift: state.contains(gdk::ModifierType::SHIFT_MASK),
        alt: state.contains(gdk::ModifierType::ALT_MASK),
    };
    let keyval = if modifiers.shift {
        keyval
    } else {
        keyval.to_lower()
    };
    accel_text(modifiers, &key_name_for_accel_string(keyval))
}

/// Find the action bound to a key press in an accel → action `map`.
///
/// The press is tried as typed, then lower-cased (Caps Lock gives `F` for
/// `f`, Shift+E gives `<Shift>E` for `<Shift>e`), then without a Shift the
/// symbol already carries (`>` arrives as Shift+`greater` but is bound as
/// `greater`). Modifiers other than Ctrl, Shift and Alt are ignored.
#[must_use]
pub fn lookup_shortcut<S: std::hash::BuildHasher>(
    map: &HashMap<String, String, S>,
    keyval: gdk::Key,
    state: gdk::ModifierType,
) -> Option<&str> {
    use gdk::ModifierType;
    let state =
        state & (ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK | ModifierType::ALT_MASK);
    let mut candidates = vec![
        key_to_accel_string(keyval, state),
        key_to_accel_string(keyval.to_lower(), state),
    ];
    if state.contains(ModifierType::SHIFT_MASK) {
        candidates.push(key_to_accel_string(
            keyval,
            state - ModifierType::SHIFT_MASK,
        ));
    }
    candidates
        .iter()
        .find_map(|accel| map.get(accel.as_str()))
        .map(String::as_str)
}

/// Whether the focus of the window holding `widget` is a text editor, where
/// bare-key shortcuts must yield so typing works. An editable label being
/// edited has its text widget focused instead; resting, it takes no typing.
#[must_use]
pub fn focus_accepts_text(widget: &gtk::Widget) -> bool {
    use gtk::prelude::*;
    let Some(focus) = widget
        .root()
        .and_downcast::<gtk::Window>()
        .and_then(|window| gtk::prelude::GtkWindowExt::focus(&window))
    else {
        return false;
    };
    (focus.dynamic_cast_ref::<gtk::Editable>().is_some() && !focus.is::<gtk::EditableLabel>())
        || focus.is::<gtk::TextView>()
        || focus.ancestor(gtk::TextView::static_type()).is_some()
}

/// Keep `controller` on the window that hosts `content` while `content` is
/// realized, and take it off on unrealize, so a window that outlives the
/// content (a host remounting it) keeps no handler that owns its state.
///
/// Controllers on the content see a key only when the focus is inside it.
/// With no focus widget (a click on a surface that takes no focus, or the
/// focused button hidden away) the key reaches the window alone, so a
/// capture-phase controller attached here is what still hears it.
pub fn attach_to_window(content: &impl IsA<gtk::Widget>, controller: gtk::EventControllerKey) {
    use gtk::prelude::*;
    let attached: std::rc::Rc<std::cell::RefCell<Option<gtk::glib::WeakRef<gtk::Window>>>> =
        std::rc::Rc::default();
    content.as_ref().connect_realize({
        let attached = attached.clone();
        let controller = controller.clone();
        move |content| {
            let Some(window) = content.root().and_downcast::<gtk::Window>() else {
                return;
            };
            if controller.widget().is_none() {
                window.add_controller(controller.clone());
                attached.replace(Some(window.downgrade()));
            }
        }
    });
    content.as_ref().connect_unrealize(move |_| {
        if let Some(window) = attached.take().and_then(|window| window.upgrade()) {
            window.remove_controller(&controller);
        }
    });
}

fn key_name_for_accel_string(keyval: gdk::Key) -> String {
    #[cfg(miri)]
    {
        use gtk::glib::translate::IntoGlib;

        miri_key_name_from_raw_keyval(keyval.into_glib(), gdk::Key::space.into_glib())
    }

    #[cfg(not(miri))]
    {
        keyval
            .name()
            .map_or_else(String::new, |name| name.to_string())
    }
}

#[cfg(any(test, miri))]
fn miri_key_name_from_raw_keyval(raw_keyval: u32, space_keyval: u32) -> String {
    if raw_keyval == space_keyval {
        return "space".to_string();
    }
    if (0x21..=0x7e).contains(&raw_keyval)
        && let Some(character) = char::from_u32(raw_keyval)
    {
        return character.to_string();
    }
    String::new()
}

/// Convert a GTK accelerator string into a user-facing label.
///
/// Uses [`gtk::accelerator_parse`] + [`gtk::accelerator_get_label`] when GTK is
/// initialized on the main thread. In headless contexts or on parse failure,
/// applies BigLinux substitutions (`space` -> `Space`, `bracketleft` and
/// `bracketright` -> `[`/`]`, `Page_Up` -> `Page Up`, `BackSpace` ->
/// `Backspace`) so shortcut dialogs and tests never render raw keysyms.
#[must_use]
pub fn display_accel(accel: &str) -> String {
    if gtk::is_initialized_main_thread()
        && let Some((key, mods)) = gtk::accelerator_parse(accel)
    {
        return gtk::accelerator_get_label(key, mods).to_string();
    }

    fallback_display_accel(accel)
}

fn fallback_display_accel(accel: &str) -> String {
    accel
        .replace("space", "Space")
        .replace("bracketright", "]")
        .replace("bracketleft", "[")
        .replace("Page_Up", "Page Up")
        .replace("Page_Down", "Page Down")
        .replace("BackSpace", "Backspace")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accel_string_orders_modifiers() {
        let state = gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::SHIFT_MASK
            | gdk::ModifierType::ALT_MASK;

        assert_eq!(
            key_to_accel_string(gdk::Key::m, state),
            "<Ctrl><Shift><Alt>m"
        );
    }

    #[test]
    fn caps_lock_does_not_reach_the_accel_string() {
        let ctrl = gdk::ModifierType::CONTROL_MASK;
        assert_eq!(key_to_accel_string(gdk::Key::F, ctrl), "<Ctrl>f");
        assert_eq!(
            key_to_accel_string(gdk::Key::F, ctrl | gdk::ModifierType::SHIFT_MASK),
            "<Ctrl><Shift>F"
        );
    }

    #[test]
    fn key_name_fallback_covers_ascii() {
        use gtk::glib::translate::IntoGlib;

        let space_keyval = gdk::Key::space.into_glib();

        assert_eq!(
            miri_key_name_from_raw_keyval(gdk::Key::m.into_glib(), space_keyval),
            "m"
        );
        assert_eq!(
            miri_key_name_from_raw_keyval(gdk::Key::_1.into_glib(), space_keyval),
            "1"
        );
        assert_eq!(
            miri_key_name_from_raw_keyval(gdk::Key::space.into_glib(), space_keyval),
            "space"
        );
        assert_eq!(
            miri_key_name_from_raw_keyval(gdk::Key::F1.into_glib(), space_keyval),
            ""
        );
    }

    #[test]
    fn display_accel_uses_readable_key_labels() {
        assert_eq!(display_accel("space"), "Space");
        assert_eq!(display_accel("bracketleft"), "[");
        assert_eq!(display_accel("Page_Down"), "Page Down");
    }

    const SHORTCUTS: &[ShortcutDef] = &[
        ShortcutDef {
            action: "play-pause",
            display_name: "Play / Pause",
            category: "Playback",
            default_accel: "space",
            single_key: true,
        },
        ShortcutDef {
            action: "mute",
            display_name: "Mute",
            category: "Playback",
            default_accel: "<Ctrl>m",
            single_key: false,
        },
    ];

    #[test]
    fn parse_custom_needs_action_and_accel() {
        let result = parse_custom("=p;mute=;play-pause=space");

        assert_eq!(result, vec![("play-pause".into(), "space".into())]);
    }

    #[test]
    fn serialize_custom_roundtrips() {
        let original = vec![
            ("play-pause".into(), "p".into()),
            ("volume-up".into(), "Up".into()),
        ];
        assert_eq!(parse_custom(&serialize_custom(&original)), original);
    }

    #[test]
    fn accel_map_can_keep_single_keys() {
        let map = build_accel_map(SHORTCUTS, "", true);
        assert_eq!(map.get("space"), Some(&"play-pause".to_string()));
        assert_eq!(map.get("<Ctrl>m"), None);
    }

    /// GTK accepts modifiers in any order and under several names; a press is
    /// looked up as `<Ctrl><Shift><Alt>key`.
    #[test]
    fn build_accel_map_orders_modifiers() {
        let map = build_accel_map(
            SHORTCUTS,
            "mute=<Shift><Control>m;play-pause=<alt><Primary>p",
            false,
        );
        assert_eq!(map.get("<Ctrl><Shift>m"), Some(&"mute".to_string()));
        assert_eq!(map.get("<Ctrl><Alt>p"), Some(&"play-pause".to_string()));
    }

    #[test]
    fn canonical_accel_keeps_unknown_text() {
        for (accel, canonical) in [
            ("", ""),
            ("space", "space"),
            ("<Ctrl>F", "<Ctrl>f"),
            ("<Ctrl><Shift>F", "<Ctrl><Shift>F"),
            ("<Ctrl><Shift>z", "<Ctrl><Shift>z"),
            ("<Mod1><SHIFT>F9", "<Shift><Alt>F9"),
            ("<Super><Shift>k", "<Shift><Super>k"),
            ("<Ctrl", "<Ctrl"),
            ("<>x", "<>x"),
        ] {
            assert_eq!(canonical_accel(accel), canonical, "{accel}");
        }
    }

    #[test]
    fn custom_override_applies_to_matching_action() {
        let resolved = resolve_accels(SHORTCUTS, "play-pause=p");
        assert_eq!(resolved[0].1, "p");
        assert_eq!(resolved[1].1, "<Ctrl>m");
    }

    #[test]
    fn override_equal_to_default_is_dropped() {
        let mut entries = vec![("play-pause".to_string(), "space".to_string())];

        set_custom_override(&mut entries, "play-pause", "p", "space");
        assert_eq!(entries, vec![("play-pause".to_string(), "p".to_string())]);

        set_custom_override(&mut entries, "play-pause", "space", "space");
        assert!(entries.is_empty());
    }

    #[test]
    fn remove_custom_override_keeps_other_actions() {
        let mut entries = vec![
            ("play-pause".to_string(), "p".to_string()),
            ("mute".to_string(), "m".to_string()),
        ];

        remove_custom_override(&mut entries, "play-pause");
        assert_eq!(entries, vec![("mute".to_string(), "m".to_string())]);
    }
}
