//! The options, as rows that show their value. The first three open a card
//! beside them, the others a dialog.

use std::rc::Rc;

use adw::prelude::*;
use big_converter_ui::{Choice, OptionCards, OptionRow, option_list};
use big_gtk_kit::hover_card::CardEvent;
use big_media_convert::names::SUBTITLES;
use big_media_convert::{Effects, Encoder, Fitting, Subtitles};
use big_media_data::i18n::{i18n, ni18n};

use crate::choices::{Choices, MODES, Mode, SoundUse};
use crate::controls::Change;
use crate::names;
use crate::presets::Listed;

/// What the rows with an arrow open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// How the picture is encoded.
    Picture,
    /// Choices made before, by the program or a person.
    Presets,
    /// How the sound is encoded.
    Sound,
    /// What changes in the sound.
    Effects,
    /// The largest file wanted.
    Size,
    /// What few people need.
    Extra,
}

/// What the sidebar asks of the window.
#[derive(Debug, Clone)]
pub enum Event {
    /// Something was chosen.
    Change(Change),
    /// Choose what this says.
    Preset(Rc<Listed>),
    /// Show this.
    Open(Page),
    /// Show the equalizer.
    Equalizer,
    /// Every option is to go back to its first value.
    Reset,
    /// Pass it to [`Sidebar::handle`].
    Card(CardEvent),
}

const SOUNDS: [SoundUse; 3] = [SoundUse::Copied, SoundUse::Encoded, SoundUse::None];

/// The rows, and the cards of those that have one.
pub struct Sidebar {
    mode: OptionRow,
    sound: OptionRow,
    /// None of the sounds is copied: they are put together.
    mixes_sounds: bool,
    /// In the card of the sound, while it is encoded.
    sound_encoding: adw::ButtonRow,
    subtitles: OptionRow,
    /// In the card of the subtitles: nothing else is made.
    only_subtitles: adw::SwitchRow,
    picture: OptionRow,
    presets: OptionRow,
    effects: OptionRow,
    size: OptionRow,
    extra: OptionRow,
    cards: OptionCards,
}

impl Sidebar {
    /// The rows, their cards on `layer`, which covers the window. They are for
    /// one video that has its sounds put together where `mixes_sounds`.
    pub fn new(layer: &gtk::Overlay, mixes_sounds: bool, emit: impl Fn(Event) + 'static) -> Self {
        let emit: Rc<dyn Fn(Event)> = Rc::new(emit);
        let chosen = {
            let emit = Rc::clone(&emit);
            move |change| emit(Event::Change(change))
        };
        let mode = OptionRow::new("video-x-generic-symbolic", &i18n("Video mode"));
        let modes = MODES.iter().map(|(mode, _)| {
            let (name, detail) = mode_names(*mode);
            let mode = *mode;
            let change = Change::new(move |choices| choices.set_mode(mode));
            Choice {
                name,
                detail,
                change,
            }
        });
        mode.offer(modes.collect(), 1, &[], chosen.clone());
        let sound = OptionRow::new("audio-x-generic-symbolic", &i18n("Audio Encoding"));
        let sounds = SOUNDS.iter().map(|&used| {
            Choice::plain(
                if mixes_sounds && used == SoundUse::Copied {
                    i18n("Automatic")
                } else {
                    sound_name(used)
                },
                Change::new(move |choices| choices.sound = used),
            )
        });
        sound.offer(sounds.collect(), 1, &[], chosen.clone());
        let sound_encoding = adw::ButtonRow::builder()
            .title(i18n("Codec, bitrate and channels…"))
            .end_icon_name("go-next-symbolic")
            .build();
        let subtitles = OptionRow::new("insert-text-symbolic", &i18n("Subtitles"));
        let kept = SUBTITLES.iter().map(|&(kept, _)| {
            Choice::plain(
                subtitles_name(kept),
                Change::new(move |choices| choices.subtitles = kept),
            )
        });
        subtitles.offer(kept.collect(), 1, &[], chosen.clone());
        let only_subtitles = adw::SwitchRow::builder()
            .title(subtitles_name(Subtitles::Alone))
            .build();
        only_subtitles.connect_active_notify(move |row| {
            let only = row.is_active();
            chosen(Change::new(move |choices| choices.only_subtitles = only));
        });

        let picture = OptionRow::new("emblem-system-symbolic", &i18n("Customize encoding…"));
        let presets = OptionRow::new("view-grid-symbolic", &i18n("Presets"));
        let effects = OptionRow::new("audio-volume-high-symbolic", &i18n("Audio Settings"));
        let size = OptionRow::new("drive-harddisk-symbolic", &i18n("Maximum size"));
        let extra = OptionRow::new("preferences-system-symbolic", &i18n("Extra"));
        let opens = |page| {
            let emit = Rc::clone(&emit);
            move || emit(Event::Open(page))
        };
        for (row, page) in [
            (&picture, Page::Picture),
            (&presets, Page::Presets),
            (&effects, Page::Effects),
            (&size, Page::Size),
            (&extra, Page::Extra),
        ] {
            let open = opens(page);
            row.row().connect_activated(move |_| open());
        }
        let open = opens(Page::Sound);
        sound_encoding.connect_activated(move |_| open());

        let column = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(16)
            .margin_start(12)
            .margin_end(12)
            .margin_top(12)
            .margin_bottom(12)
            .build();
        for rows in [
            &[&mode, &sound, &subtitles][..],
            &[&picture, &presets, &effects, &size, &extra],
        ] {
            let list = option_list();
            for row in rows {
                list.append(row.row());
            }
            column.append(&list);
        }
        let carded = vec![
            (
                mode.row().clone(),
                mode.card(&i18n("How the video is encoded."), &[]),
            ),
            (
                sound.row().clone(),
                sound.card(
                    &i18n("Choose what the converted video should contain."),
                    &[sound_encoding.upcast_ref()],
                ),
            ),
            (
                subtitles.row().clone(),
                subtitles.card(
                    &i18n("Configure how subtitles are handled during conversion."),
                    &[only_subtitles.upcast_ref()],
                ),
            ),
        ];
        let cards = OptionCards::new(layer, &column, carded, move |event| {
            emit(Event::Card(event));
        });
        Self {
            mode,
            sound,
            mixes_sounds,
            sound_encoding,
            subtitles,
            only_subtitles,
            picture,
            presets,
            effects,
            size,
            extra,
            cards,
        }
    }

    /// The scrolling column of rows.
    #[must_use]
    pub fn widget(&self) -> &gtk::ScrolledWindow {
        self.cards.widget()
    }

    /// Open, keep or close a card.
    pub fn handle(&mut self, event: CardEvent) {
        self.cards.handle(event);
    }

    /// Close the open card.
    pub fn close(&mut self) {
        self.cards.close();
    }

    /// Show `choices` on the rows and in their cards.
    pub fn show(&self, choices: &Choices) {
        // Files of text have none of the rest.
        let is_off = choices
            .only_subtitles
            .then(|| i18n("Off while only extracting subtitles"));
        let is_off = is_off.as_deref();
        let mode = choices.mode();
        let place = MODES.iter().position(|(other, _)| Some(*other) == mode);
        let preset = choices.preset.as_ref().map(|preset| preset.name());
        let told = match (mode, &preset) {
            (Some(mode), _) => mode_names(mode).0,
            (None, Some(preset)) => preset.clone(),
            (None, None) => i18n("Custom"),
        };
        self.mode.show(place, &told, is_off);
        self.presets
            .show(None, preset.as_deref().unwrap_or_default(), is_off);
        self.presets
            .mark_applied(preset.is_some() && is_off.is_none());

        let place = SOUNDS.iter().position(|used| *used == choices.sound);
        let told = match choices.sound {
            SoundUse::Copied if self.mixes_sounds => i18n("Automatic"),
            SoundUse::Copied => i18n("Copy without changes"),
            SoundUse::Encoded => {
                let codec = names::sound_codec(choices.sound_codec);
                format!("{} · {codec}", sound_name(choices.sound))
            }
            SoundUse::None => sound_name(choices.sound),
        };
        self.sound.show(place, &told, is_off);
        let is_encoded = choices.sound == SoundUse::Encoded;
        self.sound_encoding.set_visible(is_encoded);

        let place = SUBTITLES
            .iter()
            .position(|(kept, _)| *kept == choices.subtitles);
        let told = subtitles_name(choices.made_of_subtitles());
        self.subtitles.show(place, &told, None);
        self.subtitles.grid().set_sensitive(is_off.is_none());
        self.only_subtitles.set_active(choices.only_subtitles);

        self.picture.show(None, &picture_told(choices), is_off);
        let count = applied(&choices.effects());
        let told = if count == 0 {
            i18n("Disabled")
        } else {
            ni18n("{count} adjustment", "{count} adjustments", count as u64)
                .replace("{count}", &count.to_string())
        };
        let unavailable =
            (!is_encoded).then(|| i18n("Requires Audio Encoding to be set to Re-encode audio"));
        self.effects
            .show(None, &told, is_off.or(unavailable.as_deref()));
        self.effects.mark_applied(count > 0 && is_off.is_none());
        let mut told = names::limit(choices);
        let is_limited = choices.most_bytes().is_some();
        if is_limited && choices.fitting != Fitting::Automatic {
            told = format!("{told} · {}", names::fitting(choices.fitting));
        }
        self.size.show(None, &told, is_off);
        self.size.mark_applied(is_limited && is_off.is_none());

        let has_options = !choices.options.is_empty();
        let told = if has_options {
            choices.options.to_string()
        } else {
            i18n("No customizations")
        };
        self.extra.show(None, &told, None);
        self.extra.mark_applied(has_options);
    }
}

/// What each choice is called, and what tells it apart.
fn mode_names(mode: Mode) -> (String, String) {
    match mode {
        Mode::FastCopy => (i18n("Fast Copy"), i18n("No re-encoding, fastest")),
        Mode::Universal => (
            i18n("Universal"),
            format!(
                "{}\n{}",
                i18n("H.264, compatible with all devices"),
                i18n("Recommended")
            ),
        ),
        Mode::Efficient => (i18n("More Efficient"), i18n("H.265, better compression")),
        Mode::Smallest => (i18n("Smaller File"), i18n("AV1, best compression")),
    }
}

fn sound_name(used: SoundUse) -> String {
    match used {
        SoundUse::Copied => i18n("Copy without changes (fastest)"),
        SoundUse::Encoded => i18n("Re-encode audio"),
        SoundUse::None => i18n("Remove audio"),
    }
}

fn subtitles_name(kept: Subtitles) -> String {
    match kept {
        Subtitles::Beside => i18n("Extract as separate file"),
        Subtitles::Inside => i18n("Keep inside the video"),
        Subtitles::None => i18n("Remove"),
        Subtitles::Alone => i18n("Only Extract Subtitles"),
    }
}

/// "H.265 · High · MP4": what the mode does not tell, then the format.
fn picture_told(choices: &Choices) -> String {
    let mut parts = Vec::new();
    if let Some(codec) = choices.codec {
        if choices.mode().is_none() {
            parts.push(names::codec(codec).to_owned());
            parts.push(names::quality(choices.quality));
        }
        parts.push(names::format(choices.format).to_owned());
        parts.extend(choices.size.map(names::size));
        parts.extend(choices.rate.map(names::rate));
        if choices.encoder == Encoder::Processor {
            parts.push(i18n("Processor"));
        }
    } else {
        parts.push(names::format(choices.format).to_owned());
    }
    parts.join(" · ")
}

/// How many changes the sound gets.
fn applied(effects: &Effects) -> usize {
    [
        effects.noise.is_some(),
        effects.gate.is_some(),
        effects.low_cut.is_some(),
        effects.compressor.is_some(),
        effects.equalizer != Effects::NONE.equalizer,
        effects.standard_volume,
    ]
    .into_iter()
    .filter(|is_applied| *is_applied)
    .count()
}
