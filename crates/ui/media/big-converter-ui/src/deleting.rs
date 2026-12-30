//! Deleting a file of the queue.

use adw::prelude::*;
use big_media_data::i18n::i18n;
use big_relm4_components::feedback::confirm::confirm_destructive;

/// Ask over `parent` whether the file `name` is to be deleted, or moved to the
/// trash unless that is `permanently`; `delete` runs only after a yes.
pub fn ask_to_delete(
    parent: &impl IsA<gtk::Widget>,
    name: &str,
    permanently: bool,
    delete: impl FnOnce() + 'static,
) {
    let (heading, body, verb) = if permanently {
        (
            i18n("Delete File Permanently?"),
            i18n("“{name}” will be deleted without going to the Trash and cannot be recovered."),
            i18n("Delete Permanently"),
        )
    } else {
        (
            i18n("Move File to Trash?"),
            i18n("“{name}” also leaves the list."),
            i18n("Move to Trash"),
        )
    };
    let body = body.replace("{name}", name);
    let refusal = i18n("Cancel");
    confirm_destructive(Some(parent), &heading, &body, &verb, &refusal, |yes| {
        if yes {
            delete();
        }
    });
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
