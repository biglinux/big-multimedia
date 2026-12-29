//! The crop in numbers and shapes, beside its frame over the picture.

use std::sync::Arc;

use adw::prelude::*;
use big_media_convert::{Cancel, Crop, Error, VideoSource};
use big_media_data::i18n::i18n;
use big_relm4_components::input::spin_row;
use big_relm4_components::task::spawn_blocking_result;
use gtk::glib;

use super::crop::{Grip, Seen};
use super::side::{
    boxed_list, choice, chosen, column, heading, quietly, size_text, undo_from_number,
};
use super::{Editor, Input};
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
        let title = i18n("Proportions");
        let labels = SHAPES.map(|(name, _)| {
            if name == "free" {
                i18n("Free")
            } else {
                name.to_owned()
            }
        });
        let shapes = choice(&title, SHAPES.map(|(name, _)| name), labels);
        let shaped = shapes.connect_active_name_notify({
            let input = input.clone();
            move |shapes| _ = input.send(Input::Shape(chosen(shapes, SHAPES).flatten()))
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
            heading(&title).upcast_ref(),
            shapes.upcast_ref(),
            borders.upcast_ref(),
            told.upcast_ref(),
            list.upcast_ref(),
            left.upcast_ref(),
        ]);
        Self {
            root,
            whole,
            shapes: (shapes, shaped),
            borders,
            told,
            sides,
            left,
        }
    }

    /// Show that `shown` of the picture `seen` stays, in the shape `ratio`.
    pub(super) fn show(&self, seen: Seen, shown: Rectangle, ratio: Option<f64>) {
        let (shapes, shaped) = &self.shapes;
        let shape = SHAPES.iter().find(|(_, of)| *of == ratio);
        quietly(shapes, shaped, |shapes| {
            shapes.set_active_name(shape.map(|(name, _)| *name));
        });
        let (all_across, all_down) = seen.size;
        let [left, top, across, down] = shown;
        let taken = [top, all_down - top - down, left, all_across - left - across];
        for ((side, taken), all) in self
            .sides
            .iter()
            .zip(taken)
            .zip([all_down, all_down, all_across, all_across])
        {
            quietly(&side.row, &side.chosen, |row| {
                row.adjustment().set_upper(all as f64);
                row.set_value(taken as f64);
            });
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

impl Editor {
    pub(super) fn crop(&mut self, message: Input) {
        let edits = self.marking.marks.edits();
        let Some(seen) = self.picture.seen(&edits) else {
            return;
        };
        let inside = seen.shown(edits.crop);
        match message {
            Input::Shape(ratio) => {
                self.ratio = ratio;
                let shaped =
                    ratio.map_or(inside, |ratio| seen.shaped(ratio, inside, self.borderless));
                self.crop_to(None, seen.crop(shaped));
            }
            Input::Crop(dragged, false) => {
                if let Some(pane) = self.side.crop_pane() {
                    pane.show(seen, dragged, self.ratio);
                }
            }
            Input::Crop(dragged, true) => self.crop_to(None, seen.crop(dragged)),
            Input::CropSide(grip, taken) => {
                self.ratio = None;
                let by = seen.pull_to_leave_out(inside, grip, taken);
                let dragged = seen.dragged(inside, grip, by, None);
                self.crop_to(grip.level(), seen.crop(dragged));
            }
            Input::UncropPicture => {
                self.ratio = None;
                self.crop_to(None, None);
            }
            Input::FindBorders => self.find_borders(),
            Input::Borders(asked, found) => self.borders_found(&asked, found),
            _ => {}
        }
    }

    fn crop_to(&mut self, level: Option<&'static str>, crop: Option<Crop>) {
        self.marking.marks.edit(level, |edits| edits.crop = crop);
        self.show_edits();
    }

    fn find_borders(&mut self) {
        let Some(pane) = self.side.crop_pane() else {
            return;
        };
        pane.tell_borders(&i18n("Looking for them…"), true);
        let path = self.film.open().path.clone();
        let cancel = Arc::new(Cancel::default());
        self.looking = Some(Arc::clone(&cancel));
        let (input, asked) = (self.input.clone(), Arc::clone(&cancel));
        spawn_blocking_result(
            move || VideoSource::open(&path, &cancel)?.without_borders(&cancel),
            move |found| _ = input.send(Input::Borders(asked, found)),
        );
    }

    fn borders_found(&mut self, asked: &Arc<Cancel>, found: Result<Option<Crop>, Error>) {
        // The person left the tool, or the video, and may have asked again.
        let is_awaited = |looking: &mut Arc<Cancel>| Arc::ptr_eq(looking, asked);
        if self.looking.take_if(is_awaited).is_none() {
            return;
        }
        let told = match found {
            Ok(Some(inside)) => {
                self.ratio = None;
                self.borderless = Some(inside);
                self.crop_to(None, Some(inside));
                String::new()
            }
            Ok(None) => i18n("This video has none"),
            Err(error) => i18n("Its black borders could not be found: {problem}")
                .replace("{problem}", &error.to_string()),
        };
        if let Some(pane) = self.side.crop_pane() {
            pane.tell_borders(&told, false);
        }
    }

    pub(super) fn stop_looking(&mut self) {
        if let Some(cancel) = self.looking.take() {
            cancel.cancel();
        }
    }
}
