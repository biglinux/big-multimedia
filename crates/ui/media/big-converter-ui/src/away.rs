//! A conversion while the person does something else: the computer stays awake,
//! and a notification tells the end.

use adw::prelude::*;
use gtk::{gio, glib};

/// Keeps the computer awake until it is dropped.
#[derive(Debug)]
pub struct KeepAwake {
    app: glib::WeakRef<gtk::Application>,
    cookie: u32,
}

impl KeepAwake {
    /// Keep it awake for `window`; the desktop may show the `reason`.
    #[must_use]
    pub fn new(window: &impl IsA<gtk::Window>, reason: &str) -> Option<Self> {
        let app = window.as_ref().application()?;
        let kept = gtk::ApplicationInhibitFlags::SUSPEND | gtk::ApplicationInhibitFlags::IDLE;
        let cookie = app.inhibit(Some(window), kept, Some(reason));
        Some(Self {
            app: app.downgrade(),
            cookie,
        })
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        if let Some(app) = self.app.upgrade() {
            app.uninhibit(self.cookie);
        }
    }
}

/// Notify the person of what `title` says unless `window` is the one they use.
/// `icon` and `action`, one of the application that brings `window` forward,
/// tell the converter from the player it shares its program with.
pub fn notify_when_away(window: &impl IsA<gtk::Window>, title: &str, icon: &str, action: &str) {
    if !window.as_ref().is_active() {
        notify(window, title, icon, action);
    }
}

/// [`notify_when_away`], also while they use `window`.
pub fn notify(window: &impl IsA<gtk::Window>, title: &str, icon: &str, action: &str) {
    if let Some(app) = window.as_ref().application() {
        let notification = gio::Notification::new(title);
        notification.set_icon(&gio::ThemedIcon::new(icon));
        notification.set_default_action(&format!("app.{action}"));
        app.send_notification(Some("conversion"), &notification);
    }
}
