//! The options, as rows that show their value and open a card to change it.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use big_gtk_kit::hover_card::{CardEvent, HoverCards};
use big_gtk_kit::side_card::{ValueRow, tile};
use big_gtk_kit::widget_tree::{children, descendants};
use big_media_components::audio::labels::bitrate_kbps_label_from_bps;
use big_media_convert::{Channels, Format};
use big_media_data::i18n::{i18n, ni18n, pi18n};
use big_relm4_components::text::one_decimal;
use gtk::glib;

use crate::choices::{COMPRESSOR_STEPS, Choices, FORMATS, sample_rates};
use crate::pause_card::{PauseAct, PauseCard, percent_label};
use crate::pauses::Stage;

/// Rows moving under a still pointer are not the pointer reaching them.
const SCROLL_QUIET: Duration = Duration::from_millis(300);

/// A change made in the sidebar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Change {
    /// The kind of file.
    Format(Format),
    /// In kbit/s.
    Bitrate(u32),
    /// The bitrate is for two channels.
    BitrateFollowsChannels(bool),
    /// `None` keeps the source's.
    Channels(Option<Channels>),
    /// In Hz; `None` keeps the source's.
    SampleRate(Option<u32>),
    /// Floating-point sound may become 24-bit FLAC.
    PrecisionLoss(bool),
    /// Bring every file to the same loudness.
    StandardVolume(bool),
    /// Place in [`crate::choices::COMPRESSOR_STEPS`].
    Compressor(usize),
    /// Take the marked parts out instead of keeping them.
    RemovesCuts(bool),
    /// Keep the order the parts were marked in.
    MarkedOrder(bool),
    /// The parts of a file go into one file.
    JoinsCuts(bool),
    /// All files become one.
    JoinsFiles(bool),
    /// The least pause to remove, in seconds.
    PauseLength(f64),
    /// How clear a voice must be, from 1 to 5.
    VoiceSensitivity(u8),
}

/// What the sidebar asks of the window.
#[derive(Debug, Clone, Copy)]
pub enum Event {
    /// A choice was made.
    Change(Change),
    /// Something was asked of the search for pauses.
    Pauses(PauseAct),
    /// Pass it to [`Sidebar::handle`].
    Card(CardEvent),
}

/// What the rows show besides the saved choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Session {
    /// The marked parts are taken out.
    pub removes_cuts: bool,
    /// All files become one, where that is possible.
    pub joins_files: bool,
    /// Some file has marked parts.
    pub has_cuts: bool,
    /// Files in the queue.
    pub files: usize,
}

impl Session {
    /// Whether Convert makes one file of the queue.
    #[must_use]
    pub fn is_joining(self, format: Format) -> bool {
        self.joins_files && self.files > 1 && format != Format::Original
    }
}

/// The rows in the order they show, which is the order of their cards.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Setting {
    Format,
    Quality,
    Channels,
    SampleRate,
    StandardVolume,
    Compressor,
    Pauses,
    CutUse,
    CutOrder,
    CutOutput,
    Join,
}

struct Row {
    row: ValueRow,
    /// The choices of its card, or whatever else the card holds.
    tiles: gtk::Grid,
}

/// The rows, their cards and what the cards hold.
pub struct Sidebar {
    widget: gtk::ScrolledWindow,
    rows: Vec<Row>,
    cards: HoverCards,
    precision: adw::SwitchRow,
    follows_channels: adw::SwitchRow,
    pauses: PauseCard,
    copy_notice: gtk::Label,
    /// The format whose qualities and rates the tiles offer.
    offered: Cell<Option<Format>>,
    scrolled_at: Rc<Cell<Option<Instant>>>,
    /// Set while a row is brought into view for its card, which stays.
    is_revealing: Rc<Cell<bool>>,
    emit: Rc<dyn Fn(Event)>,
}

/// A choice: its name, what tells it apart, and the change it makes.
type Choice = (String, String, Change);

impl Sidebar {
    /// The rows, their cards on `layer`, which covers the window.
    pub fn new(layer: &gtk::Overlay, emit: impl Fn(Event) + 'static) -> Self {
        let emit: Rc<dyn Fn(Event)> = Rc::new(emit);
        let precision = switch_row(
            &i18n("Allow Conversion to 24-Bit PCM"),
            &i18n(
                "Only for floating-point audio saved as FLAC. It lowers the precision. WAV keeps the original as it is.",
            ),
            Change::PrecisionLoss,
            &emit,
        );
        let follows_channels = switch_row(
            &i18n("Adjust to the Number of Channels"),
            &i18n(
                "The quality above is for stereo. Mono uses half of it, and 5.1 three times as much.",
            ),
            Change::BitrateFollowsChannels,
            &emit,
        );

        let pauses = PauseCard::new(&emit);

        let mut rows = Vec::new();
        let mut contents = Vec::new();
        for (setting, icon, title, description) in descriptions() {
            let row = ValueRow::new(icon, &title);
            // The row stretches its icon, whose background is a circle.
            for image in descendants(&row.row).filter(ObjectExt::is::<gtk::Image>) {
                image.set_valign(gtk::Align::Center);
            }
            let tiles = gtk::Grid::builder()
                .row_spacing(6)
                .column_spacing(6)
                .column_homogeneous(true)
                .accessible_role(gtk::AccessibleRole::Group)
                .build();
            tiles.update_property(&[gtk::accessible::Property::Label(&title)]);
            let extra = match setting {
                Setting::Format => Some(&precision),
                Setting::Quality => Some(&follows_channels),
                _ => None,
            };
            if setting == Setting::Pauses {
                tiles.attach(pauses.widget(), 0, 0, 1, 1);
            }
            contents.push(card_content(&description, &tiles, extra));
            rows.push(Row { row, tiles });
        }

        let output = list();
        let cuts = list();
        for (index, row) in rows.iter().enumerate() {
            let is_cut = index >= Setting::Pauses as usize;
            (if is_cut { &cuts } else { &output }).append(&row.row.row);
            let activated = Rc::clone(&emit);
            row.row
                .row
                .connect_activated(move |_| activated(Event::Card(CardEvent::Activated(index))));
        }
        let copy_notice = gtk::Label::builder()
            .label(i18n(
                "The original format keeps the encoded audio. Cuts follow packet boundaries and may not match the exact times. Effects are bypassed in preview and export.",
            ))
            .wrap(true)
            .xalign(0.0)
            .visible(false)
            .css_classes(["dimmed", "caption"])
            .build();
        let heading = gtk::Label::builder()
            .label(i18n("Cuts"))
            .xalign(0.0)
            .margin_top(6)
            .css_classes(["heading"])
            .build();
        let column = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_start(12)
            .margin_end(12)
            .margin_top(12)
            .margin_bottom(12)
            .build();
        column.append(&output);
        column.append(&copy_notice);
        column.append(&heading);
        column.append(&cuts);
        let widget = gtk::ScrolledWindow::builder()
            .child(&column)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();

        let scrolled_at = Rc::new(Cell::new(None));
        let is_revealing = Rc::new(Cell::new(false));
        widget.vadjustment().connect_value_changed({
            let scrolled_at = Rc::clone(&scrolled_at);
            let is_revealing = Rc::clone(&is_revealing);
            let emit = Rc::clone(&emit);
            move |_| {
                if is_revealing.get() {
                    return;
                }
                scrolled_at.set(Some(Instant::now()));
                emit(Event::Card(CardEvent::Close));
            }
        });
        let card_rows = rows.iter().map(|row| row.row.row.clone().upcast());
        let card = Rc::clone(&emit);
        let cards = HoverCards::new(layer, card_rows.collect(), contents, move |event| {
            card(Event::Card(event));
        });
        let sidebar = Self {
            widget,
            rows,
            cards,
            precision,
            follows_channels,
            pauses,
            copy_notice,
            offered: Cell::new(None),
            scrolled_at,
            is_revealing,
            emit,
        };
        sidebar.offer_fixed_choices();
        sidebar
    }

    /// The scrolling column of rows.
    #[must_use]
    pub fn widget(&self) -> &gtk::ScrolledWindow {
        &self.widget
    }

    /// Open, keep or close a card.
    pub fn handle(&mut self, event: CardEvent) {
        let is_quiet = |at: Instant| at.elapsed() >= SCROLL_QUIET;
        match event {
            CardEvent::Entered(_) if !self.scrolled_at.get().is_none_or(is_quiet) => return,
            // A click is the change itself where there are only two states.
            CardEvent::Activated(index)
                if index == Setting::StandardVolume as usize || index == Setting::Join as usize =>
            {
                let tiles = self.tiles(index);
                if let Some(other) = tiles.iter().find(|tile| !tile.is_active()) {
                    other.set_active(true);
                }
                return;
            }
            CardEvent::Activated(index) => self.reveal(index),
            _ => {}
        }
        if self.cards.handle(event)
            && let Some(open) = self.cards.open()
        {
            if let Some(chosen) = self.tiles(open).iter().find(|tile| tile.is_active()) {
                chosen.grab_focus();
            } else {
                self.rows[open]
                    .tiles
                    .child_focus(gtk::DirectionType::TabForward);
            }
        }
    }

    /// Bring a row cut by the edge into view at once. GTK does it for the
    /// focus a click gives, but over several frames, each closing the card.
    fn reveal(&self, index: usize) {
        let Some(bounds) = self.rows[index].row.row.compute_bounds(&self.widget) else {
            return;
        };
        let (top, bottom) = (
            f64::from(bounds.y()),
            f64::from(bounds.y() + bounds.height()),
        );
        let scroll = self.widget.vadjustment();
        let past = (bottom - scroll.page_size()).max(0.0) + top.min(0.0);
        self.is_revealing.set(true);
        scroll.set_value(scroll.value() + past);
        self.is_revealing.set(false);
    }

    /// Close the open card.
    pub fn close(&mut self) {
        self.cards.close();
    }

    fn tiles(&self, row: usize) -> Vec<gtk::CheckButton> {
        children(&self.rows[row].tiles)
            .filter_map(|child| child.downcast().ok())
            .collect()
    }

    fn row(&self, setting: Setting) -> &Row {
        &self.rows[setting as usize]
    }

    fn offer_fixed_choices(&self) {
        let plain = |name: String, change| (name, String::new(), change);
        let formats = [
            i18n("MP3 — plays everywhere"),
            i18n("M4A — good quality in small files"),
            i18n("Opus — smallest files, great for voice"),
            i18n("FLAC — lossless, smaller than WAV"),
            i18n("WAV — uncompressed"),
            i18n("Ogg Vorbis — open format"),
            i18n("Keep the original format — no conversion, no effects"),
        ];
        let formats = formats.iter().zip(FORMATS).map(|(label, (format, _))| {
            let (name, detail) = label.split_once(" — ").unwrap_or((label, ""));
            (name.to_owned(), capitalized(detail), Change::Format(format))
        });
        self.offer(Setting::Format, formats.collect(), 2, &[6]);
        self.offer(
            Setting::Channels,
            vec![
                plain(i18n("Original"), Change::Channels(None)),
                plain(i18n("Mono"), Change::Channels(Some(Channels::Mono))),
                plain(i18n("Stereo"), Change::Channels(Some(Channels::Stereo))),
            ],
            2,
            &[0],
        );
        let either = |setting, names: [String; 2], change: fn(bool) -> Change| {
            let [first, second] = names;
            let choices = vec![plain(first, change(false)), plain(second, change(true))];
            self.offer(setting, choices, 2, &[]);
        };
        either(Setting::StandardVolume, off_on(), Change::StandardVolume);
        either(Setting::CutUse, cut_uses(), Change::RemovesCuts);
        either(Setting::CutOrder, cut_orders(), Change::MarkedOrder);
        either(Setting::CutOutput, cut_outputs(), Change::JoinsCuts);
        either(Setting::Join, off_on(), Change::JoinsFiles);
        let steps = compressor_steps().into_iter().zip(0..);
        let steps = steps.map(|(name, step)| plain(name, Change::Compressor(step)));
        self.offer(Setting::Compressor, steps.collect(), 2, &[]);
    }

    /// The qualities and sample rates `format` has.
    fn offer_for(&self, format: Format) {
        if self.offered.replace(Some(format)) == Some(format) {
            return;
        }
        let qualities = format.bitrates().iter().map(|&bitrate| {
            // Kilobits a second to megabytes a minute.
            let size = one_decimal(f64::from(bitrate) * 60.0 / 8.0 / 1000.0);
            let detail = i18n("{quality}, about {size} MB per minute")
                .replace("{quality}", &quality(format, bitrate))
                .replace("{size}", &size);
            (bitrate_label(bitrate), detail, Change::Bitrate(bitrate))
        });
        self.offer(Setting::Quality, qualities.collect(), 2, &[]);
        let rates = sample_rates(format)
            .iter()
            .map(|&rate| (hertz(rate), String::new(), Change::SampleRate(Some(rate))));
        let original = (i18n("Original"), String::new(), Change::SampleRate(None));
        let rates = std::iter::once(original).chain(rates);
        self.offer(Setting::SampleRate, rates.collect(), 3, &[0]);
    }

    /// Fill the card of `setting` with `choices` in `columns`, those at `wide`
    /// a line each.
    fn offer(&self, setting: Setting, choices: Vec<Choice>, columns: i32, wide: &[usize]) {
        let grid = &self.row(setting).tiles;
        for old in children(grid).collect::<Vec<_>>() {
            grid.remove(&old);
        }
        let mut group: Option<gtk::CheckButton> = None;
        let (mut column, mut line) = (0, 0);
        for (index, (name, detail, change)) in choices.into_iter().enumerate() {
            let tile = tile(&name, &detail);
            tile.set_group(group.as_ref());
            let emit = Rc::clone(&self.emit);
            tile.connect_toggled(move |tile| {
                if tile.is_active() {
                    emit(Event::Change(change));
                }
            });
            let is_wide = wide.contains(&index);
            if is_wide && column > 0 {
                (column, line) = (0, line + 1);
            }
            let span = if is_wide { columns } else { 1 };
            grid.attach(&tile, column, line, span, 1);
            column += span;
            if column >= columns {
                (column, line) = (0, line + 1);
            }
            group = Some(tile);
        }
    }

    /// Show `choices` and `session` on the rows and in their cards.
    pub fn show(&self, choices: &Choices, session: Session) {
        let format = choices.format;
        self.offer_for(format);
        let is_copy = format == Format::Original;

        let place = FORMATS.iter().position(|(other, _)| *other == format);
        let short = match format {
            Format::Mp3 => "MP3".to_owned(),
            Format::M4a => "M4A".to_owned(),
            Format::Opus => "Opus".to_owned(),
            Format::Flac => "FLAC".to_owned(),
            Format::Wav => "WAV".to_owned(),
            Format::Ogg => "Ogg".to_owned(),
            Format::Original => i18n("Original"),
        };
        self.present(Setting::Format, place.unwrap_or(0), &short, None);
        self.precision.set_visible(format == Format::Flac);
        self.precision.set_active(choices.allow_precision_loss);

        let (place, label) = match choices.usable_bitrate() {
            Some(bitrate) => {
                let place = format.bitrates().iter().position(|&other| other == bitrate);
                let label = format!("{} · {}", quality(format, bitrate), bitrate_label(bitrate));
                (place.unwrap_or(0), label)
            }
            None if is_copy => (0, i18n("Original")),
            None => (0, i18n("Lossless")),
        };
        self.present(Setting::Quality, place, &label, None);
        // Nothing to choose, and the value says why.
        let quality_row = &self.row(Setting::Quality).row.row;
        quality_row.set_sensitive(!format.bitrates().is_empty());
        self.follows_channels
            .set_active(choices.bitrate_follows_channels);

        let kept = is_copy.then(|| i18n("The original format keeps the audio as it is."));
        let kept = kept.as_deref();
        let (place, label) = match choices.channels {
            None => (0, i18n("Original")),
            Some(Channels::Mono) => (1, i18n("Mono")),
            Some(Channels::Stereo) => (2, i18n("Stereo")),
        };
        self.present(Setting::Channels, place, &label, kept);
        let rate = choices.usable_sample_rate();
        let place = sample_rates(format)
            .iter()
            .position(|&other| Some(other) == rate);
        let label = rate.map_or_else(|| i18n("Original"), hertz);
        let place = place.map_or(0, |place| place + 1);
        self.present(Setting::SampleRate, place, &label, kept);
        let volume = usize::from(choices.standard_volume);
        self.present(Setting::StandardVolume, volume, &off_on()[volume], kept);
        self.mark_applied(Setting::StandardVolume, volume > 0 && !is_copy);
        let step = choices.compressor;
        self.present(Setting::Compressor, step, &compressor_steps()[step], kept);
        self.mark_applied(Setting::Compressor, step > 0 && !is_copy);
        self.copy_notice.set_visible(is_copy);

        self.show_cuts(choices, session);
    }

    /// Show where the search for pauses stands, with its `choices`.
    pub fn show_pauses(&self, choices: &Choices, stage: &Stage<'_>) {
        self.pauses.show(choices, stage);
        let value = match stage {
            Stage::Searching(percent) => percent_label(*percent),
            Stage::Failed(_) => i18n("Failed"),
            Stage::Marked { parts, .. } => {
                ni18n("{count} segment", "{count} segments", *parts as u64)
                    .replace("{count}", &parts.to_string())
            }
            _ => i18n("Off"),
        };
        let unavailable = (*stage == Stage::NoFile).then(|| i18n("Add a file first."));
        self.present(Setting::Pauses, 0, &value, unavailable.as_deref());
        self.mark_applied(Setting::Pauses, matches!(stage, Stage::Marked { .. }));
    }

    fn show_cuts(&self, choices: &Choices, session: Session) {
        let removes = session.removes_cuts;
        let either = |setting, is_second, names: [String; 2], unavailable: Option<String>| {
            let index = usize::from(is_second);
            self.present(setting, index, &names[index], unavailable.as_deref());
        };
        let unmarked = (!session.has_cuts).then(|| i18n("Mark a segment on the waveform first."));
        either(Setting::CutUse, removes, cut_uses(), unmarked);

        let unmarked = (!session.has_cuts).then(|| i18n("Mark a segment first."));
        let in_order = removes.then(|| i18n("Removing keeps the timeline order."));
        either(
            Setting::CutOrder,
            choices.in_marked_order,
            cut_orders(),
            unmarked.clone().or(in_order),
        );
        let single = removes.then(|| i18n("Removing leaves a single file."));
        let joining = session
            .is_joining(choices.format)
            .then(|| i18n("Joining files makes one file of everything."));
        either(
            Setting::CutOutput,
            choices.joins_cuts,
            cut_outputs(),
            unmarked.or(single).or(joining),
        );
        let is_copy = choices.format == Format::Original;
        let copy = is_copy.then(|| i18n("The original format cannot join files"));
        let alone = (session.files < 2).then(|| i18n("Add another file to join them."));
        either(Setting::Join, session.joins_files, off_on(), copy.or(alone));
    }

    /// Whether the person may join the files.
    #[cfg(test)]
    pub fn can_join(&self) -> bool {
        self.row(Setting::Join).row.row.is_sensitive()
    }

    /// Show the choice at `index` of `setting`, named `value`; or
    /// `unavailable`, why it cannot be changed.
    fn present(&self, setting: Setting, index: usize, value: &str, unavailable: Option<&str>) {
        if let Some(tile) = self.tiles(setting as usize).get(index) {
            tile.set_active(true);
        }
        let shown = &self.row(setting).row;
        shown.set_value(if unavailable.is_none() { value } else { "" });
        shown.row.set_sensitive(unavailable.is_none());
        shown.row.set_subtitle(unavailable.unwrap_or_default());
    }

    /// Tell a row that changes the sound from those that do not.
    fn mark_applied(&self, setting: Setting, is_applied: bool) {
        let row = &self.row(setting).row.row;
        if is_applied {
            row.add_css_class("applied");
        } else {
            row.remove_css_class("applied");
        }
    }
}

fn off_on() -> [String; 2] {
    [i18n("Off"), i18n("On")]
}

fn cut_uses() -> [String; 2] {
    [i18n("Keep them"), i18n("Remove them")]
}

fn cut_orders() -> [String; 2] {
    [i18n("In timeline order"), i18n("In the order marked")]
}

fn cut_outputs() -> [String; 2] {
    [i18n("Separate files"), i18n("Join this file's segments")]
}

fn compressor_steps() -> [String; COMPRESSOR_STEPS.len()] {
    [
        i18n("Off"),
        pi18n("strength", "Light"),
        pi18n("strength", "Medium"),
        pi18n("strength", "Strong"),
    ]
}

fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

fn descriptions() -> [(Setting, &'static str, String, String); 11] {
    [
        (
            Setting::Format,
            "audio-x-generic-symbolic",
            i18n("Format"),
            i18n("If you are not sure, pick MP3. It plays on any device."),
        ),
        (
            Setting::Quality,
            "starred-symbolic",
            i18n("Quality"),
            i18n("The higher the bitrate, the better the sound and the bigger the file."),
        ),
        (
            Setting::Channels,
            "audio-speakers-symbolic",
            i18n("Channels"),
            i18n("Keep it on Original. Mono makes the file about half the size."),
        ),
        (
            Setting::SampleRate,
            "audio-card-symbolic",
            i18n("Sample rate"),
            i18n("Leave it on Original unless a device or website asks for a specific rate."),
        ),
        (
            Setting::StandardVolume,
            "power-profile-balanced-symbolic",
            i18n("Standard Volume"),
            i18n(
                "Evens out the volume between files, so when you play several in a row none sounds louder or quieter than the others.",
            ),
        ),
        (
            Setting::Compressor,
            "multimedia-volume-control-symbolic",
            i18n("Lift quiet parts"),
            i18n(
                "Works inside each file, making its quiet parts louder and its loud parts softer. Standard volume evens out whole files instead.",
            ),
        ),
        (
            Setting::Pauses,
            "big-audio-converter-remove-pauses-symbolic",
            i18n("Remove Pauses"),
            i18n("Finds the silences between sentences and leaves them out of the saved file."),
        ),
        (
            Setting::CutUse,
            "edit-cut-symbolic",
            i18n("Segments"),
            i18n(
                "Keep saves only the segments you marked. Remove takes them out and saves the rest.",
            ),
        ),
        (
            Setting::CutOrder,
            "view-sort-ascending-symbolic",
            i18n("Order"),
            i18n(
                "The segments can follow the audio from start to end, or the order in which you marked them.",
            ),
        ),
        (
            Setting::CutOutput,
            "document-save-symbolic",
            i18n("Save segments"),
            i18n("Each segment can become its own file, or they can all go into one."),
        ),
        (
            Setting::Join,
            "media-playlist-consecutive-symbolic",
            i18n("Join Into One File"),
            i18n(
                "Puts all the files in the queue into one, in the order they appear. It is named after the first file.",
            ),
        ),
    ]
}

/// How `bitrate` sounds, in a word.
fn quality(format: Format, bitrate: u32) -> String {
    match (format, bitrate) {
        (_, ..=32) => i18n("Voice only"),
        (Format::Opus, ..=64) => i18n("Good"),
        (Format::Opus, ..=128) => i18n("Very good"),
        (Format::Opus, _) => i18n("Best"),
        (_, ..=64) => i18n("Voice only"),
        (_, ..=96) => i18n("Fair"),
        (_, ..=128) => i18n("Good"),
        (_, ..=192) => i18n("Very good"),
        _ => i18n("Best"),
    }
}

fn bitrate_label(bitrate: u32) -> String {
    bitrate_kbps_label_from_bps(i64::from(bitrate) * 1000)
}

fn hertz(rate: u32) -> String {
    format!("{rate} Hz")
}

fn list() -> gtk::ListBox {
    gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build()
}

fn switch_row(
    title: &str,
    subtitle: &str,
    change: fn(bool) -> Change,
    emit: &Rc<dyn Fn(Event)>,
) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder()
        .title(title)
        .subtitle(subtitle)
        .build();
    let emit = Rc::clone(emit);
    row.connect_active_notify(move |row| emit(Event::Change(change(row.is_active()))));
    row
}

/// `description`, the tiles and, in a list of its own, a switch.
fn card_content(
    description: &str,
    tiles: &gtk::Grid,
    switch: Option<&adw::SwitchRow>,
) -> gtk::Widget {
    let about = gtk::Label::builder()
        .label(description)
        .xalign(0.0)
        .wrap(true)
        .max_width_chars(36)
        .css_classes(["dimmed"])
        .build();
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .css_classes(["side-card-content"])
        .build();
    content.append(&about);
    content.append(tiles);
    if let Some(switch) = switch {
        let list = list();
        list.append(switch);
        // The list goes with its only row.
        switch
            .bind_property("visible", &list, "visible")
            .flags(glib::BindingFlags::SYNC_CREATE)
            .build();
        content.append(&list);
    }
    let width = big_gtk_kit::side_card::CARD_WIDTH;
    adw::Clamp::builder()
        .child(&content)
        .maximum_size(width)
        .tightening_threshold(width)
        .build()
        .upcast()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// Guards: regression: a click on a row cut by the edge closed its card as
    /// the row scrolled into view.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn the_card_of_a_half_hidden_row_stays() {
        gtk::init().expect("GTK");
        adw::init().expect("libadwaita");
        let told = Rc::new(RefCell::new(Vec::new()));
        let layer = gtk::Overlay::new();
        let mut sidebar = Sidebar::new(&layer, {
            let told = Rc::clone(&told);
            move |event| told.borrow_mut().push(event)
        });
        layer.set_child(Some(sidebar.widget()));
        let window = gtk::Window::builder()
            .child(&layer)
            .default_width(900)
            .default_height(600)
            .build();
        window.present();
        let run = |sidebar: &mut Sidebar, time: Duration| {
            let end = Instant::now() + time;
            while Instant::now() < end {
                while glib::MainContext::default().iteration(false) {}
                for event in told.take() {
                    if let Event::Card(event) = event {
                        sidebar.handle(event);
                    }
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        run(&mut sidebar, Duration::from_millis(500));
        let last = Setting::Pauses as usize;
        let row = sidebar.rows[last].row.row.clone();
        let below = row.compute_bounds(&layer).unwrap();
        // Half the row under the edge.
        window.set_default_size(900, (below.y() + below.height() / 2.0) as i32);
        run(&mut sidebar, Duration::from_millis(500));

        row.grab_focus();
        sidebar.handle(CardEvent::Activated(last));
        run(&mut sidebar, Duration::from_millis(800));
        assert_eq!(sidebar.cards.open(), Some(last));
        let seen = row.compute_bounds(sidebar.widget()).unwrap();
        assert!(seen.y() + seen.height() <= sidebar.widget().height() as f32 + 1.0);
    }
}
