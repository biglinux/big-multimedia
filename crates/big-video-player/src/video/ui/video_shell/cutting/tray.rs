//! What takes the controls' place while cutting. Three rows: what the marks
//! mean and what comes of them, the strip of the whole video, and the next
//! step. Adjusting an edge and showing the result change the outer rows.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use big_gtk_kit::focus::holds_focus;
use big_gtk_kit::tooltip;
use big_media_components::key_answer::KeyAnswer;
use big_media_components::playback::set_play_pause;
use big_media_components::time::playback_time;

use super::super::menus::keep_focus_off_clicks;
use super::CutAction;
use super::clock::{clock_text, keep_left_to_right};
use super::closer::{Closer, CloserView};
use super::edge_control::EdgeStep;
use super::marks::{Marks, Outcome};
use super::parts::{Edge, PartsMode};
use super::pictures::Changed;
use super::reel::{Reel, ReelView};
use super::time_entry::{TIME_CHARS, TimeEntry};
use crate::i18n::{i18n, ni18n};

const ROW_SPACING: i32 = 12;
/// The least width the tray takes with its names hidden.
const LEAST_WIDTH: i32 = 480;
/// Under this height a window has no room for both strips and the video.
const SHORT_WINDOW: i32 = 560;
/// The style classes of the step to take next. `flat` keeps a desktop theme's
/// relief off its light background, where dark words read.
const MARK_BUTTON: [&str; 2] = ["mark-button", "flat"];

/// What the person is doing with the marks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::video::ui) enum Doing {
    #[default]
    Marking,
    /// Placing this end of the chosen part.
    Adjusting(Edge),
    /// Watching the new video.
    Watching,
}

/// The names beside icons: all of them, or, where one does not fit, none.
#[derive(Default)]
struct Names(Vec<gtk::Label>);

pub(in crate::video::ui) struct Tray {
    pub(in crate::video::ui) root: adw::BreakpointBin,
    rows: gtk::Box,
    strip: gtk::Box,
    pub(in crate::video::ui) reel: Reel,
    pub(in crate::video::ui) closer: Closer,
    top: gtk::Stack,
    bottom: gtk::Stack,
    length_labels: [gtk::Label; 2],
    marking: MarkingRow,
    chosen: ChosenPart,
    adjusting: AdjustingRow,
    watching: WatchingRow,
    names: Names,
    /// Without the names, and without the steps of a frame too.
    narrow: [adw::Breakpoint; 2],
    /// The video marked is one of several put together.
    is_one_of_several: Cell<bool>,
    /// Set while the tray shows the shell's state, so nothing is asked again.
    is_syncing: Rc<Cell<bool>>,
    /// The time last written, in tenths.
    shown_tenths: Cell<i64>,
    key_answer: KeyAnswer,
}

/// The words and buttons over the strip while marking, and the step under it.
struct MarkingRow {
    mode: adw::ToggleGroup,
    title: gtk::Label,
    subtitle: gtk::Label,
    undo: gtk::Button,
    redo: gtk::Button,
    watch: gtk::Button,
    time: gtk::Label,
    play: gtk::Button,
    /// A frame back and one ahead.
    frames: [gtk::Button; 2],
    step: gtk::Button,
    give_up: gtk::Button,
}

/// What can be done with the chosen part.
struct ChosenPart {
    root: gtk::Box,
    title: gtk::Label,
    play: gtk::Button,
    unmark: gtk::Button,
}

struct AdjustingRow {
    title: gtk::Label,
    edge: adw::ToggleGroup,
    time: TimeEntry,
    play: gtk::Button,
}

struct WatchingRow {
    title: gtk::Label,
    subtitle: gtk::Label,
    play: gtk::Button,
    previous: gtk::Button,
    next: gtk::Button,
}

type Act = Rc<dyn Fn(CutAction)>;

impl Tray {
    pub(super) fn new(act: &Act) -> Self {
        let mut names = Names::default();
        let is_syncing = Rc::new(Cell::new(false));
        let reel = Reel::new(act);
        let closer = Closer::new(act);
        closer.set_visible(false);

        let (marking_top, marking_bottom, marking, chosen) =
            marking_rows(act, &mut names, &is_syncing);
        let (adjusting_top, steps, adjusting) = adjusting_row(act, &is_syncing);
        let (watching_top, watching_bottom, watching) = watching_rows(act, &mut names);
        let hint = gtk::Label::builder()
            .label(i18n(
                "Drag the enlarged pictures until the cut falls on the colored line",
            ))
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .hexpand(true)
            .build();
        let under_closer = gtk::Box::builder().halign(gtk::Align::Center).build();
        under_closer.append(&hint);
        let top = stack(&[
            ("marking", marking_top.upcast_ref()),
            ("adjusting", adjusting_top.upcast_ref()),
            ("watching", watching_top.upcast_ref()),
        ]);
        let bottom = stack(&[
            ("marking", marking_bottom.upcast_ref()),
            ("adjusting", under_closer.upcast_ref()),
            ("watching", watching_bottom.upcast_ref()),
        ]);

        let length_labels = [(); 2].map(|()| {
            gtk::Label::builder()
                .css_classes(["numeric", "time-label"])
                .build()
        });
        length_labels[0].set_label(&playback_time(0.0));
        let strip = gtk::Box::builder().spacing(8).build();
        strip.append(&length_labels[0]);
        strip.append(&reel);
        strip.append(&length_labels[1]);
        keep_left_to_right(&strip);

        let rows = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(ROW_SPACING)
            .build();
        rows.append(&top);
        rows.append(&closer);
        rows.append(&strip);
        rows.append(&bottom);
        let root = adw::BreakpointBin::builder()
            .css_classes(["cut-tray"])
            .width_request(LEAST_WIDTH)
            .height_request(36)
            .visible(false)
            .child(&rows)
            .build();
        // Their conditions are measured once the tray is styled.
        let narrow = [(); 2].map(|()| {
            let narrow = adw::Breakpoint::new(max_width(LEAST_WIDTH));
            for name in &names.0 {
                narrow.add_setter(name, "visible", Some(&false.to_value()));
            }
            // With no room for them in one row, the steps take the hint's place.
            for is_narrow in [true, false] {
                let (row, steps) = (adjusting_top.downgrade(), steps.clone());
                let (below, hint) = (under_closer.downgrade(), hint.downgrade());
                let place = move |_: &adw::Breakpoint| {
                    let (Some(row), Some(below), Some(hint)) =
                        (row.upgrade(), below.upgrade(), hint.upgrade())
                    else {
                        return;
                    };
                    if is_narrow {
                        row.set_center_widget(gtk::Widget::NONE);
                        below.append(&steps);
                    } else {
                        below.remove(&steps);
                        row.set_center_widget(Some(&steps));
                    }
                    hint.set_visible(!is_narrow);
                };
                if is_narrow {
                    narrow.connect_apply(place);
                } else {
                    narrow.connect_unapply(place);
                }
            }
            big_gtk_kit::breakpoint::add(&root, narrow.clone());
            narrow
        });
        for step in &marking.frames {
            narrow[1].add_setter(step, "visible", Some(&false.to_value()));
        }
        keep_focus_off_clicks(root.upcast_ref());
        Self {
            root,
            rows,
            strip,
            reel,
            closer,
            top,
            bottom,
            length_labels,
            marking,
            chosen,
            adjusting,
            watching,
            names,
            narrow,
            is_one_of_several: Cell::new(false),
            is_syncing,
            shown_tenths: Cell::new(-1),
            key_answer: KeyAnswer::default(),
        }
    }

    /// Leave undoing and redoing to other buttons of the window.
    pub(in crate::video::ui) fn hide_steps_back(&self) {
        for button in [&self.marking.undo, &self.marking.redo] {
            button.set_visible(false);
        }
    }

    /// Tell what stays of this video, one of several the new one is made of.
    pub(in crate::video::ui) fn set_one_of_several(&self, is_one: bool) {
        self.is_one_of_several.set(is_one);
    }

    /// Hide `widget` too where the names have no room.
    pub(super) fn hide_with_names(&self, widget: &adw::WindowTitle) {
        for narrow in &self.narrow {
            narrow.add_setter(widget, "visible", Some(&false.to_value()));
        }
    }

    /// Hide the names beside icons under the width all of them need, in this
    /// language and at this text size, and the steps of a frame, which are keys
    /// too, under what is needed then.
    pub(in crate::video::ui) fn measure_names(&self) {
        if !self.names.0.iter().all(gtk::Label::get_visible) {
            return;
        }
        // With all a marked part brings, or the names would go as it is made.
        let brought: [&gtk::Widget; 2] = [
            self.chosen.root.upcast_ref(),
            self.marking.watch.upcast_ref(),
        ];
        let were_visible = brought.map(gtk::Widget::get_visible);
        for widget in brought {
            widget.set_visible(true);
        }
        let needed = [true, false].map(|with_names| {
            for name in &self.names.0 {
                name.set_visible(with_names);
            }
            self.rows.measure(gtk::Orientation::Horizontal, -1).0
        });
        for name in &self.names.0 {
            name.set_visible(true);
        }
        for (widget, was_visible) in brought.into_iter().zip(were_visible) {
            widget.set_visible(was_visible);
        }
        for (narrow, needed) in self.narrow.iter().zip(needed) {
            narrow.set_condition(Some(&max_width(needed - 1)));
        }
    }

    /// Show the marks of this video and what is being done with them.
    pub(super) fn show(&self, marks: &Marks, doing: Doing, position: f64) {
        self.is_syncing.set(true);
        let parts = marks.parts();
        let chosen = parts.selected();
        let outcome = marks.outcome();
        let page = match doing {
            Doing::Marking => "marking",
            Doing::Adjusting(_) => "adjusting",
            Doing::Watching => "watching",
        };
        self.top.set_visible_child_name(page);
        self.bottom.set_visible_child_name(page);
        self.length_labels[1].set_label(&playback_time(parts.duration()));
        if let Some(news) = self
            .marking
            .show(marks, outcome.as_ref(), self.is_one_of_several.get())
            && doing == Doing::Marking
            && self.root.is_mapped()
        {
            self.key_answer.say(&self.root, &news);
        }
        let number = chosen.and_then(|chosen| {
            let index = parts.list().iter().position(|part| part.id == chosen.id)?;
            Some(index + 1)
        });
        self.chosen
            .show(number.filter(|_| parts.pending().is_none()));

        let mut held = None;
        if let (Doing::Adjusting(edge), Some(part), Some(number)) = (doing, chosen, number) {
            held = Some((part.id, edge));
            let time = match edge {
                Edge::Start => part.start,
                Edge::End => part.end,
            };
            self.adjusting.show(number, edge, time);
            self.closer.show_view(CloserView {
                id: part.id,
                edge,
                number,
                time,
                leaving: marks.leaving(),
                duration: parts.duration(),
            });
        }
        self.closer.set_visible(held.is_some());
        self.reel.show_view(ReelView {
            parts: parts.list().to_vec(),
            chosen: chosen.map(|part| part.id),
            held,
            pending: parts.pending(),
            leaving: marks.leaving(),
            duration: parts.duration(),
        });
        self.is_syncing.set(false);
        self.shown_tenths.set(-1);
        self.set_position(
            position,
            outcome.as_ref().filter(|_| doing == Doing::Watching),
        );
    }

    /// Follow playback, `watched` while the new video is shown.
    pub(super) fn set_position(&self, position: f64, watched: Option<&Outcome>) {
        self.reel.set_position(position);
        let tenths = (position * 10.0).round() as i64;
        if self.shown_tenths.replace(tenths) == tenths {
            return;
        }
        self.marking.time.set_label(&clock_text(position));
        if let Some(outcome) = watched {
            self.watching.show(outcome, position);
        }
    }

    /// Tell a screen reader what the marks come to.
    pub(super) fn tell_outcome(&self) {
        self.key_answer
            .say_rested(&self.marking.title, |title| Some(title.label().into()));
    }

    /// Tell a screen reader where a step took the playhead.
    pub(super) fn tell_time(&self) {
        if self.root.is_mapped() {
            self.key_answer
                .say_rested(&self.marking.time, |time| Some(time.label().into()));
        }
    }

    pub(in crate::video::ui) fn set_paused(&self, paused: bool) {
        for play in [&self.marking.play, &self.watching.play] {
            set_play_pause(play, paused, &i18n("Play"), &i18n("Pause"));
            // Its icon is a widget made anew.
            keep_left_to_right(play);
        }
    }

    /// Show the pictures of the video as it was changed.
    pub(in crate::video::ui) fn show_changed(&self, changed: Option<Changed>) {
        self.reel.show_changed(changed);
        self.closer.show_changed(changed);
    }

    /// The button of the next step.
    pub(in crate::video::ui) fn focus_step(&self) {
        self.marking.step.grab_focus();
    }

    /// Leave the video some room in a window `height` pixels tall: the strip
    /// goes while an edge is seen closely, unless it has the keyboard.
    pub(in crate::video::ui) fn fit(&self, doing: Doing, height: i32) {
        let is_short = height < SHORT_WINDOW && matches!(doing, Doing::Adjusting(_));
        self.strip.set_visible(!is_short || holds_focus(&self.reel));
    }

    pub(in crate::video::ui) fn has_focus(&self) -> bool {
        holds_focus(&self.root)
    }
}

impl MarkingRow {
    /// Show the marks. Returns the words that changed, the answer to a mark.
    fn show(
        &self,
        marks: &Marks,
        outcome: Option<&Outcome>,
        is_one_of_several: bool,
    ) -> Option<String> {
        let pending = marks.parts().pending();
        self.mode.set_active_name(Some(match marks.mode() {
            PartsMode::Keep => "stays",
            PartsMode::Remove => "leaves",
        }));
        let (title, subtitle) = words(marks, outcome, is_one_of_several);
        let news = [(&self.title, title), (&self.subtitle, subtitle)].map(|(label, words)| {
            let is_new = label.label() != words;
            label.set_label(&words);
            is_new.then_some(words)
        });
        self.undo.set_sensitive(marks.can_undo());
        self.redo.set_sensitive(marks.can_redo());
        self.watch
            .set_visible(outcome.is_some() && pending.is_none());
        self.step.set_label(&if pending.is_some() {
            i18n("Up to Here")
        } else {
            i18n("Mark From Here")
        });
        self.give_up.set_visible(pending.is_some());
        news.into_iter().flatten().next()
    }
}

/// What the marks come to, or what to do first.
fn words(marks: &Marks, outcome: Option<&Outcome>, is_one_of_several: bool) -> (String, String) {
    let parts = marks.parts();
    if let Some(start) = parts.pending() {
        return (
            i18n("Marking from {time}").replace("{time}", &clock_text(start)),
            if marks.is_too_short() {
                i18n("Too short for a part: go further ahead, then use Up to Here")
            } else {
                i18n("Watch, or click further ahead, then use Up to Here")
            },
        );
    }
    let count = parts.list().len();
    if count == 0 {
        let title = match marks.mode() {
            PartsMode::Keep => i18n("Go to where the part that stays begins"),
            PartsMode::Remove => i18n("Go to where the part that leaves begins"),
        };
        return (title, i18n("Then use Mark From Here"));
    }
    let Some(outcome) = outcome else {
        return (
            i18n("Nothing would be left"),
            i18n("The marked parts take the whole video"),
        );
    };
    let title = if is_one_of_several {
        i18n("{length} of this video will stay")
            .replace("{length}", &outcome_length(outcome.seconds()))
    } else {
        outcome_title(outcome.seconds())
    };
    (title, outcome_words(marks.mode(), count))
}

/// Tells that the new video will have these many `seconds`.
pub(super) fn outcome_title(seconds: f64) -> String {
    i18n("The new video will have {length}").replace("{length}", &outcome_length(seconds))
}

/// `seconds` as every other length on screen reads, or in tenths where that
/// would be none.
fn outcome_length(seconds: f64) -> String {
    if seconds < 1.0 {
        clock_text(seconds)
    } else {
        shown_length(seconds)
    }
}

/// Whole seconds, those that a sum of parts misses by a hair included.
fn shown_length(seconds: f64) -> String {
    playback_time(seconds + 0.05)
}

/// What the new video is made of, with `count` parts marked.
pub(super) fn outcome_words(mode: PartsMode, count: usize) -> String {
    let text = match (mode, count) {
        (PartsMode::Keep, 1) => i18n("Only the marked part"),
        (PartsMode::Keep, _) => ni18n(
            "Only the {count} part, one after the other",
            "Only the {count} parts, one after the other",
            count as u64,
        ),
        (PartsMode::Remove, 1) => i18n("Everything but the marked part"),
        (PartsMode::Remove, _) => ni18n(
            "Everything but the {count} part",
            "Everything but the {count} parts",
            count as u64,
        ),
    };
    text.replace("{count}", &count.to_string())
}

impl ChosenPart {
    fn show(&self, number: Option<usize>) {
        self.root.set_visible(number.is_some());
        if let Some(number) = number {
            let number = number.to_string();
            self.title
                .set_label(&i18n("Part {number}").replace("{number}", &number));
            tooltip::name_control(
                &self.play,
                &i18n("Play part {number}").replace("{number}", &number),
            );
            tooltip::name_control(
                &self.unmark,
                &i18n("Unmark part {number}").replace("{number}", &number),
            );
        }
    }
}

impl AdjustingRow {
    fn show(&self, number: usize, edge: Edge, time: f64) {
        self.title
            .set_label(&i18n("Part {number}").replace("{number}", &number.to_string()));
        let (name, play) = match edge {
            Edge::Start => ("start", i18n("Play From Here")),
            Edge::End => ("end", i18n("Play Up to Here")),
        };
        self.edge.set_active_name(Some(name));
        self.time.show(time);
        self.play.set_label(&play);
    }
}

impl WatchingRow {
    fn show(&self, outcome: &Outcome, position: f64) {
        self.title.set_label(
            &i18n("{time} of {length}")
                .replace("{time}", &playback_time(outcome.elapsed(position)))
                .replace("{length}", &shown_length(outcome.seconds())),
        );
        let coming = outcome.next_joint(position);
        self.subtitle.set_visible(outcome.joints() > 0);
        self.subtitle.set_label(&match coming {
            Some((number, seconds)) => i18n("Joint {number} of {count} in {seconds} s")
                .replace("{number}", &number.to_string())
                .replace("{count}", &outcome.joints().to_string())
                .replace("{seconds}", &format!("{:.0}", seconds.ceil())),
            None => i18n("No more joints ahead"),
        });
        for (button, forward) in [(&self.previous, false), (&self.next, true)] {
            button.set_visible(outcome.joints() > 0);
            button.set_sensitive(outcome.beside_joint(position, forward).is_some());
        }
    }
}

fn max_width(pixels: i32) -> adw::BreakpointCondition {
    adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        f64::from(pixels),
        adw::LengthUnit::Px,
    )
}

/// Pages of one row, all as large as the largest.
fn stack(pages: &[(&str, &gtk::Widget)]) -> gtk::Stack {
    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .build();
    for (name, page) in pages {
        stack.add_named(*page, Some(name));
    }
    stack
}

fn side(spacing: i32) -> gtk::Box {
    gtk::Box::builder()
        .spacing(spacing)
        .valign(gtk::Align::Center)
        .build()
}

fn heading() -> gtk::Label {
    gtk::Label::builder().css_classes(["heading"]).build()
}

/// A title over a line, in the middle of a row.
fn middle_words() -> (gtk::Box, gtk::Label, gtk::Label) {
    let words = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .valign(gtk::Align::Center)
        .build();
    let [title, subtitle] = ["heading", "body"].map(|class| {
        gtk::Label::builder()
            .css_classes([class])
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build()
    });
    words.append(&title);
    words.append(&subtitle);
    (words, title, subtitle)
}

fn connect(button: &gtk::Button, act: &Act, action: impl Fn() -> CutAction + 'static) {
    let act = Rc::clone(act);
    button.connect_clicked(move |_| act(action()));
}

fn icon(
    icon: &str,
    name: &str,
    act: &Act,
    action: impl Fn() -> CutAction + 'static,
) -> gtk::Button {
    let button = tooltip::icon_button(icon, name, &["image-button", "circular"]);
    button.set_valign(gtk::Align::Center);
    connect(&button, act, action);
    button
}

/// What a button says, and the word of it.
pub(in crate::video::ui) fn face(icon: &gtk::Image, name: &str) -> (gtk::Box, gtk::Label) {
    let word = gtk::Label::new(Some(name));
    let face = gtk::Box::builder()
        .spacing(6)
        .halign(gtk::Align::Center)
        .build();
    face.append(icon);
    face.append(&word);
    (face, word)
}

/// A button with an icon and a name, which goes away with the other names.
fn named(
    icon: &str,
    name: &str,
    names: &mut Names,
    act: &Act,
    action: impl Fn() -> CutAction + 'static,
) -> gtk::Button {
    let image = gtk::Image::from_icon_name(icon);
    keep_left_to_right(&image);
    let (face, word) = face(&image, name);
    names.0.push(word);
    let button = gtk::Button::builder().child(&face).build();
    tooltip::name_control(&button, name);
    connect(&button, act, action);
    button
}

fn worded(name: &str, act: &Act, action: impl Fn() -> CutAction + 'static) -> gtk::Button {
    let button = gtk::Button::with_label(name);
    connect(&button, act, action);
    button
}

fn play_button(act: &Act) -> gtk::Button {
    let play = icon("media-playback-start-symbolic", &i18n("Play"), act, || {
        CutAction::TogglePlay
    });
    play.add_css_class("cut-play");
    play
}

/// A choice between two words that tells `chosen` the name picked.
fn choice(
    label: &str,
    words: [(&str, String); 2],
    is_syncing: &Rc<Cell<bool>>,
    chosen: impl Fn(&str) + 'static,
) -> adw::ToggleGroup {
    let group = adw::ToggleGroup::builder()
        .valign(gtk::Align::Center)
        .homogeneous(true)
        .can_shrink(false)
        .build();
    for (name, word) in words {
        group.add(
            adw::Toggle::builder()
                .name(name)
                .label(word.as_str())
                .build(),
        );
    }
    group.update_property(&[gtk::accessible::Property::Label(label)]);
    let is_syncing = Rc::clone(is_syncing);
    group.connect_active_name_notify(move |group| {
        if !is_syncing.get()
            && let Some(name) = group.active_name()
        {
            chosen(&name);
        }
    });
    group
}

fn row(start: &gtk::Box, center: &impl IsA<gtk::Widget>, end: &gtk::Box) -> gtk::CenterBox {
    start.set_margin_end(12);
    end.set_margin_start(12);
    let row = gtk::CenterBox::new();
    row.set_start_widget(Some(start));
    row.set_center_widget(Some(center));
    row.set_end_widget(Some(end));
    row
}

fn marking_rows(
    act: &Act,
    names: &mut Names,
    is_syncing: &Rc<Cell<bool>>,
) -> (gtk::CenterBox, gtk::CenterBox, MarkingRow, ChosenPart) {
    let meaning = side(12);
    let label = gtk::Label::new(Some(&i18n("The marked part")));
    names.0.push(label.clone());
    let mode = choice(
        &i18n("The marked part"),
        [("stays", i18n("Stays")), ("leaves", i18n("Leaves"))],
        is_syncing,
        {
            let act = Rc::clone(act);
            move |name| {
                act(CutAction::SetMode(if name == "leaves" {
                    PartsMode::Remove
                } else {
                    PartsMode::Keep
                }));
            }
        },
    );
    meaning.append(&label);
    meaning.append(&mode);
    let (words, title, subtitle) = middle_words();
    let steps = side(8);
    let undo = icon("edit-undo-symbolic", &i18n("Undo"), act, || CutAction::Undo);
    let redo = icon("edit-redo-symbolic", &i18n("Redo"), act, || CutAction::Redo);
    let watch = named(
        "media-playback-start-symbolic",
        &i18n("Watch the Result"),
        names,
        act,
        || CutAction::Watch,
    );
    steps.append(&undo);
    steps.append(&redo);
    steps.append(&watch);
    let top = row(&meaning, &words, &steps);

    let time = gtk::Label::builder()
        .css_classes(["numeric", "time-label"])
        .width_chars(TIME_CHARS)
        .xalign(0.0)
        .build();
    let start = side(8);
    start.append(&time);
    let center = side(8);
    let play = play_button(act);
    let step = gtk::Button::builder().css_classes(MARK_BUTTON).build();
    connect(&step, act, || CutAction::Mark);
    let before = icon("go-previous-symbolic", &i18n("One Frame Back"), act, || {
        CutAction::Frame { forward: false }
    });
    let after = icon("go-next-symbolic", &i18n("One Frame Ahead"), act, || {
        CutAction::Frame { forward: true }
    });
    for button in [&before, &play, &after, &step] {
        button.set_valign(gtk::Align::Center);
        center.append(button);
    }
    keep_left_to_right(&center);
    let end = side(8);
    let give_up = worded(&i18n("Give Up"), act, || CutAction::GiveUp);
    let part = side(8);
    let part_title = heading();
    names.0.push(part_title.clone());
    let play_part = named(
        "media-playback-start-symbolic",
        &i18n("Play"),
        names,
        act,
        || CutAction::PlayPart,
    );
    let adjust = named(
        "edit-cut-symbolic",
        &i18n("Adjust Ends"),
        names,
        act,
        || CutAction::AdjustChosen,
    );
    let unmark = icon("user-trash-symbolic", "", act, || CutAction::Unmark);
    part.append(&part_title);
    part.append(&play_part);
    part.append(&adjust);
    part.append(&unmark);
    end.append(&give_up);
    end.append(&part);
    let bottom = row(&start, &center, &end);
    (
        top,
        bottom,
        MarkingRow {
            mode,
            title,
            subtitle,
            undo,
            redo,
            watch,
            time,
            play,
            frames: [before, after],
            step,
            give_up,
        },
        ChosenPart {
            root: part,
            title: part_title,
            play: play_part,
            unmark,
        },
    )
}

/// The row over the enlarged pictures, and the steps in its middle.
fn adjusting_row(
    act: &Act,
    is_syncing: &Rc<Cell<bool>>,
) -> (gtk::CenterBox, gtk::Box, AdjustingRow) {
    let start = side(8);
    let title = heading();
    let edge = choice(
        &i18n("End of the part to adjust"),
        [("start", i18n("Start")), ("end", i18n("End"))],
        is_syncing,
        {
            let act = Rc::clone(act);
            move |name| {
                act(CutAction::AdjustEnd(if name == "end" {
                    Edge::End
                } else {
                    Edge::Start
                }));
            }
        },
    );
    start.append(&title);
    start.append(&edge);

    let center = side(6);
    let time = TimeEntry::new(
        &i18n("Time of this end"),
        {
            let act = Rc::clone(act);
            move |action| act(action)
        },
        {
            let act = Rc::clone(act);
            move |time| act(CutAction::PlaceHeld(time))
        },
    );
    for (label, name, step) in [
        (i18n("−1 s"), i18n("One Second Back"), EdgeStep::Seconds(-1)),
        (
            i18n("−1 frame"),
            i18n("One Frame Back"),
            EdgeStep::Frames(-1),
        ),
        (
            i18n("+1 frame"),
            i18n("One Frame Ahead"),
            EdgeStep::Frames(1),
        ),
        (i18n("+1 s"), i18n("One Second Ahead"), EdgeStep::Seconds(1)),
    ] {
        let button = worded(&label, act, move || CutAction::StepHeld(step));
        tooltip::name_control(&button, &name);
        if step == EdgeStep::Frames(1) {
            center.append(&time.entry);
        }
        center.append(&button);
    }
    keep_left_to_right(&center);

    let end = side(8);
    let play = worded("", act, || CutAction::PlayEdge);
    let done = gtk::Button::with_label(&i18n("Done"));
    done.connect_clicked({
        let (act, time) = (Rc::clone(act), time.clone());
        move |_| {
            time.commit();
            act(CutAction::Done);
        }
    });
    for class in MARK_BUTTON {
        done.add_css_class(class);
    }
    end.append(&play);
    end.append(&done);
    (
        row(&start, &center, &end),
        center,
        AdjustingRow {
            title,
            edge,
            time,
            play,
        },
    )
}

fn watching_rows(act: &Act, names: &mut Names) -> (gtk::CenterBox, gtk::CenterBox, WatchingRow) {
    let start = side(8);
    let showing = heading();
    showing.set_label(&i18n("Showing the Result"));
    names.0.push(showing.clone());
    start.append(&showing);
    let (words, title, subtitle) = middle_words();
    let end = side(8);
    end.append(&named(
        "media-playback-stop-symbolic",
        &i18n("Stop"),
        names,
        act,
        || CutAction::StopWatching,
    ));
    let top = row(&start, &words, &end);

    let center = side(8);
    let previous = named(
        "media-skip-backward-symbolic",
        &i18n("Previous Joint"),
        names,
        act,
        || CutAction::Joint { forward: false },
    );
    let play = play_button(act);
    let next = named(
        "media-skip-forward-symbolic",
        &i18n("Next Joint"),
        names,
        act,
        || CutAction::Joint { forward: true },
    );
    for button in [&previous, &play, &next] {
        button.set_valign(gtk::Align::Center);
        center.append(button);
    }
    keep_left_to_right(&center);
    (
        top,
        row(&side(0), &center, &side(0)),
        WatchingRow {
            title,
            subtitle,
            play,
            previous,
            next,
        },
    )
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    fn tray() -> (Tray, Rc<RefCell<Vec<CutAction>>>) {
        gtk::init().unwrap();
        adw::init().unwrap();
        let acted: Rc<RefCell<Vec<CutAction>>> = Rc::default();
        let act: Act = {
            let acted = Rc::clone(&acted);
            Rc::new(move |action| acted.borrow_mut().push(action))
        };
        (Tray::new(&act), acted)
    }

    fn marks() -> Marks {
        let mut marks = Marks::default();
        marks.set_duration(100.0);
        marks
    }

    /// The step's button always says what comes next, and showing the marks
    /// asks for nothing.
    #[test]
    #[cfg(not(miri))]
    #[ignore = "requires an isolated GTK session"]
    fn the_tray_says_the_next_step() {
        let (tray, acted) = tray();
        let step = || tray.marking.step.label().unwrap().to_string();
        let mut marks = marks();
        tray.show(&marks, Doing::Marking, 0.0);
        assert_eq!(step(), "Mark From Here");
        assert!(!tray.marking.watch.get_visible());
        marks.begin(10.0);
        tray.show(&marks, Doing::Marking, 10.0);
        assert_eq!(step(), "Up to Here");
        assert!(tray.marking.give_up.get_visible());
        marks.finish(20.0);
        marks.set_mode(PartsMode::Remove);
        tray.show(&marks, Doing::Marking, 20.0);
        assert_eq!(step(), "Mark From Here");
        assert_eq!(tray.marking.title.label(), "The new video will have 1:30");
        assert_eq!(
            tray.marking.subtitle.label(),
            "Everything but the marked part"
        );
        assert_eq!(tray.chosen.title.label(), "Part 1");
        assert!(tray.marking.watch.get_visible());
        tray.set_one_of_several(true);
        tray.show(&marks, Doing::Marking, 20.0);
        assert_eq!(tray.marking.title.label(), "1:30 of this video will stay");
        assert!(acted.borrow().is_empty(), "{:?}", acted.borrow());
    }

    /// A screen reader hears each mark once, never the same words again as the
    /// video plays.
    #[test]
    #[cfg(not(miri))]
    #[ignore = "requires an isolated GTK session"]
    fn a_mark_is_told_once() {
        let (tray, _) = tray();
        let mut marks = marks();
        let told = |marks: &Marks| tray.marking.show(marks, marks.outcome().as_ref(), false);
        told(&marks);
        marks.begin(10.0);
        assert_eq!(told(&marks).as_deref(), Some("Marking from 0:10.0"));
        assert_eq!(told(&marks), None);
        marks.finish(20.0);
        assert_eq!(
            told(&marks).as_deref(),
            Some("The new video will have 0:10")
        );
    }

    /// A time typed moves the edge even when Done is clicked next, which
    /// leaves the focus in the field; the rounded text shown never does.
    #[test]
    #[cfg(not(miri))]
    #[ignore = "requires an isolated GTK session"]
    fn done_takes_the_time_typed() {
        let (tray, acted) = tray();
        let mut marks = marks();
        marks.begin(10.04);
        marks.finish(20.0);
        tray.show(&marks, Doing::Adjusting(Edge::Start), 10.0);
        let done = tray
            .bottom_of_adjusting()
            .last_child()
            .and_downcast::<gtk::Button>()
            .unwrap();
        done.emit_clicked();
        assert!(matches!(acted.take()[..], [CutAction::Done]));

        tray.adjusting.time.entry.set_text("0:12.5");
        done.emit_clicked();
        let placed = acted.take();
        let [CutAction::PlaceHeld(time), CutAction::Done] = placed[..] else {
            panic!("{placed:?}");
        };
        assert!((time - 12.5).abs() < 1e-9);

        let undo = || {
            let keys = tray.adjusting.time.entry.observe_controllers();
            (0..keys.n_items())
                .filter_map(|at| keys.item(at)?.downcast::<gtk::EventControllerKey>().ok())
                .any(|keys| {
                    let (key, control) = (gtk::gdk::Key::z, gtk::gdk::ModifierType::CONTROL_MASK);
                    keys.emit_by_name(
                        "key-pressed",
                        &[&glib::translate::IntoGlib::into_glib(key), &0_u32, &control],
                    )
                })
        };
        assert!(!undo(), "what is being typed is undone by the field");
        tray.adjusting.time.show(12.5);
        assert!(undo());
        assert!(matches!(acted.take()[..], [CutAction::Undo]));

        tray.adjusting.time.entry.set_text("soon");
        done.emit_clicked();
        assert!(tray.adjusting.time.entry.has_css_class("error"));
    }

    impl Tray {
        fn bottom_of_adjusting(&self) -> gtk::Widget {
            self.adjusting.play.parent().unwrap()
        }
    }
}
