//! The page of Stabilize, the tool only edit mode has: it asks Big Video
//! Converter to steady the picture as it makes the file.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;

use crate::i18n::i18n;

pub(super) fn stabilize_page(stabilize: &Rc<Cell<bool>>) -> gtk::Widget {
    let row = adw::SwitchRow::builder()
        .title(i18n("Stabilize the Picture"))
        .subtitle(i18n("Saving takes about twice as long"))
        .active(stabilize.get())
        .build();
    let stabilize = Rc::clone(stabilize);
    row.connect_active_notify(move |row| stabilize.set(row.is_active()));
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    list.append(&row);
    list.upcast()
}
