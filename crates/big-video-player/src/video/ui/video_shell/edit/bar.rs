//! The edit bar above the transport in edit mode: the whole video with its
//! cuts, the thumbnail strip, and a row with the next step (New Cut, or End
//! the Cut Here while one is begun) at one end and, at the other, Cut
//! Silences and the count of cuts, which open the Cuts card.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use big_media_components::time::playback_time;

use super::EditAction;
use super::clock::clock_text;
use super::parts::{Parts, PartsMode};
use super::strip::{PartStrip, StripView};
use crate::i18n::{i18n, ni18n};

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

/// What the bar's buttons show beside the parts.
pub(super) struct BarState {
    /// The Cuts card is open, at Cut Silences when `Some(true)`.
    pub(super) card: Option<bool>,
    /// The fraction of the video the silence search measured, while it runs.
    pub(super) searching: Option<f64>,
}

pub(super) struct EditBar {
    pub(super) root: gtk::Box,
    overview: Overview,
    pub(super) strip: PartStrip,
    /// The strip and the step row, which give a tool's card their room in a
    /// short window.
    fold: gtk::Revealer,
    rows: gtk::Box,
    step: gtk::Button,
    step_content: adw::ButtonContent,
    give_up: gtk::Button,
    hint: gtk::Label,
    silences: gtk::ToggleButton,
    silences_content: adw::ButtonContent,
    count: gtk::ToggleButton,
    count_content: adw::ButtonContent,
    /// Set while the bar shows the card's state, so its toggles do not act.
    syncing: Rc<Cell<bool>>,
}

impl EditBar {
    pub(super) fn new(act: &Rc<dyn Fn(EditAction)>) -> Self {
        let overview = Overview::new(act);
        let strip = PartStrip::new(Rc::clone(act));
        let syncing = Rc::new(Cell::new(false));

        let step_content = adw::ButtonContent::builder()
            .icon_name("edit-cut-symbolic")
            .build();
        let step = gtk::Button::builder()
            .child(&step_content)
            .valign(gtk::Align::Center)
            .css_classes(["cut-button"])
            .build();
        step.connect_clicked({
            let act = Rc::clone(act);
            move |step| {
                let finishing = step.has_css_class("finishing");
                act(if finishing {
                    EditAction::FinishCut
                } else {
                    EditAction::NewCut
                });
            }
        });
        let give_up = gtk::Button::builder()
            .label(i18n("Give Up"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .visible(false)
            .build();
        give_up.connect_clicked({
            let act = Rc::clone(act);
            move |_| act(EditAction::GiveUpCut)
        });
        let hint = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["dimmed"])
            .build();

        let (silences, silences_content) =
            card_toggle("audio-volume-muted-symbolic", act, &syncing, true);
        silences_content.set_label(&i18n("Cut Silences"));
        let (count, count_content) = card_toggle("view-list-symbolic", act, &syncing, false);

        let row = gtk::Box::builder().spacing(12).build();
        row.append(&step);
        row.append(&give_up);
        row.append(&hint);
        let ends = gtk::Box::builder().spacing(8).build();
        ends.append(&silences);
        ends.append(&count);
        row.append(&ends);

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
            step,
            step_content,
            give_up,
            hint,
            silences,
            silences_content,
            count,
            count_content,
            syncing,
        }
    }

    /// The New Cut button, which the editor's opening flies in.
    pub(super) fn step_button(&self) -> &gtk::Button {
        &self.step
    }

    /// Hide the strip and the step row for a tool's card, or show them.
    pub(super) fn fold(&self, folded: bool) {
        self.fold.set_reveal_child(!folded);
    }

    /// The pixels the folded rows leave to the card, fewer while they slide.
    pub(super) fn folded_height(&self) -> i32 {
        let (_, rows, _, _) = self.rows.measure(gtk::Orientation::Vertical, -1);
        let (_, shown, _, _) = self.fold.measure(gtk::Orientation::Vertical, -1);
        rows - shown
    }

    /// Show the cuts, the cut begun, the next step and the card's buttons.
    pub(super) fn show(
        &self,
        parts: &Parts,
        mode: PartsMode,
        playhead: f64,
        fps: f64,
        state: &BarState,
    ) {
        let duration = parts.duration();
        let selected = parts.selected();
        let pending = parts.pending();
        let count = parts.list().len();
        self.overview
            .show(parts, selected.map(|cut| cut.id), mode == PartsMode::Remove);
        self.set_playhead(playhead);
        if let Some(start) = pending {
            self.step_content.set_label(&i18n("End the Cut Here"));
            self.step_content
                .set_icon_name("media-playback-stop-symbolic");
            self.step.add_css_class("finishing");
            self.hint.set_label(
                &i18n("Cut {number} begins at {time}. Let it play to where it ends. Key O")
                    .replace("{number}", &(count + 1).to_string())
                    .replace("{time}", &clock_text(start)),
            );
        } else {
            self.step_content.set_label(&i18n("New Cut"));
            self.step_content.set_icon_name("edit-cut-symbolic");
            self.step.remove_css_class("finishing");
            let hint = if state.searching.is_some() {
                i18n("You can keep watching while the sound is analyzed")
            } else if count == 0 {
                i18n("Stop the video where the part begins, or drag over the pictures. Key I")
            } else {
                i18n("Key I")
            };
            self.hint.set_label(&hint);
        }
        self.give_up.set_visible(pending.is_some());

        self.syncing.set(true);
        match state.searching {
            Some(fraction) => self.silences_content.set_label(
                &i18n("Detecting… {percent}%")
                    .replace("{percent}", &format!("{:.0}", fraction * 100.0)),
            ),
            None => self.silences_content.set_label(&i18n("Cut Silences")),
        }
        self.silences
            .set_active(state.card == Some(true) || state.searching.is_some());
        self.count.set_visible(count > 0);
        let text = match mode {
            PartsMode::Keep => ni18n("{count} cut to save", "{count} cuts to save", count as u64),
            PartsMode::Remove => ni18n(
                "{count} cut to remove",
                "{count} cuts to remove",
                count as u64,
            ),
        };
        self.count_content
            .set_label(&text.replace("{count}", &count.to_string()));
        self.count.set_active(state.card == Some(false));
        self.syncing.set(false);

        self.strip.set_view(StripView {
            parts: parts.list().to_vec(),
            selected: selected.map(|cut| cut.id),
            pending,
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

/// A button at the bar's end that opens the Cuts card, at Cut Silences when
/// `silences`, and looks pressed while the card shows it.
fn card_toggle(
    icon: &str,
    act: &Rc<dyn Fn(EditAction)>,
    syncing: &Rc<Cell<bool>>,
    silences: bool,
) -> (gtk::ToggleButton, adw::ButtonContent) {
    let content = adw::ButtonContent::builder().icon_name(icon).build();
    let toggle = gtk::ToggleButton::builder()
        .child(&content)
        .valign(gtk::Align::Center)
        .css_classes(["cut-button"])
        .build();
    let (act, syncing) = (Rc::clone(act), Rc::clone(syncing));
    toggle.connect_toggled(move |_| {
        if !syncing.get() {
            act(EditAction::Cuts { silences });
        }
    });
    (toggle, content)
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
