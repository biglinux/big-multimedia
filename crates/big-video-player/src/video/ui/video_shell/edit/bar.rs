//! The edit bar above the transport in edit mode: the whole video with its
//! marked parts, the thumbnail strip, and a row with the selected part's
//! start and end, what saving does with the parts, and the part buttons.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use big_gtk_kit::tooltip;
use big_media_components::time::playback_time;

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

/// Between the times and the choices, side by side or stacked.
const ROW_SPACING: i32 = 12;

/// The edit rows' inset in the controls bar, which lines their edges up
/// with the icons of the transport buttons below.
const ROW_INSET: i32 = 8;

/// The whole-video bar's height: its marks stand a little above and below
/// the seek trough.
const OVERVIEW_HEIGHT: i32 = 18;

/// The whole-video bar is a strip of parts without frames over the app's seek
/// slider: each part a rounded band in the strip's part color, the selected
/// one deeper.
const OVERVIEW_CSS: &str = "
part-strip.overview { background: none; border-radius: 0; }
part-strip.overview > scale { padding: 0; }
part-strip.overview > scale > trough { margin: 0; }
part-strip.overview > part {
  border: none;
  box-shadow: none;
  border-radius: 9px;
  background-color: alpha(var(--accent-bg-color), 0.3);
}
part-strip.overview > part.selected { background-color: alpha(var(--accent-bg-color), 0.5); }
part-strip.overview.remove > part { background-color: alpha(var(--destructive-bg-color), 0.3); }
part-strip.overview.remove > part.selected {
  background-color: alpha(var(--destructive-bg-color), 0.5);
}
";

pub(super) struct EditBar {
    pub(super) root: gtk::Box,
    overview: Overview,
    pub(super) strip: PartStrip,
    /// The strip and the times row, which give a tool's card their room in a
    /// short window.
    fold: gtk::Revealer,
    rows: gtk::Box,
    start: TimeField,
    end: TimeField,
    mode: gtk::DropDown,
    play: gtk::Button,
    unmark: gtk::Button,
    count: gtk::Label,
    /// The times and the choices, on one line or stacked.
    row: adw::BreakpointBin,
    times: gtk::Box,
    choices: gtk::Box,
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
        let row = stack_when_narrow(&times, &choices);

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .margin_start(ROW_INSET)
            .margin_end(ROW_INSET)
            .css_classes(["edit-bar"])
            .build();
        let rows = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .build();
        rows.append(&strip);
        rows.append(&row);
        let fold = gtk::Revealer::builder()
            .reveal_child(true)
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(150)
            .child(&rows)
            .build();
        root.append(&overview.root);
        root.append(&fold);
        Self {
            root,
            overview,
            strip,
            fold,
            rows,
            start,
            end,
            mode,
            play,
            unmark,
            count,
            row,
            times,
            choices,
        }
    }

    /// Before the bar shows, give the row the height it takes at the width
    /// the bar has in the controls bar: the breakpoint stacks the row only
    /// once the bar has that width, after it was allocated the one line's
    /// height.
    pub(super) fn fit_row_height(&self) {
        let width = self.root.parent().map_or(0, |bar| bar.width()) - 2 * ROW_INSET;
        let one_line = adw::LengthUnit::Sp.to_px(ONE_LINE_WIDTH_SP, Some(&self.root.settings()));
        let stacked = f64::from(width) <= one_line;
        self.row
            .set_height_request(row_height(&self.times, &self.choices, stacked));
    }

    /// Hide the strip and the times row for a tool's card, or show them.
    pub(super) fn fold(&self, folded: bool) {
        self.fold.set_reveal_child(!folded);
    }

    /// The pixels the folded rows leave to the card, fewer while they slide.
    pub(super) fn folded_height(&self) -> i32 {
        let (_, rows, _, _) = self.rows.measure(gtk::Orientation::Vertical, -1);
        let (_, shown, _, _) = self.fold.measure(gtk::Orientation::Vertical, -1);
        rows - shown
    }

    /// Show the parts, the selected one and what saving does with them.
    pub(super) fn show(&self, parts: &Parts, mode: PartsMode, playhead: f64, fps: f64) {
        let duration = parts.duration();
        let selected = parts.selected();
        self.overview
            .show(parts, selected.map(|cut| cut.id), mode == PartsMode::Remove);
        self.set_playhead(playhead);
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

/// The whole video: the app's seek slider, where a click anywhere seeks, and
/// over it the marked parts in the thumbnail strip's own part style.
struct Overview {
    root: gtk::Overlay,
    scale: gtk::Scale,
    /// Each part's mark with the part's start and end, in seconds.
    marks: Rc<RefCell<Vec<(gtk::Widget, f64, f64)>>>,
    /// Set while the playhead moves the slider, so it is not taken for a seek.
    syncing: Rc<Cell<bool>>,
    /// The whole second the slider last told assistive technology.
    spoken_second: Cell<i64>,
}

impl Overview {
    fn new(act: &Rc<dyn Fn(EditAction)>) -> Self {
        let scale = big_gtk_kit::slider::build(
            gtk::Scale::builder()
                .adjustment(&gtk::Adjustment::new(0.0, 0.0, 1.0, 1.0, 10.0, 0.0))
                .draw_value(false)
                .hexpand(true)
                .valign(gtk::Align::Center)
                .css_classes(["seek-scale"]),
        );
        scale.update_property(&[gtk::accessible::Property::Label(&i18n(
            "Position in the whole video",
        ))]);
        big_gtk_kit::css::install(OVERVIEW_CSS, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        let root = gtk::Overlay::builder()
            .css_name("part-strip")
            .css_classes(["overview"])
            .height_request(OVERVIEW_HEIGHT)
            .child(&scale)
            .build();
        let marks: Rc<RefCell<Vec<(gtk::Widget, f64, f64)>>> = Rc::default();
        root.connect_get_child_position({
            let (marks, scale) = (Rc::clone(&marks), scale.downgrade());
            move |overlay, child| {
                let scale = scale.upgrade()?;
                let marks = marks.borrow();
                let (_, start, end) = marks.iter().find(|(mark, _, _)| mark == child)?;
                let (x0, x1) = (slider_x(&scale, *start), slider_x(&scale, *end));
                Some(gtk::gdk::Rectangle::new(
                    x0,
                    0,
                    (x1 - x0).max(2),
                    overlay.height(),
                ))
            }
        });
        let syncing = Rc::new(Cell::new(false));
        scale.connect_value_changed({
            let (act, syncing) = (Rc::clone(act), Rc::clone(&syncing));
            move |scale| {
                if !syncing.get() {
                    act(EditAction::Seek(scale.value()));
                }
            }
        });
        Self {
            root,
            scale,
            marks,
            syncing,
            spoken_second: Cell::new(-1),
        }
    }

    fn show(&self, parts: &Parts, selected: Option<u64>, remove: bool) {
        let adjustment = self.scale.adjustment();
        let upper = parts.duration().max(1.0);
        if adjustment.upper() != upper {
            self.syncing.set(true);
            adjustment.set_upper(upper);
            self.syncing.set(false);
        }
        if remove {
            self.root.add_css_class("remove");
        } else {
            self.root.remove_css_class("remove");
        }
        let mut marks = self.marks.borrow_mut();
        while marks.len() > parts.list().len() {
            if let Some((mark, _, _)) = marks.pop() {
                self.root.remove_overlay(&mark);
            }
        }
        while marks.len() < parts.list().len() {
            let mark: gtk::Widget = gtk::Box::builder()
                .css_name("part")
                .can_target(false)
                .accessible_role(gtk::AccessibleRole::Presentation)
                .build()
                .upcast();
            self.root.add_overlay(&mark);
            marks.push((mark, 0.0, 0.0));
        }
        for ((mark, start, end), part) in marks.iter_mut().zip(parts.list()) {
            (*start, *end) = (part.start, part.end);
            if selected == Some(part.id) {
                mark.add_css_class("selected");
            } else {
                mark.remove_css_class("selected");
            }
        }
        drop(marks);
        self.root.queue_allocate();
    }

    fn set_playhead(&self, playhead: f64) {
        self.syncing.set(true);
        self.scale.set_value(playhead);
        self.syncing.set(false);
        let second = playhead as i64;
        if self.spoken_second.replace(second) != second {
            self.scale
                .update_property(&[gtk::accessible::Property::ValueText(&playback_time(
                    second as f64,
                ))]);
        }
    }
}

/// Where the knob of `scale` stands at `time`: it moves inside the trough, so
/// the ends of the video lie half a knob in from the trough's ends.
fn slider_x(scale: &gtk::Scale, time: f64) -> i32 {
    let trough = scale.range_rect();
    let (knob_start, knob_end) = scale.slider_range();
    let knob = knob_end - knob_start;
    let fraction = (time / scale.adjustment().upper()).clamp(0.0, 1.0);
    trough.x() + knob / 2 + (fraction * f64::from(trough.width() - knob)).round() as i32
}

/// `times` and `choices` on one line, in a bin that puts the times above the
/// choices while it is narrower than the line needs.
fn stack_when_narrow(times: &gtk::Box, choices: &gtk::Box) -> adw::BreakpointBin {
    let row = gtk::Box::builder().spacing(ROW_SPACING).build();
    row.append(times);
    row.append(choices);
    let bin = adw::BreakpointBin::builder()
        .width_request(STACKED_MIN_WIDTH)
        .height_request(row_height(times, choices, false))
        .child(&row)
        .build();
    let breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        ONE_LINE_WIDTH_SP,
        adw::LengthUnit::Sp,
    ));
    breakpoint.add_setter(
        &row,
        "orientation",
        Some(&gtk::Orientation::Vertical.to_value()),
    );
    // The bin takes none of its child's height: each layout asks for its own.
    for stacked in [true, false] {
        let (bin, times, choices) = (bin.downgrade(), times.downgrade(), choices.downgrade());
        let fit = move |_: &adw::Breakpoint| {
            if let (Some(bin), Some(times), Some(choices)) =
                (bin.upgrade(), times.upgrade(), choices.upgrade())
            {
                bin.set_height_request(row_height(&times, &choices, stacked));
            }
        };
        if stacked {
            breakpoint.connect_apply(fit);
        } else {
            breakpoint.connect_unapply(fit);
        }
    }
    big_gtk_kit::breakpoint::add(&bin, breakpoint);
    bin
}

/// The least height of the row of `times` and `choices`, stacked or not.
fn row_height(times: &gtk::Box, choices: &gtk::Box, stacked: bool) -> i32 {
    let (times, _, _, _) = times.measure(gtk::Orientation::Vertical, -1);
    let (choices, _, _, _) = choices.measure(gtk::Orientation::Vertical, -1);
    if stacked {
        times + ROW_SPACING + choices
    } else {
        times.max(choices)
    }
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
    // Its default generic role takes no name; a text box is read with its time.
    let time = gtk::EditableLabel::builder()
        .text(NO_TIME)
        .css_classes(["numeric"])
        .valign(gtk::Align::Center)
        .accessible_role(gtk::AccessibleRole::TextBox)
        .build();
    time.set_width_chars(7);
    // GtkText asks for its own wide natural width otherwise.
    time.set_max_width_chars(7);
    time.set_alignment(0.5);
    tooltip::name_control(&time, name);
    time.update_property(&[gtk::accessible::Property::Description(&i18n(
        "Press Enter to type a time",
    ))]);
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
