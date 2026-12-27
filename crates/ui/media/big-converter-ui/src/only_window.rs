//! A converter's one window, in a program that has others.

use std::cell::RefCell;

use gtk::prelude::*;
use gtk::{gio, glib};
use relm4::{Component, ComponentController, Controller, Sender};

type Open<Message> = (glib::WeakRef<adw::ApplicationWindow>, Sender<Message>);

/// Where a converter finds its window while it is open.
#[derive(Debug)]
pub struct OnlyWindow<Message>(RefCell<Option<Open<Message>>>);

impl<Message: 'static> Default for OnlyWindow<Message> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Message: 'static> OnlyWindow<Message> {
    /// None yet.
    #[must_use]
    pub const fn new() -> Self {
        Self(RefCell::new(None))
    }

    /// The open window and what it is told through.
    pub fn get(&self) -> Option<(adw::ApplicationWindow, Sender<Message>)> {
        let open = self.0.borrow();
        let (window, input) = open.as_ref()?;
        let window = window.upgrade()?;
        window
            .application()
            .is_some()
            .then(|| (window, input.clone()))
    }

    /// Make `content` this window, one of `app`. Styles tell it from the
    /// others by `class`, and `keys` do its actions only while it is active.
    pub fn open<Content>(
        &self,
        app: &gtk::Application,
        content: Controller<Content>,
        class: &str,
        keys: &[(&str, &str)],
    ) -> (adw::ApplicationWindow, Sender<Message>)
    where
        Content: Component<Input = Message, Root = adw::ApplicationWindow>,
    {
        big_gtk_kit::css::install(
            include_str!("style.css"),
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        let window = content.widget().clone();
        let input = content.sender().clone();
        window.add_css_class(class);
        window.set_application(Some(app));
        window.add_controller(shortcuts(keys));
        // The program can go on after this window is gone.
        let content = RefCell::new(Some(content));
        window.connect_unrealize(move |_| {
            let content = content.take();
            glib::idle_add_local_once(move || drop(content));
        });
        self.0.replace(Some((window.downgrade(), input.clone())));
        (window, input)
    }
}

/// Let the action `name` of `window` be done, or not.
pub fn enable_action(window: &adw::ApplicationWindow, name: &str, is_enabled: bool) {
    let action = window.lookup_action(name);
    if let Some(action) = action.and_downcast::<gio::SimpleAction>() {
        action.set_enabled(is_enabled);
    }
}

/// The keys of one window, as (action, key). Added after those of the
/// application, they answer first where both have a key.
fn shortcuts(keys: &[(&str, &str)]) -> gtk::ShortcutController {
    let shortcuts = gtk::ShortcutController::new();
    shortcuts.set_propagation_phase(gtk::PropagationPhase::Capture);
    for (action, key) in keys {
        shortcuts.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string(key),
            Some(gtk::NamedAction::new(action)),
        ));
    }
    shortcuts
}
