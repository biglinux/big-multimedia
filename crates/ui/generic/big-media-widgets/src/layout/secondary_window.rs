//! Windows a player opens beside its main one.

use adw::prelude::*;
use relm4::{adw, gtk};

/// A window a player opens beside its main one (shortcuts, equalizer, a
/// library): `configure` sets its title, size and modality. Escape closes it,
/// as it closes an `adw::Dialog`; a focused widget that takes Escape itself,
/// such as a search entry, keeps it.
pub fn secondary_window(
    configure: impl FnOnce(adw::builders::WindowBuilder) -> adw::builders::WindowBuilder,
) -> adw::Window {
    #[expect(clippy::disallowed_methods, reason = "the owner builds the window")]
    let window = configure(adw::Window::builder()).build();
    big_relm4_components::input::window_keys::close_on_shortcut(&window, "Escape");
    window
}

/// Bring forward the window over `parent` whose widget name is `name`, and
/// answer whether there was one: two of a kind would each save its own copy of
/// what they edit.
pub fn present_open(parent: &impl IsA<gtk::Window>, name: &str) -> bool {
    let open = gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|toplevel| toplevel.downcast::<gtk::Window>().ok())
        .find(|window| {
            window.widget_name() == name
                && window.transient_for().as_ref() == Some(parent.upcast_ref())
        });
    if let Some(window) = &open {
        window.present();
    }
    open.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use relm4::gtk::glib;

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn escape_closes_the_window() {
        gtk::init().expect("isolated GTK session");
        adw::init().expect("libadwaita");
        let window = secondary_window(|builder| builder.title("Equalizer"));
        let mut escape_action = None;
        for controller in window.observe_controllers().iter::<glib::Object>() {
            let Ok(keys) = controller
                .expect("controller list")
                .downcast::<gtk::ShortcutController>()
            else {
                continue;
            };
            // The controller lists its shortcuts as plain objects.
            for shortcut in keys.iter::<glib::Object>() {
                let Ok(shortcut) = shortcut.expect("shortcut list").downcast::<gtk::Shortcut>()
                else {
                    continue;
                };
                if shortcut.trigger().is_some_and(|t| t.to_str() == "Escape") {
                    escape_action = shortcut
                        .action()
                        .and_downcast::<gtk::NamedAction>()
                        .map(|action| action.action_name().to_string());
                }
            }
        }
        assert_eq!(escape_action.as_deref(), Some("window.close"));
    }
}
