//! What takes the controls' place while cutting. Three rows: the graph of the
//! sound, where parts are marked, what the marks mean and what comes of them,
//! and the buttons. Showing the result changes the last two.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use big_converter_ui::segment_editor::{self, Edited};
use big_gtk_kit::accessible;
use big_gtk_kit::focus::holds_focus;
use big_gtk_kit::tooltip;
use big_media_components::key_answer::KeyAnswer;
use big_media_components::playback::set_play_pause;
use big_media_components::text::precise_time;
use big_media_components::time::playback_time;
use big_media_data::i18n::{i18n, ni18n};

use super::clock::{keep_left_to_right, length_text};
use super::graph::Graph;
use super::marks::{Marks, Outcome};
use super::parts::{PartsMode, as_cut};
use super::pictures::Changed;
use super::time_entry::TIME_CHARS;
use crate::video::ui::video_shell::cutting::CutAction;
use crate::video::ui::video_shell::menus::keep_focus_off_clicks;

const ROW_SPACING: i32 = 8;
/// The least width the tray takes with its names hidden.
const LEAST_WIDTH: i32 = 480;
/// Seconds as wide on screen as those of most videos.
const LONG_VIDEO: f64 = 36_000.0;
/// The style classes of the step to take next. `flat` keeps a desktop theme's
/// relief off its light background, where dark words read.
const MARK_BUTTON: [&str; 2] = ["mark-button", "flat"];

/// What the person is doing with the marks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Doing {
    #[default]
    Marking,
    /// Watching the new video.
    Watching,
}

/// The names beside icons: all of them, or, where one does not fit, none.
#[derive(Default)]
struct Names(Vec<gtk::Label>);

pub struct Tray {
    pub root: adw::BreakpointBin,
    rows: gtk::Box,
    pub graph: Graph,
    top: gtk::Stack,
    bottom: gtk::Stack,
    marking: MarkingRow,
    watching: WatchingRow,
    names: Names,
    /// Without the names, and without the steps of a frame too.
    narrow: [adw::Breakpoint; 2],
    /// The video marked is one of several put together.
    is_one_of_several: Cell<bool>,
    /// Set while the tray shows the shell's state, so nothing is asked again.
    is_syncing: Rc<Cell<bool>>,
    /// The time last written, in hundredths.
    shown_hundredths: Cell<i64>,
    key_answer: KeyAnswer,
}

/// The words and buttons under the graph while marking.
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
    pub fn new(act: &Act) -> Self {
        let mut names = Names::default();
        let is_syncing = Rc::new(Cell::new(false));
        let graph = Graph::new(act);
        let (marking_top, marking_bottom, marking) =
            marking_rows(act, &graph.zoom, &mut names, &is_syncing);
        let (watching_top, watching_bottom, watching) = watching_rows(act, &mut names);
        let top = stack(&[
            ("marking", marking_top.upcast_ref()),
            ("watching", watching_top.upcast_ref()),
        ]);
        let bottom = stack(&[
            ("marking", marking_bottom.upcast_ref()),
            ("watching", watching_bottom.upcast_ref()),
        ]);

        let rows = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(ROW_SPACING)
            .build();
        // On top: the picture shown over it hides no words nor buttons.
        rows.append(&graph.root);
        rows.append(&top);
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
            graph,
            top,
            bottom,
            marking,
            watching,
            names,
            narrow,
            is_one_of_several: Cell::new(false),
            is_syncing,
            shown_hundredths: Cell::new(-1),
            key_answer: KeyAnswer::default(),
        }
    }

    /// Put `widget` over the graph, as wide as that is.
    pub fn put_over_graph(&self, widget: &impl IsA<gtk::Widget>) {
        self.rows.prepend(widget);
    }

    /// Leave undoing and redoing to other buttons of the window.
    pub fn hide_steps_back(&self) {
        for button in [&self.marking.undo, &self.marking.redo] {
            button.set_visible(false);
        }
    }

    /// Tell what stays of this video, one of several the new one is made of.
    pub fn set_one_of_several(&self, is_one: bool) {
        self.is_one_of_several.set(is_one);
    }

    /// Hide `widget` too where the names have no room.
    pub fn hide_with_names(&self, widget: &adw::WindowTitle) {
        for narrow in &self.narrow {
            narrow.add_setter(widget, "visible", Some(&false.to_value()));
        }
    }

    /// Hide the names beside icons under the width all of them need, in this
    /// language and at this text size, and the steps of a frame, which are keys
    /// too, under what is needed then.
    pub fn measure_names(&self) {
        if !self.names.0.iter().all(gtk::Label::get_visible) {
            return;
        }
        // With what a marked part brings, or the names would go as it is made.
        let MarkingRow { watch, title, .. } = &self.marking;
        let was_visible = watch.get_visible();
        let words = title.label();
        watch.set_visible(true);
        title.set_label(&outcome_title(LONG_VIDEO));
        title.set_ellipsize(gtk::pango::EllipsizeMode::None);
        let needed = [true, false].map(|with_names| {
            for name in &self.names.0 {
                name.set_visible(with_names);
            }
            self.rows.measure(gtk::Orientation::Horizontal, -1).0
        });
        for name in &self.names.0 {
            name.set_visible(true);
        }
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        title.set_label(&words);
        watch.set_visible(was_visible);
        for (narrow, needed) in self.narrow.iter().zip(needed) {
            narrow.set_condition(Some(&max_width(needed - 1)));
        }
    }

    /// Show the marks of this video and what is being done with them.
    pub fn show(&self, marks: &Marks, doing: Doing, position: f64) {
        self.is_syncing.set(true);
        let outcome = marks.outcome();
        let page = match doing {
            Doing::Marking => "marking",
            Doing::Watching => "watching",
        };
        self.top.set_visible_child_name(page);
        self.bottom.set_visible_child_name(page);
        if let Some(news) = self
            .marking
            .show(marks, outcome.as_ref(), self.is_one_of_several.get())
            && doing == Doing::Marking
            && self.root.is_mapped()
        {
            self.key_answer.say(&self.root, &news);
        }
        self.graph.show(marks);
        self.is_syncing.set(false);
        self.shown_hundredths.set(-1);
        self.set_position(
            position,
            outcome.as_ref().filter(|_| doing == Doing::Watching),
        );
    }

    /// Follow playback, `watched` while the new video is shown.
    pub fn set_position(&self, position: f64, watched: Option<&Outcome>) {
        self.graph.set_position(position);
        let hundredths = (position * 100.0).round() as i64;
        if self.shown_hundredths.replace(hundredths) == hundredths {
            return;
        }
        self.marking.time.set_label(&precise_time(position));
        if let Some(outcome) = watched {
            self.watching.show(outcome, position);
        }
    }

    /// Tell a screen reader what the marks come to.
    pub fn tell_outcome(&self) {
        self.key_answer
            .say_rested(&self.marking.title, |title| Some(title.label().into()));
    }

    /// Tell a screen reader where a step took the playhead.
    pub fn tell_time(&self) {
        if self.root.is_mapped() {
            self.key_answer
                .say_rested(&self.marking.time, |time| Some(time.label().into()));
        }
    }

    pub fn set_paused(&self, paused: bool) {
        self.graph.set_playing(!paused);
        for play in [&self.marking.play, &self.watching.play] {
            set_play_pause(play, paused, &i18n("Play"), &i18n("Pause"));
            // Its icon is a widget made anew.
            keep_left_to_right(play);
        }
    }

    /// Show the pictures of the video as it was changed.
    pub fn show_changed(&self, changed: Option<Changed>) {
        self.graph.show_changed(changed);
    }

    /// The button of the next step.
    pub fn focus_step(&self) {
        self.marking.step.grab_focus();
    }

    /// Show the exact times of the parts in a dialog, with playback at
    /// `position`.
    pub fn edit_parts(&self, marks: &Marks, position: f64, act: &Act) {
        let cuts: Vec<_> = marks.parts().list().iter().map(as_cut).collect();
        let edited = Edited {
            name: &self.graph.file_name(),
            seconds: marks.parts().duration(),
            position,
            cuts: &cuts,
            is_ordered: false,
        };
        let (listen, apply) = (Rc::clone(act), Rc::clone(act));
        segment_editor::present(
            &self.root,
            &edited,
            move |time| listen(CutAction::Seek(time)),
            move |cuts| apply(CutAction::Place(cuts)),
        );
    }

    pub fn has_focus(&self) -> bool {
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
        news.into_iter().flatten().next()
    }
}

/// What the marks come to, or what to do first.
fn words(marks: &Marks, outcome: Option<&Outcome>, is_one_of_several: bool) -> (String, String) {
    let parts = marks.parts();
    if let Some(start) = parts.pending() {
        return (
            i18n("Marking from {time}").replace("{time}", &precise_time(start)),
            if marks.is_too_short() {
                i18n("Too short for a segment: go further ahead, then use Up to Here")
            } else {
                i18n("Watch, or click further ahead, then use Up to Here")
            },
        );
    }
    let count = parts.list().len();
    if count == 0 {
        let title = match marks.mode() {
            PartsMode::Keep => i18n("Go to where the segment that stays begins"),
            PartsMode::Remove => i18n("Go to where the segment that leaves begins"),
        };
        return (title, i18n("Then use Mark From Here"));
    }
    let Some(outcome) = outcome else {
        return (
            i18n("Nothing would be left"),
            i18n("The marked segments take the whole video"),
        );
    };
    let title = if is_one_of_several {
        i18n("{length} of this video will stay")
            .replace("{length}", &length_text(outcome.seconds()))
    } else {
        outcome_title(outcome.seconds())
    };
    (title, outcome_words(marks.mode(), count))
}

/// Tells that the new video will have these many `seconds`.
pub fn outcome_title(seconds: f64) -> String {
    i18n("The new video will have {length}").replace("{length}", &length_text(seconds))
}

/// What the new video is made of, with `count` parts marked, or none.
pub fn outcome_words(mode: PartsMode, count: usize) -> String {
    let text = match (mode, count) {
        (_, 0) => i18n("The whole video"),
        (PartsMode::Keep, 1) => i18n("Only the marked segment"),
        (PartsMode::Keep, _) => ni18n(
            "Only the {count} segment, one after the other",
            "Only the {count} segments, one after the other",
            count as u64,
        ),
        (PartsMode::Remove, 1) => i18n("Everything but the marked segment"),
        (PartsMode::Remove, _) => ni18n(
            "Everything but the {count} segment",
            "Everything but the {count} segments",
            count as u64,
        ),
    };
    text.replace("{count}", &count.to_string())
}

impl WatchingRow {
    fn show(&self, outcome: &Outcome, position: f64) {
        self.title.set_label(
            &i18n("{time} of {length}")
                .replace("{time}", &playback_time(outcome.elapsed(position)))
                .replace("{length}", &length_text(outcome.seconds())),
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
pub fn face(icon: &gtk::Image, name: &str) -> (gtk::Box, gtk::Label) {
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
/// The tooltip is `tip`, or the name while it is hidden.
fn named(
    icon: &str,
    name: &str,
    tip: Option<String>,
    names: &mut Names,
    act: &Act,
    action: impl Fn() -> CutAction + 'static,
) -> gtk::Button {
    let image = gtk::Image::from_icon_name(icon);
    keep_left_to_right(&image);
    let (face, word) = face(&image, name);
    let button = gtk::Button::builder().child(&face).build();
    accessible::name(&button, name);
    if tip.is_some() {
        button.set_tooltip_text(tip.as_deref());
    } else {
        word.bind_property("visible", &button, "tooltip-text")
            .transform_to(|binding, is_shown: bool| {
                let word = binding.source().and_downcast::<gtk::Label>()?;
                Some((!is_shown).then(|| word.label()))
            })
            .sync_create()
            .build();
    }
    names.0.push(word);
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
    zoom: &[gtk::Button; 2],
    names: &mut Names,
    is_syncing: &Rc<Cell<bool>>,
) -> (gtk::CenterBox, gtk::CenterBox, MarkingRow) {
    let meaning = side(12);
    let label = gtk::Label::new(Some(&i18n("Marked Segments")));
    names.0.push(label.clone());
    let mode = choice(
        &i18n("Marked Segments"),
        [
            ("stays", i18n("Keep them")),
            ("leaves", i18n("Remove them")),
        ],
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
        None,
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
    let edit = named(
        "document-edit-symbolic",
        &i18n("Edit Segments"),
        Some(i18n(
            "Set the exact times of each segment. Keyboard shortcut: Ctrl+E.",
        )),
        names,
        act,
        || CutAction::EditParts,
    );
    end.append(&edit);
    for button in zoom {
        end.append(button);
    }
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
        None,
        names,
        act,
        || CutAction::StopWatching,
    ));
    let top = row(&start, &words, &end);

    let center = side(8);
    let previous = named(
        "media-skip-backward-symbolic",
        &i18n("Previous Joint"),
        None,
        names,
        act,
        || CutAction::Joint { forward: false },
    );
    let play = play_button(act);
    let next = named(
        "media-skip-forward-symbolic",
        &i18n("Next Joint"),
        None,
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
    fn tray_says_next_step() {
        let (tray, acted) = tray();
        let step = || tray.marking.step.label().unwrap().to_string();
        let mut marks = marks();
        tray.show(&marks, Doing::Marking, 0.0);
        assert_eq!(step(), "Mark From Here");
        assert!(!tray.marking.watch.get_visible());
        marks.begin(10.0);
        tray.show(&marks, Doing::Marking, 10.0);
        assert_eq!(step(), "Up to Here");
        marks.finish(20.0);
        marks.set_mode(PartsMode::Remove);
        tray.show(&marks, Doing::Marking, 20.0);
        assert_eq!(step(), "Mark From Here");
        assert_eq!(tray.marking.title.label(), "The new video will have 1:30");
        assert_eq!(
            tray.marking.subtitle.label(),
            "Everything but the marked segment"
        );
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
    fn mark_is_told_once() {
        let (tray, _) = tray();
        let mut marks = marks();
        let told = |marks: &Marks| tray.marking.show(marks, marks.outcome().as_ref(), false);
        told(&marks);
        marks.begin(10.0);
        assert_eq!(told(&marks).as_deref(), Some("Marking from 0:10.00"));
        assert_eq!(told(&marks), None);
        marks.finish(20.0);
        assert_eq!(
            told(&marks).as_deref(),
            Some("The new video will have 0:10")
        );
    }
}
