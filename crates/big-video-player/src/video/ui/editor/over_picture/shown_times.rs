//! When something added to the video begins, and when it is over.

use big_media_data::i18n::i18n;
use gtk::prelude::*;

use super::overlay_selection::{Grasp, LaidAct};
use crate::video::ui::editor::Input;
use crate::video::ui::editor::tools::side::column;
use crate::video::ui::video_shell::cutting::CutAction;
use crate::video::ui::video_shell::cutting::time_entry::TimeEntry;

/// Both ends of that time, in the seconds that a person is told.
pub struct ShownTimes {
    pub root: gtk::Box,
    ends: [TimeEntry; 2],
}

impl ShownTimes {
    /// Of the chosen one of what lies over the picture.
    pub fn new(input: &relm4::Sender<Input>) -> Self {
        let from = |second| Input::Laid(LaidAct::Time(Grasp::Start, second));
        let until = |second| Input::Laid(LaidAct::Time(Grasp::Stop, second));
        Self::named(
            input,
            [(i18n("Appears"), from), (i18n("Disappears"), until)],
        )
    }

    /// The same, with a name for each end.
    pub fn named(input: &relm4::Sender<Input>, ends: [(String, fn(f64) -> Input); 2]) -> Self {
        let root = gtk::Box::builder().spacing(12).homogeneous(true).build();
        let ends = ends.map(|(name, act)| {
            let (end, time) = time_field(&name, input, act);
            root.append(&end);
            time
        });
        Self { root, ends }
    }

    pub fn show(&self, (from, until): (f64, f64)) {
        for (end, second) in self.ends.iter().zip([from, until]) {
            end.show(second);
        }
    }
}

/// A time under its `name`, which a person types or steps through.
pub fn time_field(
    name: &str,
    input: &relm4::Sender<Input>,
    act: fn(f64) -> Input,
) -> (gtk::Box, TimeEntry) {
    let label = gtk::Label::builder()
        .label(name)
        .xalign(0.0)
        .css_classes(["heading"])
        .build();
    let time = TimeEntry::new(
        name,
        {
            let input = input.clone();
            move |action: CutAction| _ = input.send(Input::Cut(action))
        },
        {
            let input = input.clone();
            move |second| _ = input.send(act(second))
        },
    );
    time.entry.set_width_chars(6);
    time.entry.set_hexpand(true);
    let steps = gtk::Box::builder().css_classes(["linked"]).build();
    let step = |icon: &str, told: String, by: f64| {
        let told = told.replace("{name}", name);
        let button = big_gtk_kit::tooltip::icon_button(icon, &told, &["image-button"]);
        let (input, time) = (input.clone(), time.clone());
        button.connect_clicked(move |_| {
            if let Some(second) = time.second() {
                let _ = input.send(act((second + by).max(0.0)));
            }
        });
        button
    };
    steps.append(&step(
        "go-previous-symbolic",
        i18n("{name}: one second before"),
        -1.0,
    ));
    steps.append(&time.entry);
    steps.append(&step(
        "go-next-symbolic",
        i18n("{name}: one second after"),
        1.0,
    ));
    (column(&[label.upcast_ref(), steps.upcast_ref()]), time)
}
