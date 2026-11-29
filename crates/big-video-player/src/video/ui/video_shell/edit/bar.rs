//! The edit bar above the transport in edit mode: the whole video with its
//! marked parts, the thumbnail strip, and a row with the selected part's
//! start and end, what saving does with the parts, and the part buttons.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use big_gtk_kit::tooltip;
use big_media_components::playback::cut_timeline::CutTimeline;
use big_player_ui::cut_timeline::{install_cut_timeline_draw, wire_cut_timeline_interaction};

use super::EditAction;
use super::clock::{clock_text, parse_clock};
use super::parts::{Edge, Parts, PartsMode};
use super::strip::{PartStrip, StripView};
use crate::i18n::i18n;

/// Shown in a time field while no part is selected.
const NO_TIME: &str = "–:––";

/// The width the times and choices take on one line, in sp; below it the
/// choices go under the times.
const ONE_LINE_WIDTH_SP: f64 = 760.0;

/// The width of the times above the choices, the row's narrowest.
const STACKED_MIN_WIDTH: i32 = 440;

pub(super) struct EditBar {
    pub(super) root: gtk::Box,
    overview: Overview,
    pub(super) strip: PartStrip,
    start: TimeField,
    end: TimeField,
    mode: gtk::DropDown,
    play: gtk::Button,
    unmark: gtk::Button,
    count: gtk::Label,
}

impl EditBar {
    pub(super) fn new(act: &Rc<dyn Fn(EditAction)>) -> Self {
        let overview = Overview::new(act);
        let strip = PartStrip::new(Rc::clone(act));
        let start = TimeField::new(Edge::Start, act);
        let end = TimeField::new(Edge::End, act);
        let mode = mode_drop_down(act);
        let (ends, play, unmark, count) = part_actions(act);
        let times = gtk::Box::builder().spacing(12).build();
        times.append(&start.root);
        times.append(&end.root);
        let choices = gtk::Box::builder().spacing(12).hexpand(true).build();
        choices.append(&mode);
        choices.append(&ends);
        let row = gtk::Box::builder().spacing(12).build();
        row.append(&times);
        row.append(&choices);

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .css_classes(["edit-bar"])
            .build();
        root.append(&overview.timeline);
        root.append(&strip);
        root.append(&stack_when_narrow(&row, act));
        Self {
            root,
            overview,
            strip,
            start,
            end,
            mode,
            play,
            unmark,
            count,
        }
    }

    /// Show the parts, the selected one and what saving does with them.
    pub(super) fn show(&self, parts: &Parts, mode: PartsMode, playhead: f64, fps: f64) {
        let duration = parts.duration();
        self.overview.show(parts);
        self.set_playhead(playhead);
        let selected = parts.selected();
        self.start.show(selected.map(|cut| cut.start));
        self.end.show(selected.map(|cut| cut.end));
        self.play.set_sensitive(selected.is_some());
        self.unmark.set_sensitive(selected.is_some());
        let place = parts.selected_place().filter(|(_, total)| *total > 1);
        self.count.set_visible(place.is_some());
        if let Some((current, total)) = place {
            self.count.set_label(
                &i18n("{current} of {total}")
                    .replace("{current}", &current.to_string())
                    .replace("{total}", &total.to_string()),
            );
        }
        let index = u32::from(mode == PartsMode::Remove);
        if self.mode.selected() != index {
            self.mode.set_selected(index);
        }
        self.strip.set_view(StripView {
            parts: parts.list().to_vec(),
            selected: selected.map(|cut| cut.id),
            remove: mode == PartsMode::Remove,
            playhead,
            duration,
            fps,
        });
    }

    pub(super) fn set_playhead(&self, playhead: f64) {
        self.overview.set_playhead(playhead);
        self.strip.set_playhead(playhead);
    }
}

/// The whole video as a slider over the playback position, with the marked
/// parts on it: the trim mode's cut timeline.
struct Overview {
    timeline: CutTimeline,
    parts: Rc<RefCell<Vec<(u64, f64, f64)>>>,
    fraction: Rc<Cell<f64>>,
    duration: Rc<Cell<f64>>,
}

impl Overview {
    fn new(act: &Rc<dyn Fn(EditAction)>) -> Self {
        let parts: Rc<RefCell<Vec<(u64, f64, f64)>>> = Rc::default();
        let fraction = Rc::new(Cell::new(0.0));
        let duration = Rc::new(Cell::new(0.0));
        let timeline = CutTimeline::new(&i18n("Position in the whole video"));
        install_cut_timeline_draw(
            timeline.upcast_ref(),
            &parts,
            &Rc::new(RefCell::new(None)),
            &fraction,
            &duration,
        );
        let seek = {
            let act = Rc::clone(act);
            let duration = Rc::clone(&duration);
            move |fraction| act(EditAction::Seek(fraction * duration.get()))
        };
        let moved = {
            let act = Rc::clone(act);
            move |moved: big_player_ui::cut_timeline::CutSegmentAdjustment| {
                act(EditAction::SetTimes {
                    id: moved.id,
                    start: moved.start,
                    end: moved.end,
                });
            }
        };
        wire_cut_timeline_interaction(&timeline, &parts, &duration, seek, moved);
        Self {
            timeline,
            parts,
            fraction,
            duration,
        }
    }

    fn show(&self, parts: &Parts) {
        self.duration.set(parts.duration());
        self.parts.replace(
            parts
                .list()
                .iter()
                .map(|cut| (cut.id, cut.start, cut.end))
                .collect(),
        );
    }

    fn set_playhead(&self, playhead: f64) {
        let duration = self.duration.get();
        if duration > 0.0 {
            self.fraction.set((playhead / duration).clamp(0.0, 1.0));
        }
        self.timeline.set_position(playhead, duration);
        self.timeline.queue_draw();
    }
}

/// `row` in a bin that puts its times above its choices while it is narrower
/// than the one line needs, reporting each change of height through `act`.
fn stack_when_narrow(row: &gtk::Box, act: &Rc<dyn Fn(EditAction)>) -> adw::BreakpointBin {
    let bin = adw::BreakpointBin::builder()
        .width_request(STACKED_MIN_WIDTH)
        .height_request(34)
        .child(row)
        .build();
    let breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        ONE_LINE_WIDTH_SP,
        adw::LengthUnit::Sp,
    ));
    breakpoint.add_setter(
        row,
        "orientation",
        Some(&gtk::Orientation::Vertical.to_value()),
    );
    breakpoint.connect_apply({
        let act = Rc::clone(act);
        move |_| act(EditAction::Relayout)
    });
    breakpoint.connect_unapply({
        let act = Rc::clone(act);
        move |_| act(EditAction::Relayout)
    });
    big_gtk_kit::breakpoint::add(&bin, breakpoint);
    bin
}

/// What saving does with the marked parts.
fn mode_drop_down(act: &Rc<dyn Fn(EditAction)>) -> gtk::DropDown {
    let mode = big_relm4_components::input::dropdown::named_drop_down(
        gtk::DropDown::builder()
            .model(&gtk::StringList::new(&[
                &i18n("Keep the marked parts"),
                &i18n("Remove the marked parts"),
            ]))
            .css_classes(["flat"])
            .valign(gtk::Align::Center),
        &i18n("Marked parts"),
    );
    let act = Rc::clone(act);
    mode.connect_selected_notify(move |mode| {
        act(EditAction::SetMode(if mode.selected() == 1 {
            PartsMode::Remove
        } else {
            PartsMode::Keep
        }));
    });
    mode
}

/// The selected part's buttons and its place among the parts, at the end
/// of the row.
fn part_actions(act: &Rc<dyn Fn(EditAction)>) -> (gtk::Box, gtk::Button, gtk::Button, gtk::Label) {
    let play = action_button(
        act,
        "media-playback-start-symbolic",
        &i18n("Play this part"),
        EditAction::PlayPart,
    );
    let unmark = action_button(
        act,
        "edit-clear-symbolic",
        &i18n("Unmark this part"),
        EditAction::RemovePart,
    );
    let add = action_button(
        act,
        "list-add-symbolic",
        &i18n("Mark another part here"),
        EditAction::AddPart,
    );
    let count = gtk::Label::builder()
        .css_classes(["caption", "dimmed", "numeric"])
        .visible(false)
        .build();
    let ends = gtk::Box::builder()
        .spacing(4)
        .hexpand(true)
        .halign(gtk::Align::End)
        .build();
    ends.append(&play);
    ends.append(&unmark);
    ends.append(&add);
    ends.append(&count);
    (ends, play, unmark, count)
}

fn action_button(
    act: &Rc<dyn Fn(EditAction)>,
    icon: &str,
    label: &str,
    action: EditAction,
) -> gtk::Button {
    let button = tooltip::icon_button(icon, label, &["flat", "circular"]);
    button.set_valign(gtk::Align::Center);
    let act = Rc::clone(act);
    button.connect_clicked(move |_| act(action.clone()));
    button
}

/// One end of the selected part: a frame back, the time (click to type), a
/// frame forward, and a button that marks it at the playhead.
struct TimeField {
    root: gtk::Box,
    time: gtk::EditableLabel,
    steps: gtk::Box,
    /// The text the field shows for the part, put back over a typo.
    shown: Rc<RefCell<String>>,
}

impl TimeField {
    fn new(edge: Edge, act: &Rc<dyn Fn(EditAction)>) -> Self {
        let (name, earlier, later, mark) = match edge {
            Edge::Start => (
                i18n("Start"),
                i18n("Start: one frame earlier"),
                i18n("Start: one frame later"),
                action_button(
                    act,
                    "go-first-symbolic",
                    &i18n("Mark the start here (I)"),
                    EditAction::MarkStart,
                ),
            ),
            Edge::End => (
                i18n("End"),
                i18n("End: one frame earlier"),
                i18n("End: one frame later"),
                action_button(
                    act,
                    "go-last-symbolic",
                    &i18n("Mark the end here (O)"),
                    EditAction::MarkEnd,
                ),
            ),
        };
        let shown = Rc::new(RefCell::new(NO_TIME.to_owned()));
        let time = time_label(edge, &name, &shown, act);
        let step = |icon: &str, label: &str, frames: i64| {
            let button = tooltip::icon_button(icon, label, &["image-button"]);
            let act = Rc::clone(act);
            button.connect_clicked(move |_| act(EditAction::StepEdge { edge, frames }));
            button
        };
        let steps = gtk::Box::builder().css_classes(["linked"]).build();
        steps.append(&step("go-previous-symbolic", &earlier, -1));
        steps.append(&time);
        steps.append(&step("go-next-symbolic", &later, 1));
        let root = gtk::Box::builder().spacing(6).build();
        root.append(
            &gtk::Label::builder()
                .label(&name)
                .css_classes(["caption", "dimmed"])
                .build(),
        );
        root.append(&steps);
        root.append(&mark);
        Self {
            root,
            time,
            steps,
            shown,
        }
    }

    fn show(&self, time: Option<f64>) {
        let text = time.map_or_else(|| NO_TIME.to_owned(), clock_text);
        self.steps.set_sensitive(time.is_some());
        if !self.time.is_editing() {
            self.time.set_text(&text);
        }
        self.shown.replace(text);
    }
}

/// The time of `edge`, named `name`: a click or Enter edits it, and a typed
/// time that does not read gives way to the `shown` one.
fn time_label(
    edge: Edge,
    name: &str,
    shown: &Rc<RefCell<String>>,
    act: &Rc<dyn Fn(EditAction)>,
) -> gtk::EditableLabel {
    let time = gtk::EditableLabel::builder()
        .text(NO_TIME)
        .css_classes(["numeric"])
        .valign(gtk::Align::Center)
        .build();
    time.set_width_chars(7);
    // GtkText asks for its own wide natural width otherwise.
    time.set_max_width_chars(7);
    time.set_alignment(0.5);
    tooltip::name_control(&time, name);
    let act = Rc::clone(act);
    let shown = Rc::clone(shown);
    time.connect_editing_notify(move |time| {
        if time.is_editing() {
            return;
        }
        match parse_clock(&time.text()) {
            Some(seconds) => act(EditAction::TypeEdge {
                edge,
                time: seconds,
            }),
            None => time.set_text(&shown.borrow()),
        }
    });
    time
}
