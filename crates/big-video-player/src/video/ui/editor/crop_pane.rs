//! The crop in numbers and shapes, beside its frame over the picture.

use adw::prelude::*;
use big_relm4_components::input::spin_row;
use gtk::glib;

use super::Input;
use super::crop::{Grip, Seen};
use super::side::{boxed_list, column, heading, size_text, undo_from_number};
use crate::i18n::i18n;
use crate::video::ui::video_shell::edits::Rectangle;

/// The shapes, by the name the choice has and how much wider than tall they
/// are. The first is any.
const SHAPES: [(&str, Option<f64>); 5] = [
    ("free", None),
    ("16:9", Some(16.0 / 9.0)),
    ("9:16", Some(9.0 / 16.0)),
    ("1:1", Some(1.0)),
    ("4:3", Some(4.0 / 3.0)),
];

pub(super) struct CropPane {
    pub(super) root: gtk::Box,
    /// Puts all of the picture back.
    pub(super) whole: gtk::Button,
    shapes: (adw::ToggleGroup, glib::SignalHandlerId),
    borders: gtk::Button,
    /// What became of looking for the black borders.
    told: gtk::Label,
    sides: [Side; 4],
    left: gtk::Label,
}

/// How much goes from one side, in pixels.
struct Side {
    row: adw::SpinRow,
    chosen: glib::SignalHandlerId,
}

impl CropPane {
    pub(super) fn new(input: &relm4::Sender<Input>) -> Self {
        let shapes = adw::ToggleGroup::builder().homogeneous(true).build();
        for (name, _) in SHAPES {
            let label = if name == "free" {
                i18n("Free")
            } else {
                name.to_owned()
            };
            shapes.add(adw::Toggle::builder().name(name).label(label).build());
        }
        shapes.update_property(&[gtk::accessible::Property::Label(&i18n("Proportions"))]);
        let chosen = shapes.connect_active_name_notify({
            let input = input.clone();
            move |shapes| {
                let chosen = shapes.active_name();
                let shape = SHAPES
                    .iter()
                    .find(|(name, _)| chosen.as_deref() == Some(*name));
                let _ = input.send(Input::Shape(shape.and_then(|(_, ratio)| *ratio)));
            }
        });
        let borders = gtk::Button::with_label(&i18n("Remove Black Borders"));
        borders.connect_clicked({
            let input = input.clone();
            move |_| _ = input.send(Input::FindBorders)
        });
        let told = line();
        told.set_visible(false);
        let sides = [
            (i18n("Top"), Grip::TOP),
            (i18n("Bottom"), Grip::BOTTOM),
            (i18n("Left"), Grip::LEFT),
            (i18n("Right"), Grip::RIGHT),
        ]
        .map(|(title, grip)| {
            let row = spin_row::with_range(0.0, 0.0, 2.0);
            row.set_title(&title);
            undo_from_number(&row, input);
            let input = input.clone();
            let chosen = row.connect_value_notify(move |row| {
                let _ = input.send(Input::CropSide(grip, row.value() as i64));
            });
            Side { row, chosen }
        });
        let list = boxed_list(&sides.each_ref().map(|side| side.row.upcast_ref()));
        let left = line();
        let whole = gtk::Button::with_label(&i18n("Whole Picture"));
        whole.connect_clicked({
            let input = input.clone();
            move |_| _ = input.send(Input::UncropPicture)
        });
        let root = column(&[
            heading(&i18n("Proportions")).upcast_ref(),
            shapes.upcast_ref(),
            borders.upcast_ref(),
            told.upcast_ref(),
            list.upcast_ref(),
            left.upcast_ref(),
        ]);
        Self {
            root,
            whole,
            shapes: (shapes, chosen),
            borders,
            told,
            sides,
            left,
        }
    }

    /// Show that `shown` of the picture `seen` stays, in the shape `ratio`.
    pub(super) fn show(&self, seen: Seen, shown: Rectangle, ratio: Option<f64>) {
        let (shapes, chosen) = &self.shapes;
        let shape = SHAPES.iter().find(|(_, of)| *of == ratio);
        shapes.block_signal(chosen);
        shapes.set_active_name(shape.map(|(name, _)| *name));
        shapes.unblock_signal(chosen);
        let (all_across, all_down) = seen.size;
        let [left, top, across, down] = shown;
        let taken = [top, all_down - top - down, left, all_across - left - across];
        for ((side, taken), all) in self
            .sides
            .iter()
            .zip(taken)
            .zip([all_down, all_down, all_across, all_across])
        {
            side.row.block_signal(&side.chosen);
            side.row.adjustment().set_upper(all as f64);
            side.row.set_value(taken as f64);
            side.row.unblock_signal(&side.chosen);
        }
        let told = i18n("The new picture has {size} pixels");
        self.left
            .set_label(&told.replace("{size}", &size_text(across, down)));
        self.whole.set_sensitive(shown != seen.whole());
    }

    /// Say `told` of the black borders, which can be looked for unless they
    /// are being looked for.
    pub(super) fn tell_borders(&self, told: &str, is_looking: bool) {
        self.told.set_label(told);
        self.told.set_visible(!told.is_empty());
        self.borders.set_sensitive(!is_looking);
    }
}

fn line() -> gtk::Label {
    gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dimmed", "numeric"])
        .build()
}
