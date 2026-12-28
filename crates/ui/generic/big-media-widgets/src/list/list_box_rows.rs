// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Filling a small `GtkListBox` again without losing the keyboard focus.

use relm4::gtk;
use relm4::gtk::glib;
use relm4::gtk::prelude::*;

/// Remove every row from a `GtkListBox`.
pub fn clear_list_box_rows(list: &gtk::ListBox) {
    while let Some(row) = list.first_child() {
        list.remove(&row);
    }
}

/// The row of a list that had the keyboard focus before the list was filled
/// again: by its widget name, when it was given one, and by its place.
#[derive(Debug, Clone)]
pub struct FocusedRow {
    name: Option<glib::GString>,
    index: i32,
}

impl FocusedRow {
    /// The row of `list` the focus is in, or was in before a dialog took it.
    #[must_use]
    pub fn of(list: &gtk::ListBox) -> Option<Self> {
        let row = list.focus_child().and_downcast::<gtk::ListBoxRow>()?;
        Some(Self {
            name: given_name(&row),
            index: row.index(),
        })
    }

    /// Focus the row of that name in `list`, or the one now in its place.
    pub fn restore(&self, list: &gtk::ListBox) {
        let rows: Vec<gtk::ListBoxRow> = (0..).map_while(|at| list.row_at_index(at)).collect();
        let place = (self.index.max(0) as usize).min(rows.len().saturating_sub(1));
        let same = self.name.as_ref().and_then(|name| {
            rows.iter()
                .find(|row| given_name(row).as_ref() == Some(name))
        });
        if let Some(row) = same.or_else(|| rows.get(place)) {
            // The window may still name the row that left, and forgets the new
            // one with it.
            if let Some(root) = list.root() {
                root.set_focus(gtk::Widget::NONE);
            }
            row.grab_focus();
        }
    }
}

/// A row's widget name, which GTK makes its type's until one is set.
fn given_name(row: &gtk::ListBoxRow) -> Option<glib::GString> {
    Some(row.widget_name()).filter(|name| name != row.type_().name())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Guards: regression: the focus went nowhere, and Escape with it, after a
    /// dialog over the list had changed it.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    #[expect(
        clippy::disallowed_methods,
        reason = "a bare host window for the dialogs"
    )]
    fn focus_comes_back_from_a_dialog_that_changed_the_list() {
        use big_gtk_kit::dialog::Dialog;
        use relm4::adw;
        use relm4::adw::prelude::ActionRowExt;
        gtk::init().expect("isolated GTK session");
        adw::init().expect("libadwaita");
        let settle = || {
            let end = std::time::Instant::now() + std::time::Duration::from_millis(600);
            while std::time::Instant::now() < end {
                while glib::MainContext::default().iteration(false) {}
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        let list = gtk::ListBox::new();
        let fill = |list: &gtk::ListBox| {
            clear_list_box_rows(list);
            for label in ["a", "b", "c"] {
                let row = adw::ActionRow::builder().title(label).build();
                row.add_suffix(&gtk::Button::with_label("Edit"));
                list.append(&row);
            }
        };
        fill(&list);
        let window = adw::Window::builder()
            .default_width(800)
            .default_height(600)
            .content(&gtk::Label::new(None))
            .build();
        window.present();
        settle();
        let below = Dialog::builder(Some(&window)).child(&list).build();
        below.present();
        settle();
        let edit = big_gtk_kit::widget_tree::subtree(
            list.row_at_index(1).unwrap().upcast_ref::<gtk::Widget>(),
        )
        .find_map(|widget| widget.downcast::<gtk::Button>().ok())
        .unwrap();
        edit.grab_focus();
        let above = Dialog::builder(Some(&list))
            .child(&gtk::Entry::new())
            .build();
        above.present();
        settle();

        above.close();
        let focused = FocusedRow::of(&list).expect("the row of the button");
        fill(&list);
        focused.restore(&list);
        settle();
        let row = list.row_at_index(1).unwrap();
        assert!(
            big_gtk_kit::focus::holds_focus(&row),
            "{:?}",
            gtk::prelude::GtkWindowExt::focus(&window)
        );
    }
}
