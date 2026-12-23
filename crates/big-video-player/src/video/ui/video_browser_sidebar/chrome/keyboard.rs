use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use super::super::BrowserState;
use super::super::library::is_place;

/// Keyboard controller on the sidebar: Ctrl+F focus, Esc clear, Backspace up.
pub(crate) fn add_key_controller(state: &Rc<BrowserState>, search_entry: &gtk::SearchEntry) {
    let key = gtk::EventControllerKey::new();
    let entry_weak = search_entry.downgrade();
    let state_cl = state.clone();
    key.connect_key_pressed(move |_, keyval, _code, modifiers| {
        let state = &state_cl;
        let ctrl = modifiers.contains(gtk::gdk::ModifierType::CONTROL_MASK);
        match keyval {
            gtk::gdk::Key::f if ctrl => {
                if let Some(entry) = entry_weak.upgrade() {
                    entry.grab_focus();
                }
                glib::Propagation::Stop
            }
            gtk::gdk::Key::Escape => {
                if let Some(entry) = entry_weak.upgrade()
                    && (entry.has_focus() || !entry.text().is_empty())
                {
                    entry.set_text("");
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
            gtk::gdk::Key::BackSpace => {
                // Up to the parent of the browsed folder; from one of the
                // library's own folders, back to the places.
                let Some(folder) = state.folder.borrow().clone() else {
                    return glib::Propagation::Proceed;
                };
                if is_place(&state.settings, &folder) {
                    state.show_places();
                    return glib::Propagation::Stop;
                }
                let parent = big_media_engines::url::media_path(&folder)
                    .parent()
                    .filter(|p| p.exists())
                    .map(|p| big_media_engines::url::path_text(p).into_owned());
                if let Some(parent) = parent {
                    state.navigate_to_folder(&parent);
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
            _ => glib::Propagation::Proceed,
        }
    });
    if let Some(panel) = state.container() {
        panel.add_controller(key);
    }
}
