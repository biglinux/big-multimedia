//! Where a box is and how large, in numbers.

use adw::prelude::*;
use big_relm4_components::input::spin_row;
use gtk::glib;

use super::Input;
use super::box_layer::Part;
use super::side::{boxed_list, quietly, undo_from_number};
use crate::i18n::i18n;

pub(super) struct ExactPlace {
    pub(super) root: gtk::ListBox,
    row: adw::ExpanderRow,
    /// In the order of [`Part`].
    sides: [(adw::SpinRow, glib::SignalHandlerId); 4],
}

impl ExactPlace {
    /// `act` puts this side of a [`Part`] at so much of the picture.
    pub(super) fn new(input: &relm4::Sender<Input>, act: fn(usize, f64) -> Input) -> Self {
        let titles = [i18n("Left"), i18n("Top"), i18n("Width"), i18n("Height")];
        let mut side = 0..;
        let sides = titles.map(|title| {
            let row = spin_row::with_range(0.0, 100.0, 1.0);
            row.set_title(&title);
            undo_from_number(&row, input);
            let (input, side) = (input.clone(), side.next().unwrap_or_default());
            let told = row.connect_value_notify(move |row| {
                let _ = input.send(act(side, row.value() / 100.0));
            });
            (row, told)
        });
        let row = adw::ExpanderRow::builder()
            .title(i18n("Exact Place and Size"))
            .subtitle(i18n("In percent of the picture"))
            .build();
        for (side, _) in &sides {
            row.add_row(side);
        }
        Self {
            root: boxed_list(&[row.upcast_ref()]),
            row,
            sides,
        }
    }

    /// Show `part`, if the box is in sight.
    pub(super) fn show(&self, part: Option<Part>) {
        self.row.set_sensitive(part.is_some());
        for ((row, told), side) in self.sides.iter().zip(part.into_iter().flatten()) {
            quietly(row, told, |row| row.set_value((side * 100.0).round()));
        }
    }
}
