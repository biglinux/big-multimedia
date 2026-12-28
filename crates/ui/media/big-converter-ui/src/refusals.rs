//! Files that could not join the queue, told in one message.

use adw::prelude::*;
use big_gtk_kit::alert::Alert;
use big_media_data::i18n::{i18n, ni18n};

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
        let told: Vec<_> = self.files[from..]
            .iter()
            .map(|(name, reason)| format!("{name}\n{reason}"))
            .collect();
        let body = told.join("\n\n");
        let heading = not_added(self.files.len());
        if let Some(alert) = open {
            alert.dialog().set_heading(Some(&heading));
            alert.dialog().set_body(&body);
        } else {
            self.alert = Some(tell(parent, &heading, &body));
        }
    }

    /// Whether a message was shown.
    #[must_use]
    pub fn is_told(&self) -> bool {
        self.alert.is_some()
    }
}

/// The heading over `count` files that were refused.
#[must_use]
pub fn not_added(count: usize) -> String {
    ni18n(
        "One File Could Not Be Added",
        "Some Files Could Not Be Added",
        count as u64,
    )
}

/// The heading and the text about a file that could not be deleted, for which
/// `problem` is the reason; `permanently` is without the trash.
#[must_use]
pub fn not_deleted(permanently: bool, problem: &str) -> (String, String) {
    let not_deleted = i18n("The file could not be deleted.");
    if permanently {
        (not_deleted, problem.to_owned())
    } else {
        let body = format!("{not_deleted}\n\n{problem}");
        (i18n("Could not move the file to Trash"), body)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trash_is_named_only_when_used() {
        let (heading, body) = not_deleted(false, "No space");
        assert!(heading.contains("Trash") && body.ends_with("No space"));
        let (heading, body) = not_deleted(true, "Read-only file system");
        assert!(!heading.contains("Trash") && !body.contains("Trash"));
        assert_eq!(body, "Read-only file system");
    }
}
