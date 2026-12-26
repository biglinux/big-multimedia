//! Files that could not join the queue, told in one message.

use adw::prelude::*;
use big_gtk_kit::alert::Alert;
use big_media_data::i18n::i18n;

/// Files named in one message.
const MOST_NAMED: usize = 5;

/// The files refused since the message was last closed.
#[derive(Default)]
pub struct Refusals {
    files: Vec<(String, String)>,
    alert: Option<Alert>,
}

impl Refusals {
    /// Say over `parent` that the file `name` was refused, and why, with those
    /// before it while their message is open.
    pub fn add(&mut self, parent: &impl IsA<gtk::Widget>, name: String, reason: String) {
        let open = self
            .alert
            .as_ref()
            .filter(|alert| alert.is_current() && alert.dialog().is_visible());
        if open.is_none() {
            self.files.clear();
        }
        self.files.push((name, reason));
        let from = self.files.len().saturating_sub(MOST_NAMED);
        let mut told: Vec<_> = self.files[from..]
            .iter()
            .map(|(name, reason)| format!("{name}\n{reason}"))
            .collect();
        told.push(i18n(
            "Other valid files remain in the queue. Check these files and add them again.",
        ));
        let body = told.join("\n\n");
        if let Some(alert) = open {
            alert.dialog().set_body(&body);
        } else {
            self.alert = Some(tell(parent, &i18n("Some Files Could Not Be Added"), &body));
        }
    }

    /// Whether a message was shown.
    #[must_use]
    pub fn is_told(&self) -> bool {
        self.alert.is_some()
    }
}

/// Say something over `parent` that only has to be read.
pub fn tell(parent: &impl IsA<gtk::Widget>, heading: &str, body: &str) -> Alert {
    let alert = Alert::new(Some(parent), Some(heading), Some(body));
    alert.add_response("ok", &i18n("OK"));
    alert.set_default_response(Some("ok"));
    alert.dialog().set_close_response("ok");
    alert.present();
    alert
}
