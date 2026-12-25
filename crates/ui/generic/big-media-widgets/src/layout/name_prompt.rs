// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Dialog that asks for one name: an entry row, Cancel and an accept button
//! enabled while the entry holds a valid name.

use std::rc::Rc;

use adw::prelude::*;
use relm4::gtk;

use super::dialog_footer::{BigDialogFooter, BigDialogFooterSpec};
use big_relm4_components::layout::dialog_page::{BigDialogPage, focus_when_shown};
use big_relm4_components::layout::preferences::BigPreferencesGroupSpec;

/// What a [`prompt_name`] dialog shows; every string is already translated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigNamePromptSpec {
    /// Dialog title.
    pub title: String,
    /// Dim text above the entry, when there is one.
    pub description: Option<String>,
    /// Entry row title.
    pub entry_title: String,
    /// Text the entry starts with, selected when the dialog shows.
    pub prefill: String,
    /// Accept button label.
    pub accept_label: String,
    /// Dialog content width in pixels.
    pub content_width: i32,
    /// Dialog content height in pixels.
    pub content_height: i32,
}

/// Present a dialog asking for one name over `parent`.
///
/// The accept button and the entry's apply button act only while `validate`
/// returns a name; `on_accept` receives that name and returns whether the
/// dialog closes. Cancel closes it without calling `on_accept`.
pub fn prompt_name(
    parent: Option<&gtk::Widget>,
    spec: &BigNamePromptSpec,
    validate: impl Fn(&str) -> Option<String> + 'static,
    on_accept: impl Fn(String) -> bool + 'static,
) {
    prompt_name_with_reply(parent, spec, -1, validate, move |name, reply| {
        if on_accept(name) {
            reply.close();
        }
    });
}

/// [`prompt_name`] for a name that must not be one of `taken`. While it is, the
/// entry says `taken_hint` and nothing can be accepted.
pub fn prompt_free_name(
    parent: Option<&gtk::Widget>,
    spec: &BigNamePromptSpec,
    taken: Vec<String>,
    taken_hint: &str,
    on_accept: impl Fn(String) + 'static,
) {
    let hint = taken_hint.to_owned();
    present_prompt(
        parent,
        spec,
        -1,
        move |text| free_name(text, &taken, &hint),
        move |name, reply| {
            on_accept(name);
            reply.close();
        },
    );
}

/// `text` trimmed, or why it cannot be accepted: `hint` for a taken name,
/// nothing for a blank one.
fn free_name(text: &str, taken: &[String], hint: &str) -> Result<String, Option<String>> {
    let name = trimmed_name(text).ok_or(None)?;
    if taken.contains(&name) {
        return Err(Some(hint.to_owned()));
    }
    Ok(name)
}

/// [`prompt_name`] for an outcome that arrives later, such as work on a
/// worker thread: `on_accept` receives the name and a [`BigNamePromptReply`].
/// The entry and the accept button stay insensitive until the reply closes
/// the dialog or is dropped, which keeps it open for another try. Of the
/// prefilled text the first `selected` characters are selected, all with -1.
pub fn prompt_name_with_reply(
    parent: Option<&gtk::Widget>,
    spec: &BigNamePromptSpec,
    selected: i32,
    validate: impl Fn(&str) -> Option<String> + 'static,
    on_accept: impl Fn(String, BigNamePromptReply) + 'static,
) {
    present_prompt(
        parent,
        spec,
        selected,
        move |text| validate(text).ok_or(None),
        on_accept,
    );
}

/// `check` returns the name to accept, or what the entry says instead of its
/// title, when there is something to say.
fn present_prompt(
    parent: Option<&gtk::Widget>,
    spec: &BigNamePromptSpec,
    selected: i32,
    check: impl Fn(&str) -> Result<String, Option<String>> + 'static,
    on_accept: impl Fn(String, BigNamePromptReply) + 'static,
) {
    let dialog = big_gtk_kit::dialog::Dialog::builder(parent)
        .title(spec.title.as_str())
        .content_width(spec.content_width)
        .content_height(spec.content_height)
        .build();
    let page = BigDialogPage::plain();
    page.content().set_spacing(12);
    if let Some(description) = &spec.description {
        page.append_description(description);
    }

    let group = BigPreferencesGroupSpec::untitled().build();
    let entry = big_relm4_components::input::entry_row::build(
        adw::EntryRow::builder()
            .title(spec.entry_title.as_str())
            .text(spec.prefill.as_str()),
    );
    group.add(&entry);
    page.content().append(&group);

    let footer = BigDialogFooter::new(&BigDialogFooterSpec::new(
        crate::i18n::t("Cancel"),
        spec.accept_label.as_str(),
    ));
    page.root().add_bottom_bar(footer.root());
    dialog.set_child(Some(page.root()));
    connect_handlers(&dialog, &entry, &footer, check, on_accept);
    focus_when_shown(&entry, 0, selected);
    dialog.present();
}

/// The outcome of one accepted name, owed to the prompt it came from.
pub struct BigNamePromptReply {
    dialog: big_gtk_kit::dialog::WeakDialog,
    entry: gtk::glib::WeakRef<adw::EntryRow>,
    accept_button: gtk::glib::WeakRef<gtk::Button>,
    closed: bool,
}

impl BigNamePromptReply {
    /// Close the prompt, unless it was cancelled meanwhile.
    pub fn close(mut self) {
        self.closed = self.dialog.upgrade().is_some_and(|dialog| dialog.close());
    }

    /// Whether the prompt still waits for the outcome, not cancelled meanwhile.
    #[must_use]
    pub fn is_awaited(&self) -> bool {
        self.entry
            .upgrade()
            .is_some_and(|entry| entry.root().is_some())
    }

    /// Keep the prompt and its text, the entry saying `reason` until it changes.
    pub fn refuse(self, reason: &str) {
        if let Some(entry) = self.entry.upgrade() {
            show_refusal(&entry, reason);
        }
    }
}

/// In the title, where touch and a screen reader find it too.
fn show_refusal(entry: &adw::EntryRow, reason: &str) {
    entry.set_title(reason);
    entry.add_css_class("error");
    entry.update_state(&[gtk::accessible::State::Invalid(
        gtk::AccessibleInvalidState::True,
    )]);
}

impl Drop for BigNamePromptReply {
    fn drop(&mut self) {
        if self.closed {
            return;
        }
        if let Some(accept_button) = self.accept_button.upgrade() {
            accept_button.set_sensitive(true);
        }
        if let Some(entry) = self.entry.upgrade() {
            entry.set_sensitive(true);
            entry.grab_focus();
        }
    }
}

/// The accept handler owns the entry, so the entry's handlers hold the button weakly.
fn connect_handlers(
    dialog: &big_gtk_kit::dialog::Dialog,
    entry: &adw::EntryRow,
    footer: &BigDialogFooter,
    check: impl Fn(&str) -> Result<String, Option<String>> + 'static,
    on_accept: impl Fn(String, BigNamePromptReply) + 'static,
) {
    let check = Rc::new(check);
    footer
        .accept_button()
        .set_sensitive(check(&entry.text()).is_ok());
    let accept_button = footer.accept_button().downgrade();
    entry.connect_changed({
        let check = Rc::clone(&check);
        let title = entry.title();
        move |row| {
            let checked = check(&row.text());
            if let Some(accept_button) = accept_button.upgrade() {
                accept_button.set_sensitive(checked.is_ok());
            }
            if let Err(Some(refusal)) = checked {
                show_refusal(row, &refusal);
            } else {
                row.set_title(&title);
                row.remove_css_class("error");
                row.reset_state(gtk::AccessibleState::Invalid);
            }
        }
    });
    let accept_button = footer.accept_button().downgrade();
    entry.connect_entry_activated(move |_| {
        if let Some(accept_button) = accept_button.upgrade()
            && accept_button.is_sensitive()
        {
            accept_button.emit_clicked();
        }
    });

    let dialog_weak = dialog.downgrade();
    let entry_for_accept = entry.clone();
    footer
        .accept_button()
        .connect_clicked(move |accept_button| {
            let Ok(name) = check(&entry_for_accept.text()) else {
                return;
            };
            entry_for_accept.set_sensitive(false);
            accept_button.set_sensitive(false);
            on_accept(
                name,
                BigNamePromptReply {
                    dialog: dialog_weak.clone(),
                    entry: entry_for_accept.downgrade(),
                    accept_button: accept_button.downgrade(),
                    closed: false,
                },
            );
        });

    footer.close_on_cancel(dialog);
}

/// `text` without surrounding whitespace, or `None` when nothing else is left:
/// the validator for names that only need to be non-blank.
#[must_use]
pub fn trimmed_name(text: &str) -> Option<String> {
    let name = text.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn trimmed_name_rejects_blank_text() {
        assert_eq!(trimmed_name("  Road Trip \t"), Some("Road Trip".to_owned()));
        assert_eq!(trimmed_name(" \t\n"), None);
        assert_eq!(trimmed_name(""), None);
    }

    #[test]
    fn taken_name_is_refused_with_a_hint() {
        let taken = ["Road Trip".to_owned()];
        let check = |text| free_name(text, &taken, "Taken");
        assert_eq!(check(" Road Trip "), Err(Some("Taken".to_owned())));
        assert_eq!(check("Road Trip 2"), Ok("Road Trip 2".to_owned()));
        assert_eq!(check("  "), Err(None));
    }

    /// Counts its own drops: stored as qdata, it drops only when the object
    /// finalizes.
    struct Finalized(Rc<Cell<usize>>);

    impl Drop for Finalized {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    fn watch(object: &impl IsA<gtk::glib::Object>, count: &Rc<Cell<usize>>) {
        // SAFETY: this test owns the key and never reads the stored value.
        unsafe {
            object.set_qdata(
                gtk::glib::Quark::from_str("name-prompt-finalized"),
                Finalized(count.clone()),
            );
        }
    }

    fn pump() {
        let context = gtk::glib::MainContext::default();
        for _ in 0..50 {
            while context.iteration(false) {}
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn descendants(root: &gtk::Widget) -> Vec<gtk::Widget> {
        big_gtk_kit::widget_tree::subtree(root).collect()
    }

    fn button_labeled(widgets: &[gtk::Widget], label: &str) -> gtk::Button {
        widgets
            .iter()
            .filter_map(|widget| widget.downcast_ref::<gtk::Button>())
            .find(|button| button.label().as_deref() == Some(label))
            .expect("footer button")
            .clone()
    }

    /// Accept with Return in the entry or press Cancel, then wait until the
    /// dialog has left `window`.
    fn close_shown_prompt(
        window: &adw::Window,
        accept: bool,
        entries: &Rc<Cell<usize>>,
        accept_buttons: &Rc<Cell<usize>>,
    ) {
        let dialog = window.visible_dialog().expect("prompt shown");
        let widgets = descendants(dialog.upcast_ref());
        let entry = widgets
            .iter()
            .find_map(|widget| widget.downcast_ref::<adw::EntryRow>())
            .expect("name entry")
            .clone();
        let accept_button = button_labeled(&widgets, "Save");
        watch(&entry, entries);
        watch(&accept_button, accept_buttons);
        if accept {
            entry.emit_by_name::<()>("entry-activated", &[]);
        } else {
            button_labeled(&widgets, "Cancel").emit_clicked();
        }
        drop((widgets, entry, accept_button));
        while dialog.parent().is_some() {
            pump();
        }
        drop(dialog);
        pump();
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    #[expect(
        clippy::disallowed_methods,
        reason = "a bare host window for the prompt"
    )]
    fn closed_prompts_finalize_their_entry_and_buttons() {
        gtk::init().expect("isolated GTK session");
        adw::init().expect("libadwaita");
        big_gtk_kit::install();
        let window = adw::Window::builder()
            .default_width(800)
            .default_height(600)
            .build();
        window.present();
        pump();
        let spec = BigNamePromptSpec {
            title: "Rename".into(),
            description: Some("Choose a new name.".into()),
            entry_title: "Name".into(),
            prefill: "Road Mix".into(),
            accept_label: "Save".into(),
            content_width: 420,
            content_height: 240,
        };
        let accepted = Rc::new(Cell::new(0));
        let entries = Rc::new(Cell::new(0));
        let accept_buttons = Rc::new(Cell::new(0));
        for accept in [true, false] {
            for _ in 0..25 {
                let calls = accepted.clone();
                prompt_name(
                    Some(window.upcast_ref()),
                    &spec,
                    trimmed_name,
                    move |name| {
                        assert_eq!(name, "Road Mix");
                        calls.set(calls.get() + 1);
                        true
                    },
                );
                pump();
                close_shown_prompt(&window, accept, &entries, &accept_buttons);
            }
        }
        window.destroy();
        drop(window);
        pump();
        assert_eq!(accepted.get(), 25, "accepted through the entry's apply");
        assert_eq!(entries.get(), 50, "a closed prompt retained its entry");
        assert_eq!(
            accept_buttons.get(),
            50,
            "a closed prompt retained its accept button"
        );
    }
}
