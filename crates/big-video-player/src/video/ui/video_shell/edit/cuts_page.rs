//! The Cuts card's page: cutting the silences, what saving does with the
//! cuts, and each cut with its start and end ready to change, so nothing
//! has to be opened to adjust or delete one.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use big_gtk_kit::tooltip;
use big_media_components::audio::voice_detection::{voice_detection_controls, voice_level_names};
use big_media_components::time::{parse_playback_time, playback_time};
use big_player_ui::cut_list::Cut;

use super::EditAction;
use super::clock::clock_text;
use super::parts::{Edge, PartsMode, kept_ranges};
use crate::i18n::{i18n, ni18n};

/// The pauses Cut Silences can find, by their least length in seconds.
pub(super) const PAUSE_LENGTHS: [f64; 3] = [0.5, 1.0, 2.0];

/// Where the silence search stands, as the page shows it.
pub(super) enum SilenceView {
    /// Ready to search; `replaces` when cuts are marked, which the found
    /// ones replace.
    Ready {
        replaces: bool,
    },
    /// Nothing to search, or not with what is installed: why, in words.
    Unavailable(String),
    Searching {
        fraction: f64,
        elapsed: Duration,
    },
    Found {
        silences: usize,
        cuts: usize,
    },
    Failed(String),
}

/// What the page shows, from the shell's parts and search.
pub(super) struct CutsView<'a> {
    pub(super) cuts: &'a [Cut],
    pub(super) selected: Option<u64>,
    pub(super) mode: PartsMode,
    pub(super) duration: f64,
    /// `None` while the card was opened on the list alone.
    pub(super) silence: Option<SilenceView>,
    pub(super) min_pause: f64,
    /// How readily Cut Silences hears a voice, 1 (sensitive) to 5 (strict).
    pub(super) voice_sensitivity: u8,
}

pub(super) struct CutsPage {
    pub(super) root: gtk::Box,
    note: gtk::Label,
    act: Rc<dyn Fn(EditAction)>,
    silence: SilenceSection,
    empty: gtk::Label,
    mode_box: gtk::Box,
    mode: adw::ToggleGroup,
    summary: gtk::Label,
    list: gtk::ListBox,
    rows: RefCell<Vec<CutRow>>,
}

impl CutsPage {
    pub(super) fn new(act: &Rc<dyn Fn(EditAction)>) -> Self {
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .build();
        let note = gtk::Label::builder()
            .label(i18n(
                "The parts of the video to save, or to take out of it.",
            ))
            .wrap(true)
            .xalign(0.0)
            .css_classes(["panel-backed"])
            .build();
        root.append(&note);
        let silence = SilenceSection::new(act);
        root.append(&silence.root);
        let empty = gtk::Label::builder()
            .label(i18n(
                "No cuts marked: the whole video is saved. Use New Cut to choose parts.",
            ))
            .wrap(true)
            .xalign(0.0)
            .css_classes(["dimmed"])
            .build();
        root.append(&empty);
        let mode = adw::ToggleGroup::builder().homogeneous(true).build();
        for (name, label) in [
            ("keep", i18n("Save Only the Cuts")),
            ("remove", i18n("Remove the Cuts")),
        ] {
            mode.add(adw::Toggle::builder().name(name).label(label).build());
        }
        mode.update_property(&[gtk::accessible::Property::Label(&i18n(
            "What to do with the cuts",
        ))]);
        mode.connect_active_name_notify({
            let act = Rc::clone(act);
            move |mode| {
                let chosen = if mode.active_name().as_deref() == Some("remove") {
                    PartsMode::Remove
                } else {
                    PartsMode::Keep
                };
                act(EditAction::SetMode(chosen));
            }
        });
        let summary = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .css_classes(["dimmed"])
            .build();
        let mode_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .build();
        mode_box.append(&mode);
        mode_box.append(&summary);
        root.append(&mode_box);
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list", "cut-list"])
            .build();
        list.update_property(&[gtk::accessible::Property::Label(&i18n("Cuts"))]);
        root.append(&list);
        Self {
            root,
            note,
            act: Rc::clone(act),
            silence,
            empty,
            mode_box,
            mode,
            summary,
            list,
            rows: RefCell::default(),
        }
    }

    /// The line that says what the page is for, which names the card.
    pub(super) fn note(&self) -> &gtk::Label {
        &self.note
    }

    pub(super) fn show(&self, view: &CutsView) {
        self.silence.show(
            view.silence.as_ref(),
            view.min_pause,
            view.voice_sensitivity,
        );
        let any = !view.cuts.is_empty();
        self.empty.set_visible(!any);
        self.mode_box.set_visible(any);
        self.list.set_visible(any);
        let name = match view.mode {
            PartsMode::Keep => "keep",
            PartsMode::Remove => "remove",
        };
        if self.mode.active_name().as_deref() != Some(name) {
            self.mode.set_active_name(Some(name));
        }
        self.summary.set_label(&summary_text(view));
        self.show_rows(view);
    }

    /// One row per cut; rebuilt when the cuts change, else refreshed in place
    /// so a field being typed in keeps its text and the focus.
    fn show_rows(&self, view: &CutsView) {
        let mut rows = self.rows.borrow_mut();
        let same = rows.len() == view.cuts.len()
            && rows
                .iter()
                .zip(view.cuts)
                .all(|(row, cut)| row.id == cut.id);
        if !same {
            for row in rows.drain(..) {
                self.list.remove(&row.root);
            }
            for (index, cut) in view.cuts.iter().enumerate() {
                let row = CutRow::new(cut.id, index + 1, &self.act);
                self.list.append(&row.root);
                rows.push(row);
            }
        }
        for (row, cut) in rows.iter().zip(view.cuts) {
            row.show(cut, view.selected == Some(cut.id), view.mode);
        }
    }
}

/// What the saved video will be, in one sentence.
fn summary_text(view: &CutsView) -> String {
    let ranges: Vec<(f64, f64)> = view.cuts.iter().map(|cut| (cut.start, cut.end)).collect();
    let kept_ranges = kept_ranges(view.mode, &ranges, view.duration);
    let kept: f64 = kept_ranges.iter().map(|(start, end)| end - start).sum();
    if kept_ranges.is_empty() {
        return i18n("Nothing is left to save: the cuts cover the whole video.");
    }
    let count = view.cuts.len() as u64;
    let text = match view.mode {
        PartsMode::Keep => ni18n(
            "The saved video will have {length}: the cut alone.",
            "The saved video will have {length}: the {count} cuts, one after another.",
            count,
        ),
        PartsMode::Remove => ni18n(
            "The saved video will have {length}, without this cut.",
            "The saved video will have {length}, without these {count} cuts.",
            count,
        ),
    };
    text.replace("{length}", &length_text(kept))
        .replace("{count}", &count.to_string())
}

/// A length for people: "7 seconds" under a minute, else `M:SS`.
fn length_text(secs: f64) -> String {
    let whole = secs.round().max(1.0);
    if whole < 60.0 {
        ni18n("{count} second", "{count} seconds", whole as u64)
            .replace("{count}", &(whole as u64).to_string())
    } else {
        playback_time(whole)
    }
}

/// Cut Silences: the pause length and Detect Silences, then the progress of
/// the search, then what it found.
struct SilenceSection {
    root: adw::PreferencesGroup,
    lengths: adw::ToggleGroup,
    sensitivity: gtk::Scale,
    ready: gtk::Box,
    explain: gtk::Label,
    detect: gtk::Button,
    searching: gtk::Box,
    progress: gtk::ProgressBar,
    percent: gtk::Label,
    times: gtk::Label,
    done: gtk::Box,
    result: gtk::Label,
}

impl SilenceSection {
    fn new(act: &Rc<dyn Fn(EditAction)>) -> Self {
        let root = adw::PreferencesGroup::builder()
            .title(i18n("Cut Silences"))
            .build();
        let lengths = adw::ToggleGroup::builder()
            .valign(gtk::Align::Center)
            .build();
        for (index, seconds) in PAUSE_LENGTHS.iter().enumerate() {
            let places = usize::from(seconds.fract() != 0.0);
            let label = i18n("{seconds} s").replace(
                "{seconds}",
                &big_media_components::text::decimal_text(*seconds, places),
            );
            lengths.add(
                adw::Toggle::builder()
                    .name(index.to_string())
                    .label(label)
                    .build(),
            );
        }
        lengths.update_property(&[gtk::accessible::Property::Label(&i18n(
            "Silences Longer Than",
        ))]);
        lengths.connect_active_name_notify({
            let act = Rc::clone(act);
            move |lengths| {
                let seconds = lengths
                    .active_name()
                    .and_then(|name| name.parse::<usize>().ok())
                    .and_then(|index| PAUSE_LENGTHS.get(index).copied());
                if let Some(seconds) = seconds {
                    act(EditAction::SetPauseLength(seconds));
                }
            }
        });
        let length_row = adw::ActionRow::builder()
            .title(i18n("Silences Longer Than"))
            .activatable(false)
            .build();
        length_row.add_suffix(&lengths);
        root.add(&length_row);

        let default_level = i32::from(super::silences::DEFAULT_VOICE_SENSITIVITY);
        let (heading, sensitivity) = voice_detection_controls(
            &i18n("Voice Sensitivity"),
            default_level,
            1,
            &voice_level_names(),
        );
        let help = i18n(
            "Sensitive keeps quiet or unusual voices and lets more noise and music through; strict removes more music and may cut faint words.",
        );
        sensitivity.update_property(&[gtk::accessible::Property::Description(&help)]);
        sensitivity.connect_value_changed({
            let act = Rc::clone(act);
            move |scale| {
                let level = scale.value().round().clamp(1.0, 5.0) as u8;
                act(EditAction::SetVoiceSensitivity(level));
            }
        });
        let detection = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .margin_top(10)
            .margin_bottom(10)
            .margin_start(12)
            .margin_end(12)
            .build();
        detection.append(&heading);
        detection.append(&sensitivity);
        detection.append(
            &gtk::Label::builder()
                .label(&help)
                .wrap(true)
                .xalign(0.0)
                .css_classes(["caption", "dimmed"])
                .build(),
        );
        // A row of the pause length's list, not a stop of its own: the
        // keyboard goes straight to the slider.
        root.add(
            &gtk::ListBoxRow::builder()
                .child(&detection)
                .activatable(false)
                .selectable(false)
                .focusable(false)
                .build(),
        );

        let explain = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .css_classes(["dimmed"])
            .build();
        let detect = gtk::Button::builder()
            .label(i18n("Detect Silences"))
            .halign(gtk::Align::Start)
            .css_classes(["cut-button"])
            .build();
        detect.connect_clicked({
            let act = Rc::clone(act);
            move |_| act(EditAction::DetectSilences)
        });
        let ready = section_box();
        ready.append(&explain);
        ready.append(&detect);
        root.add(&ready);

        let progress = gtk::ProgressBar::builder()
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        progress.update_property(&[gtk::accessible::Property::Label(&i18n(
            "Analysis of the sound",
        ))]);
        let percent = gtk::Label::builder()
            .css_classes(["numeric"])
            .width_chars(4)
            .xalign(1.0)
            .build();
        let bar = gtk::Box::builder().spacing(8).build();
        bar.append(&progress);
        bar.append(&percent);
        let times = gtk::Label::builder()
            .xalign(0.0)
            .css_classes(["caption", "dimmed", "numeric"])
            .build();
        let cancel = gtk::Button::builder()
            .label(i18n("Cancel"))
            .halign(gtk::Align::Start)
            .build();
        cancel.connect_clicked({
            let act = Rc::clone(act);
            move |_| act(EditAction::CancelSilences)
        });
        let searching = section_box();
        searching.append(
            &gtk::Label::builder()
                .label(i18n("Analyzing the video's sound…"))
                .xalign(0.0)
                .build(),
        );
        searching.append(&bar);
        searching.append(&times);
        searching.append(&cancel);
        root.add(&searching);

        let result = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .hexpand(true)
            .build();
        let again = gtk::Button::builder()
            .label(i18n("Detect Again"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        again.connect_clicked({
            let act = Rc::clone(act);
            move |_| act(EditAction::DetectSilences)
        });
        let done = gtk::Box::builder()
            .spacing(12)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .build();
        done.append(&result);
        done.append(&again);
        root.add(&done);
        Self {
            root,
            lengths,
            sensitivity,
            ready,
            explain,
            detect,
            searching,
            progress,
            percent,
            times,
            done,
            result,
        }
    }

    fn show(&self, view: Option<&SilenceView>, min_pause: f64, voice_sensitivity: u8) {
        self.root.set_visible(view.is_some());
        let Some(view) = view else {
            return;
        };
        let length = PAUSE_LENGTHS
            .iter()
            .position(|seconds| *seconds == min_pause)
            .unwrap_or(1)
            .to_string();
        if self.lengths.active_name().as_deref() != Some(length.as_str()) {
            self.lengths.set_active_name(Some(&length));
        }
        if self.sensitivity.value().round() != f64::from(voice_sensitivity) {
            self.sensitivity.set_value(f64::from(voice_sensitivity));
        }
        let searching = matches!(view, SilenceView::Searching { .. });
        self.lengths.set_sensitive(!searching);
        self.sensitivity.set_sensitive(!searching);
        self.ready.set_visible(matches!(
            view,
            SilenceView::Ready { .. } | SilenceView::Unavailable(_)
        ));
        self.searching.set_visible(searching);
        self.done.set_visible(matches!(
            view,
            SilenceView::Found { .. } | SilenceView::Failed(_)
        ));
        match view {
            SilenceView::Ready { replaces } => {
                let mut text = i18n(
                    "Finds the pauses between words and marks each stretch of speech as a cut. It can take a while: the sound of the whole video is analyzed, and long videos take some minutes.",
                );
                if *replaces {
                    text.push(' ');
                    text.push_str(&i18n("The cuts marked now are replaced by the ones found."));
                }
                self.explain.set_label(&text);
                self.detect.set_sensitive(true);
            }
            SilenceView::Unavailable(reason) => {
                self.explain.set_label(reason);
                self.detect.set_sensitive(false);
            }
            SilenceView::Searching { fraction, elapsed } => {
                self.progress.set_fraction(*fraction);
                let percent = format!("{:.0}%", fraction * 100.0);
                self.percent.set_label(&percent);
                self.progress
                    .update_property(&[gtk::accessible::Property::ValueText(&percent)]);
                self.times.set_label(&search_times(*fraction, *elapsed));
            }
            SilenceView::Found { silences, cuts } => {
                let found = ni18n(
                    "{count} silence found.",
                    "{count} silences found.",
                    *silences as u64,
                )
                .replace("{count}", &silences.to_string());
                let made = ni18n(
                    "The speech became {count} cut.",
                    "The speech became {count} cuts.",
                    *cuts as u64,
                )
                .replace("{count}", &cuts.to_string());
                self.result.set_label(&format!("{found} {made}"));
            }
            SilenceView::Failed(message) => self.result.set_label(message),
        }
    }
}

/// How long the search ran and about how long it has left, once the part
/// done says enough to tell.
fn search_times(fraction: f64, elapsed: Duration) -> String {
    let passed = elapsed.as_secs_f64();
    if fraction < 0.02 {
        return i18n("{elapsed} passed").replace("{elapsed}", &playback_time(passed.round()));
    }
    let left = passed * (1.0 - fraction) / fraction;
    i18n("{elapsed} passed, about {left} left")
        .replace("{elapsed}", &playback_time(passed.round()))
        .replace("{left}", &playback_time(left.round()))
}

/// A box inside a preferences group, inset as a row's content is.
fn section_box() -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build()
}

/// One cut: its number, name and length with Play and Delete, then its start
/// and end side by side.
struct CutRow {
    id: u64,
    root: gtk::ListBoxRow,
    length: gtk::Label,
    start: TimeField,
    end: TimeField,
}

impl CutRow {
    fn new(id: u64, number: usize, act: &Rc<dyn Fn(EditAction)>) -> Self {
        let name = i18n("Cut {number}").replace("{number}", &number.to_string());
        let badge = gtk::Label::builder()
            .label(number.to_string())
            .css_classes(["cut-number", "caption-heading"])
            .valign(gtk::Align::Center)
            .build();
        let title = gtk::Label::builder()
            .label(&name)
            .css_classes(["heading"])
            .build();
        let length = gtk::Label::builder()
            .css_classes(["dimmed"])
            .hexpand(true)
            .xalign(0.0)
            .build();
        let play = tooltip::icon_button(
            "media-playback-start-symbolic",
            &i18n("Play {cut}").replace("{cut}", &name),
            &["flat", "circular"],
        );
        play.connect_clicked({
            let act = Rc::clone(act);
            move |_| act(EditAction::PlayPart(id))
        });
        let delete = tooltip::icon_button(
            "user-trash-symbolic",
            &i18n("Delete {cut}").replace("{cut}", &name),
            &["flat", "circular"],
        );
        delete.connect_clicked({
            let act = Rc::clone(act);
            move |_| act(EditAction::RemovePart(id))
        });
        let head = gtk::Box::builder().spacing(8).build();
        head.append(&badge);
        head.append(&title);
        head.append(&length);
        head.append(&play);
        head.append(&delete);
        let start = TimeField::new(id, Edge::Start, &name, act);
        let end = TimeField::new(id, Edge::End, &name, act);
        let times = gtk::Box::builder().spacing(16).homogeneous(true).build();
        times.append(&start.root);
        times.append(&end.root);
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_top(8)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(8)
            .build();
        content.append(&head);
        content.append(&times);
        let root = gtk::ListBoxRow::builder()
            .activatable(false)
            .child(&content)
            .build();
        root.update_property(&[gtk::accessible::Property::Label(&name)]);
        // Clicking a row's free space chooses its cut on the timeline.
        let click = gtk::GestureClick::new();
        click.connect_released({
            let act = Rc::clone(act);
            move |_, _, _, _| act(EditAction::Select(id))
        });
        root.add_controller(click);
        Self {
            id,
            root,
            length,
            start,
            end,
        }
    }

    fn show(&self, cut: &Cut, selected: bool, mode: PartsMode) {
        self.length.set_label(&length_text(cut.end - cut.start));
        self.start.show(cut.start);
        self.end.show(cut.end);
        for (class, on) in [
            ("selected", selected),
            ("remove", mode == PartsMode::Remove),
        ] {
            if on {
                self.root.add_css_class(class);
            } else {
                self.root.remove_css_class(class);
            }
        }
    }
}

/// One end of a cut: a frame back, the time (click to type), a frame on.
struct TimeField {
    root: gtk::Box,
    time: gtk::EditableLabel,
    /// The text the field shows for the cut, put back over a typo.
    shown: Rc<RefCell<String>>,
}

impl TimeField {
    fn new(id: u64, edge: Edge, cut: &str, act: &Rc<dyn Fn(EditAction)>) -> Self {
        let (label, earlier, later) = match edge {
            Edge::Start => (
                i18n("Start"),
                i18n("Start of {cut}: one frame earlier"),
                i18n("Start of {cut}: one frame later"),
            ),
            Edge::End => (
                i18n("End"),
                i18n("End of {cut}: one frame earlier"),
                i18n("End of {cut}: one frame later"),
            ),
        };
        let name = match edge {
            Edge::Start => i18n("Start of {cut}"),
            Edge::End => i18n("End of {cut}"),
        }
        .replace("{cut}", cut);
        let shown = Rc::new(RefCell::new(String::new()));
        let time = time_label(id, edge, &name, &shown, act);
        let step = |icon: &str, tip: String, frames: i64| {
            let button = tooltip::icon_button(icon, &tip.replace("{cut}", cut), &["image-button"]);
            let act = Rc::clone(act);
            button.connect_clicked(move |_| act(EditAction::StepEdge { id, edge, frames }));
            button
        };
        let steps = gtk::Box::builder().css_classes(["linked"]).build();
        steps.append(&step("go-previous-symbolic", earlier, -1));
        steps.append(&time);
        steps.append(&step("go-next-symbolic", later, 1));
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .build();
        root.append(
            &gtk::Label::builder()
                .label(&label)
                .xalign(0.0)
                .css_classes(["caption"])
                .build(),
        );
        root.append(&steps);
        Self { root, time, shown }
    }

    fn show(&self, time: f64) {
        let text = clock_text(time);
        if !self.time.is_editing() && self.time.text() != text {
            self.time.set_text(&text);
        }
        self.shown.replace(text);
    }
}

/// The time of one end of cut `id`, named `name`: a click or Enter edits it,
/// and one left as it was or that does not read gives way to the `shown` one.
fn time_label(
    id: u64,
    edge: Edge,
    name: &str,
    shown: &Rc<RefCell<String>>,
    act: &Rc<dyn Fn(EditAction)>,
) -> gtk::EditableLabel {
    // Its default generic role takes no name; a text box is read with its time.
    let time = gtk::EditableLabel::builder()
        .css_classes(["numeric"])
        .hexpand(true)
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
    let opened = RefCell::new(String::new());
    time.connect_editing_notify(move |time| {
        if time.is_editing() {
            opened.replace(time.text().into());
            return;
        }
        match typed_time(&opened.borrow(), &time.text()) {
            Some(seconds) => act(EditAction::TypeEdge {
                id,
                edge,
                time: seconds,
            }),
            None => time.set_text(&shown.borrow()),
        }
    });
    time
}

/// The time in `text`, unless it is still what the field `opened` with: that
/// is the cut's time rounded to the tenth, which would move the cut.
fn typed_time(opened: &str, text: &str) -> Option<f64> {
    if text == opened {
        None
    } else {
        parse_playback_time(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untouched_time_moves_nothing() {
        assert_eq!(typed_time("0:33.3", "0:33.3"), None);
        assert_eq!(typed_time("0:33.3", "0:33.4"), Some(33.4));
        assert_eq!(typed_time("0:33.3", "soon"), None);
    }

    /// Oracle: the elapsed time scaled by what is left over what is done.
    #[test]
    fn search_times_estimate_rest() {
        assert_eq!(
            search_times(0.5, Duration::from_secs(30)),
            "0:30 passed, about 0:30 left"
        );
        assert_eq!(
            search_times(0.25, Duration::from_secs(20)),
            "0:20 passed, about 1:00 left"
        );
        assert_eq!(search_times(0.01, Duration::from_secs(3)), "0:03 passed");
    }

    #[test]
    fn lengths_read_in_words() {
        assert_eq!(length_text(7.2), "7 seconds");
        assert_eq!(length_text(1.4), "1 second");
        assert_eq!(length_text(0.2), "1 second");
        assert_eq!(length_text(95.0), "1:35");
    }
}
