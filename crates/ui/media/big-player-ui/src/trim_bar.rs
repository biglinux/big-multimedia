//! The audio player's trim controls: Mark, Clear, Play only the cuts, the
//! cut chips (or the hint), Export and Exit.
//!
//! The component owns only trim UI state: mark pairs, selected cut ranges,
//! and small edit/delete chips. Playback, seeking, mpv, and export stay in the
//! host shell.

use adw::prelude::*;
use relm4::{Component, ComponentParts, ComponentSender};

use big_gtk_kit::tooltip;
use big_media_components::time;
use big_media_data::i18n::i18n;
use big_media_widgets::input::button_content::{BigButtonContentSpec, build_button};

use std::collections::HashMap;

use crate::cut_list::{Cut, CutList};

/// The words of a [`TrimBar`], in the player's language.
#[expect(missing_docs, reason = "each field is named for the text it holds")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrimBarLabels {
    pub mark: String,
    pub mark_tooltip: String,
    pub clear_cuts: String,
    pub play_only_marked_cuts: String,
    /// With `{t}` for the first mark's time.
    pub cut_start_template: String,
    pub mark_more_cuts_or_export: String,
    pub mark_hint: String,
    pub export: String,
    pub export_tooltip: String,
    pub exit_trim_mode: String,
    pub edit_cut_times: String,
    pub edit_cut: String,
    pub remove_this_cut: String,
}

impl TrimBarLabels {
    /// The shared words, with the player's own way to mark.
    #[must_use]
    pub fn new(mark_tooltip: String, mark_hint: String) -> Self {
        Self {
            mark: i18n("Mark"),
            mark_tooltip,
            clear_cuts: i18n("Clear all cuts"),
            play_only_marked_cuts: i18n("Play only the marked cuts"),
            cut_start_template: i18n("Cut start: {t}. Mark the other end"),
            mark_more_cuts_or_export: i18n("Mark more cuts or export"),
            mark_hint,
            export: i18n("Export"),
            export_tooltip: i18n("Export the marked cuts"),
            exit_trim_mode: i18n("Exit trim mode"),
            edit_cut_times: i18n("Edit cut times"),
            edit_cut: i18n("Edit Cut"),
            remove_this_cut: i18n("Remove this cut"),
        }
    }
}

/// What a [`TrimBar`] starts with: its words and the style class the host's
/// CSS places it by.
pub struct TrimBarInit {
    /// The bar's words.
    pub labels: TrimBarLabels,
    /// CSS class of the bar's row.
    pub css_class: &'static str,
}

/// Messages into [`TrimBar`].
#[derive(Debug)]
pub enum TrimBarInput {
    /// Show the cuts of this file and keep those of the one it replaces for
    /// when it is shown again.
    ShowFile(String),
    /// Set current media duration.
    SetDuration(f64),
    /// Set live playhead time.
    SetPlayhead(f64),
    /// Mark the current playhead.
    MarkHere,
    /// Delete one segment.
    DeleteSegment(u64),
    /// Clear all segments.
    ClearSegments,
    /// Replace a segment's times.
    SetSegmentTimes(u64, f64, f64),
    /// Export current ranges.
    RequestExport,
    /// Release "Play only the marked cuts" (trim mode left).
    StopPlaySelection,
}

/// User actions emitted by [`TrimBar`].
#[derive(Debug)]
pub enum TrimBarOutput {
    /// Cut state changed; repaint the shared timeline.
    SegmentsChanged {
        /// `(id, start, end)` per cut, sorted and disjoint.
        segments: Vec<(u64, f64, f64)>,
        /// Pending first mark.
        pending: Option<f64>,
    },
    /// Open keyboard-accessible time edit for a segment.
    EditSegment {
        /// Segment id.
        id: u64,
        /// Segment start.
        start: f64,
        /// Segment end.
        end: f64,
    },
    /// Play only marked cuts toggled.
    PlaySelection(bool),
    /// Export clicked.
    ExportRequested {
        /// Sorted, merged ranges.
        ranges: Vec<(f64, f64)>,
    },
    /// Exit trim mode.
    Exit,
}

/// Relm4 trim controls row.
pub struct TrimBar {
    labels: TrimBarLabels,
    /// The file `cuts` belong to.
    file: String,
    cuts: CutList,
    /// The marks of the files shown before, lost when the program ends.
    other_files: HashMap<String, CutList>,
    playhead: f64,
    segments_strip: gtk::Box,
    segments_scroll: gtk::ScrolledWindow,
    hint_label: gtk::Label,
    count_label: gtk::Label,
    export_button: gtk::Button,
    play_selection_button: gtk::ToggleButton,
}

impl TrimBar {
    fn show_file(&mut self, file: String) {
        if file == self.file {
            return;
        }
        let cuts = self.other_files.remove(&file).unwrap_or_default();
        let left = std::mem::replace(&mut self.cuts, cuts);
        let left_file = std::mem::replace(&mut self.file, file);
        if !left.cuts().is_empty() || left.pending().is_some() {
            self.other_files.insert(left_file, left);
        }
        self.play_selection_button.set_active(false);
    }

    fn refresh(&self, sender: &ComponentSender<Self>) {
        while let Some(child) = self.segments_strip.first_child() {
            self.segments_strip.remove(&child);
        }

        let cuts = self.cuts.cuts();
        let has_segments = !cuts.is_empty();
        let pending = self.cuts.pending();

        for cut in cuts {
            self.segments_strip
                .append(&build_segment_chip(cut, sender, &self.labels));
        }

        // Chips and the hint share the middle slot: chips once cuts exist, the
        // hint (with the pending mark) otherwise.
        let show_chips = has_segments && pending.is_none();
        self.segments_scroll.set_visible(show_chips);
        self.hint_label.set_visible(!show_chips);
        self.count_label.set_visible(has_segments);
        self.count_label.set_label(&format!("{} ✂", cuts.len()));
        self.hint_label.set_label(&match pending {
            Some(mark) => self
                .labels
                .cut_start_template
                .replace("{t}", &time::playback_time(mark)),
            None if has_segments => self.labels.mark_more_cuts_or_export.clone(),
            None => self.labels.mark_hint.clone(),
        });
        self.export_button.set_sensitive(has_segments);

        let _ = sender.output(TrimBarOutput::SegmentsChanged {
            segments: cuts
                .iter()
                .map(|cut| (cut.id, cut.start, cut.end))
                .collect(),
            pending,
        });
    }
}

impl Component for TrimBar {
    type Init = TrimBarInit;
    type Input = TrimBarInput;
    type Output = TrimBarOutput;
    type CommandOutput = ();
    type Root = gtk::Box;
    type Widgets = ();

    fn init_root() -> Self::Root {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        root.set_valign(gtk::Align::Center);
        root
    }

    fn init(
        TrimBarInit { labels, css_class }: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        root.add_css_class(css_class);

        let mark_button = tooltip::labeled_icon_button(
            "bookmark-new-symbolic",
            &labels.mark,
            &labels.mark_tooltip,
            &["flat"],
        );
        mark_button.connect_clicked(gtk::glib::clone!(
            #[strong]
            sender,
            move |_| {
                let _ = sender.input_sender().send(TrimBarInput::MarkHere);
            }
        ));

        let clear_button = tooltip::icon_button(
            "user-trash-symbolic",
            &labels.clear_cuts,
            &["flat", "circular"],
        );
        clear_button.connect_clicked(gtk::glib::clone!(
            #[strong]
            sender,
            move |_| {
                let _ = sender.input_sender().send(TrimBarInput::ClearSegments);
            }
        ));

        let play_selection_button = tooltip::icon_toggle_button(
            "media-playlist-repeat-symbolic",
            &labels.play_only_marked_cuts,
            false,
            &["flat", "circular"],
        );
        play_selection_button.connect_toggled(gtk::glib::clone!(
            #[strong]
            sender,
            move |button| {
                let _ = sender.output(TrimBarOutput::PlaySelection(button.is_active()));
            }
        ));

        let count_label = gtk::Label::builder()
            .css_classes(["dim-label", "caption"])
            .visible(false)
            .build();
        let hint_label = gtk::Label::builder()
            .label(&labels.mark_hint)
            .css_classes(["dim-label", "caption"])
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .xalign(0.0)
            .hexpand(true)
            .build();

        let segments_strip = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let segments_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .hexpand(true)
            .visible(false)
            .child(&segments_strip)
            .build();

        let middle = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        middle.set_hexpand(true);
        middle.append(&hint_label);
        middle.append(&segments_scroll);

        let export_button = build_button(
            &BigButtonContentSpec::new("document-save-symbolic", labels.export.clone())
                .tooltip(labels.export_tooltip.clone())
                .css_classes(["suggested-action", "pill"]),
        );
        export_button.set_sensitive(false);
        export_button.connect_clicked(gtk::glib::clone!(
            #[strong]
            sender,
            move |_| {
                let _ = sender.input_sender().send(TrimBarInput::RequestExport);
            }
        ));

        let exit_button = tooltip::icon_button(
            "window-close-symbolic",
            &labels.exit_trim_mode,
            &["flat", "circular"],
        );
        exit_button.connect_clicked(gtk::glib::clone!(
            #[strong]
            sender,
            move |_| {
                let _ = sender.output(TrimBarOutput::Exit);
            }
        ));

        root.append(&mark_button);
        root.append(&clear_button);
        root.append(&play_selection_button);
        root.append(&middle);
        root.append(&count_label);
        root.append(&export_button);
        root.append(&exit_button);

        let model = Self {
            labels,
            file: String::new(),
            cuts: CutList::default(),
            other_files: HashMap::new(),
            playhead: 0.0,
            segments_strip,
            segments_scroll,
            hint_label,
            count_label,
            export_button,
            play_selection_button,
        };
        model.refresh(&sender);

        ComponentParts { model, widgets: () }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            TrimBarInput::ShowFile(file) => self.show_file(file),
            TrimBarInput::SetDuration(duration) => {
                self.cuts.set_duration(duration);
            }
            TrimBarInput::SetPlayhead(playhead) => {
                self.playhead = playhead;
                return;
            }
            TrimBarInput::MarkHere => {
                self.cuts.mark(self.playhead);
            }
            TrimBarInput::DeleteSegment(id) => {
                self.cuts.delete(id);
            }
            TrimBarInput::ClearSegments => {
                self.cuts.clear();
            }
            TrimBarInput::SetSegmentTimes(id, start, end) => {
                self.cuts.set_cut_times(id, start, end);
            }
            TrimBarInput::RequestExport => {
                let ranges = self.cuts.ranges();
                if !ranges.is_empty() {
                    let _ = sender.output(TrimBarOutput::ExportRequested { ranges });
                }
                return;
            }
            TrimBarInput::StopPlaySelection => {
                self.play_selection_button.set_active(false);
                return;
            }
        }
        self.refresh(&sender);
    }
}

/// One cut's chip: its times (opens the time editor) and a remove button.
fn build_segment_chip(
    segment: &Cut,
    sender: &ComponentSender<TrimBar>,
    labels: &TrimBarLabels,
) -> gtk::Box {
    let chip = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    chip.add_css_class("card");
    chip.set_margin_top(2);
    chip.set_margin_bottom(2);

    let label = format!(
        "{} – {}",
        time::playback_time(segment.start),
        time::playback_time(segment.end)
    );
    let edit_button = gtk::Button::builder()
        .label(&label)
        .css_classes(["flat", "caption"])
        .build();
    edit_button.set_tooltip_text(Some(&labels.edit_cut_times));
    // GTK labels the button by its label child, which outranks the name below.
    edit_button.reset_relation(gtk::AccessibleRelation::LabelledBy);
    edit_button.update_property(&[gtk::accessible::Property::Label(&format!(
        "{}: {label}",
        labels.edit_cut
    ))]);
    {
        let sender = sender.clone();
        let segment = *segment;
        edit_button.connect_clicked(move |_| {
            let _ = sender.output(TrimBarOutput::EditSegment {
                id: segment.id,
                start: segment.start,
                end: segment.end,
            });
        });
    }

    let delete_button =
        tooltip::icon_button("window-close-symbolic", &labels.remove_this_cut, &["flat"]);
    {
        let sender = sender.clone();
        let id = segment.id;
        delete_button.connect_clicked(move |_| {
            let _ = sender.input_sender().send(TrimBarInput::DeleteSegment(id));
        });
    }

    chip.append(&edit_button);
    chip.append(&delete_button);
    chip
}
