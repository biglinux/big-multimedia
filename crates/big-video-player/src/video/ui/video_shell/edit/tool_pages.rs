//! The pages of the tools only edit mode has, Stabilize and Find Pauses: they
//! ask Big Video Converter to do their work as it makes the file.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use super::save_plan::ToolChoices;
use crate::i18n::i18n;

/// The pauses Find Pauses can remove, by their least length in seconds.
const PAUSE_LENGTHS: [f64; 3] = [0.5, 1.0, 2.0];
/// One second: shorter pauses are often breaths inside a sentence.
const DEFAULT_PAUSE: u32 = 1;
/// The converter's voice cleaner, which Find Pauses needs to hear the words
/// apart from the noise between them.
const PAUSE_DENOISER: &str = "dpdfnet-enhance";

pub(super) fn stabilize_page(choices: &Rc<Cell<ToolChoices>>) -> gtk::Widget {
    let row = adw::SwitchRow::builder()
        .title(i18n("Stabilize the Picture"))
        .subtitle(i18n("Saving takes about twice as long"))
        .active(choices.get().stabilize)
        .build();
    let choices = Rc::clone(choices);
    row.connect_active_notify(move |row| {
        choices.set(ToolChoices {
            stabilize: row.is_active(),
            ..choices.get()
        });
    });
    list(&[row.upcast_ref()])
}

pub(super) fn pauses_page(choices: &Rc<Cell<ToolChoices>>) -> gtk::Widget {
    let current = choices.get().min_pause;
    let remove = adw::SwitchRow::builder()
        .title(i18n("Remove the Pauses"))
        .subtitle(i18n("Silences between words come out of the saved video"))
        .active(current.is_some())
        .build();
    let labels = PAUSE_LENGTHS.map(|seconds| {
        let places = usize::from(seconds.fract() != 0.0);
        i18n("{seconds} s").replace(
            "{seconds}",
            &big_media_components::text::decimal_text(seconds, places),
        )
    });
    let length = big_gtk_kit::dropdown::choice_row(
        &i18n("Pauses Longer Than"),
        &labels.each_ref().map(String::as_str),
    );
    let selected = current
        .and_then(|seconds| PAUSE_LENGTHS.iter().position(|known| *known == seconds))
        .and_then(|index| u32::try_from(index).ok())
        .unwrap_or(DEFAULT_PAUSE);
    length.set_selected(selected);
    remove
        .bind_property("active", &length, "sensitive")
        .sync_create()
        .build();
    if glib::find_program_in_path(PAUSE_DENOISER).is_none() {
        remove.set_active(false);
        remove.set_sensitive(false);
        remove.set_subtitle(&i18n("Needs the dpdfnet-native package"));
    }
    // Each row's handler reads the other: weak, or the two keep each other.
    let store = Rc::new(glib::clone!(
        #[weak]
        remove,
        #[weak]
        length,
        #[strong]
        choices,
        move || {
            let min_pause = remove
                .is_active()
                .then(|| PAUSE_LENGTHS.get(length.selected() as usize).copied())
                .flatten();
            choices.set(ToolChoices {
                min_pause,
                ..choices.get()
            });
        }
    ));
    store();
    remove.connect_active_notify({
        let store = Rc::clone(&store);
        move |_| store()
    });
    length.connect_selected_notify(move |_| store());
    list(&[remove.upcast_ref(), length.upcast_ref()])
}

/// `rows` in one boxed list.
fn list(rows: &[&gtk::Widget]) -> gtk::Widget {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    for row in rows {
        list.append(*row);
    }
    list.upcast()
}
