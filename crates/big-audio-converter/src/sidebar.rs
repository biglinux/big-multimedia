//! The options, as rows that show their value and open a card to change it.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use big_converter_ui::{Choice, OptionCards, OptionRow, option_list};
use big_gtk_kit::hover_card::CardEvent;
use big_media_components::audio::labels::bitrate_kbps_label_from_bps;
use big_media_convert::{Channels, Format};
use big_media_data::i18n::{i18n, ni18n, pi18n};
use big_relm4_components::text::one_decimal;

use crate::choices::{COMPRESSOR_STEPS, Choices, FORMATS, sample_rates};
use crate::pause_card::{PauseAct, PauseCard, percent_label};
use crate::pauses::Stage;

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

/// The rows, their cards and what the cards hold.
pub struct Sidebar {
    rows: Vec<OptionRow>,
    cards: OptionCards,
    precision: adw::SwitchRow,
    follows_channels: adw::SwitchRow,
    pauses: PauseCard,
    copy_notice: gtk::Label,
    /// The format whose qualities and rates the tiles offer.
    offered: Cell<Option<Format>>,
    emit: Rc<dyn Fn(Event)>,
}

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
        let mut carded = Vec::new();
        for (setting, icon, title, description) in descriptions() {
            let row = OptionRow::new(icon, &title);
            let extra = match setting {
                Setting::Format => vec![precision.upcast_ref()],
                Setting::Quality => vec![follows_channels.upcast_ref()],
                _ => Vec::new(),
            };
            if setting == Setting::Pauses {
                row.grid().attach(pauses.widget(), 0, 0, 1, 1);
            }
            carded.push((row.row().clone(), row.card(&description, &extra)));
            rows.push(row);
        }

        let output = option_list();
        let cuts = option_list();
        for (index, row) in rows.iter().enumerate() {
            let is_cut = index >= Setting::Pauses as usize;
            (if is_cut { &cuts } else { &output }).append(row.row());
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
        let card = Rc::clone(&emit);
        let cards = OptionCards::new(layer, &column, carded, move |event| {
            card(Event::Card(event));
        });
        let sidebar = Self {
            rows,
            cards,
            precision,
            follows_channels,
            pauses,
            copy_notice,
            offered: Cell::new(None),
            emit,
        };
        sidebar.offer_fixed_choices();
        sidebar
    }

    /// The scrolling column of rows.
    #[must_use]
    pub fn widget(&self) -> &gtk::ScrolledWindow {
        self.cards.widget()
    }

    /// Open, keep or close a card.
    pub fn handle(&mut self, event: CardEvent) {
        match event {
            // A click is the change itself where there are only two states.
            CardEvent::Activated(index)
                if index == Setting::StandardVolume as usize || index == Setting::Join as usize =>
            {
                self.rows[index].take_other();
            }
            _ => self.cards.handle(event),
        }
    }

    /// Close the open card.
    pub fn close(&mut self) {
        self.cards.close();
    }

    fn row(&self, setting: Setting) -> &OptionRow {
        &self.rows[setting as usize]
    }

    fn offer_fixed_choices(&self) {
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
            Choice {
                name: name.to_owned(),
                detail: capitalized(detail),
                change: Change::Format(format),
            }
        });
        self.offer(Setting::Format, formats.collect(), 2, &[6]);
        self.offer(
            Setting::Channels,
            vec![
                Choice::plain(i18n("Original"), Change::Channels(None)),
                Choice::plain(i18n("Mono"), Change::Channels(Some(Channels::Mono))),
                Choice::plain(i18n("Stereo"), Change::Channels(Some(Channels::Stereo))),
            ],
            2,
            &[0],
        );
        let either = |setting, names: [String; 2], change: fn(bool) -> Change| {
            let [first, second] = names;
            let choices = vec![
                Choice::plain(first, change(false)),
                Choice::plain(second, change(true)),
            ];
            self.offer(setting, choices, 2, &[]);
        };
        either(Setting::StandardVolume, off_on(), Change::StandardVolume);
        either(Setting::CutUse, cut_uses(), Change::RemovesCuts);
        either(Setting::CutOrder, cut_orders(), Change::MarkedOrder);
        either(Setting::CutOutput, cut_outputs(), Change::JoinsCuts);
        either(Setting::Join, off_on(), Change::JoinsFiles);
        let steps = compressor_steps().into_iter().zip(0..);
        let steps = steps.map(|(name, step)| Choice::plain(name, Change::Compressor(step)));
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
            Choice {
                name: bitrate_label(bitrate),
                detail,
                change: Change::Bitrate(bitrate),
            }
        });
        self.offer(Setting::Quality, qualities.collect(), 2, &[]);
        let rates = sample_rates(format)
            .iter()
            .map(|&rate| Choice::plain(hertz(rate), Change::SampleRate(Some(rate))));
        let original = Choice::plain(i18n("Original"), Change::SampleRate(None));
        let rates = std::iter::once(original).chain(rates);
        self.offer(Setting::SampleRate, rates.collect(), 3, &[0]);
    }

    /// Fill the card of `setting` with `choices` in `columns`, those at `wide`
    /// a line each.
    fn offer(&self, setting: Setting, choices: Vec<Choice<Change>>, columns: i32, wide: &[usize]) {
        let emit = Rc::clone(&self.emit);
        let chosen = move |change| emit(Event::Change(change));
        self.row(setting).offer(choices, columns, wide, chosen);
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
        self.row(Setting::Format)
            .show(place.unwrap_or(0), &short, None);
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
        self.row(Setting::Quality).show(place, &label, None);
        // Nothing to choose, and the value says why.
        let quality_row = self.row(Setting::Quality).row();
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
        self.row(Setting::Channels).show(place, &label, kept);
        let rate = choices.usable_sample_rate();
        let place = sample_rates(format)
            .iter()
            .position(|&other| Some(other) == rate);
        let label = rate.map_or_else(|| i18n("Original"), hertz);
        let place = place.map_or(0, |place| place + 1);
        self.row(Setting::SampleRate).show(place, &label, kept);
        let volume = usize::from(choices.standard_volume);
        self.row(Setting::StandardVolume)
            .show(volume, &off_on()[volume], kept);
        self.row(Setting::StandardVolume)
            .mark_applied(volume > 0 && !is_copy);
        let step = choices.compressor;
        self.row(Setting::Compressor)
            .show(step, &compressor_steps()[step], kept);
        self.row(Setting::Compressor)
            .mark_applied(step > 0 && !is_copy);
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
        self.row(Setting::Pauses)
            .show(0, &value, unavailable.as_deref());
        self.row(Setting::Pauses)
            .mark_applied(matches!(stage, Stage::Marked { .. }));
    }

    fn show_cuts(&self, choices: &Choices, session: Session) {
        let removes = session.removes_cuts;
        let either = |setting, is_second, names: [String; 2], unavailable: Option<String>| {
            let index = usize::from(is_second);
            self.row(setting)
                .show(index, &names[index], unavailable.as_deref());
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
        self.row(Setting::Join).row().is_sensitive()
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

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::time::{Duration, Instant};

    use gtk::glib;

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
        let row = sidebar.rows[last].row().clone();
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
