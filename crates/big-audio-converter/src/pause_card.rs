//! The card of Remove Pauses: what to look for, how far the search got and
//! what it found.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use big_media_components::text::decimal_text;
use big_media_data::i18n::{i18n, ni18n};
use big_media_runtime::audio_effects::{voice_detection_controls, voice_level_names};
use big_media_widgets::time::playback_time;

use crate::choices::Choices;
use crate::pauses::{LENGTHS, Pauses, Stage};
use crate::sidebar::{Change, Event};

/// What the card's buttons ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseAct {
    /// Look for the pauses of the file on screen.
    Find,
    /// Stop looking.
    Cancel,
    /// Give back the parts the speech replaced.
    Undo,
}

/// What the card holds.
pub struct PauseCard {
    group: adw::PreferencesGroup,
    length: adw::ActionRow,
    lengths: adw::ToggleGroup,
    /// Where the search stands, and its next step.
    status: adw::ActionRow,
    find: gtk::Button,
    cancel: gtk::Button,
    undo: gtk::Button,
    progress: gtk::ProgressBar,
    detection: gtk::ListBoxRow,
    sensitivity: gtk::Scale,
    /// Set while the controls show what is chosen, which is no choice.
    is_showing: Rc<Cell<bool>>,
}

/// `percent` as people read it.
pub fn percent_label(percent: u8) -> String {
    i18n("{percent}%").replace("{percent}", &percent.to_string())
}

impl PauseCard {
    /// The card; `emit` hears of what a person does in it.
    pub fn new(emit: &Rc<dyn Fn(Event)>) -> Self {
        let is_showing = Rc::new(Cell::new(false));
        let choose = {
            let (emit, is_showing) = (Rc::clone(emit), Rc::clone(&is_showing));
            Rc::new(move |change| {
                if !is_showing.get() {
                    emit(Event::Change(change));
                }
            })
        };
        let longer_than = i18n("Pauses longer than");
        let lengths = adw::ToggleGroup::builder()
            .valign(gtk::Align::Center)
            .build();
        for length in LENGTHS {
            let places = usize::from(length.fract() != 0.0);
            let label = i18n("{seconds} s").replace("{seconds}", &decimal_text(length, places));
            lengths.add(adw::Toggle::builder().label(label).build());
        }
        lengths.update_property(&[gtk::accessible::Property::Label(&longer_than)]);
        lengths.connect_active_notify({
            let choose = Rc::clone(&choose);
            move |lengths| {
                if let Some(&length) = LENGTHS.get(lengths.active() as usize) {
                    choose(Change::PauseLength(length));
                }
            }
        });
        let length = adw::ActionRow::builder().title(&longer_than).build();
        length.add_suffix(&lengths);

        // Errors and what was found are read in full.
        let status = adw::ActionRow::builder()
            .title_lines(0)
            .subtitle_lines(0)
            .use_markup(false)
            .build();
        let button = |label: String, act| {
            let button = gtk::Button::builder()
                .label(label)
                .valign(gtk::Align::Center)
                .build();
            let emit = Rc::clone(emit);
            button.connect_clicked(move |_| emit(Event::Pauses(act)));
            status.add_suffix(&button);
            button
        };
        let find = button(i18n("Find Pauses"), PauseAct::Find);
        let cancel = button(i18n("Cancel"), PauseAct::Cancel);
        let undo = button(i18n("Undo"), PauseAct::Undo);
        let progress = gtk::ProgressBar::builder()
            .margin_start(12)
            .margin_end(12)
            .margin_top(10)
            .margin_bottom(10)
            .build();
        progress.update_property(&[gtk::accessible::Property::Label(&i18n("Finding pauses"))]);

        let (heading, sensitivity) =
            voice_detection_controls(&i18n("Voice Sensitivity"), 3, 1, &voice_level_names());
        let help = i18n(
            "Sensitive keeps quiet or unusual voices and lets more noise and music through; strict removes more music and may cut faint words.",
        );
        sensitivity.update_property(&[gtk::accessible::Property::Description(&help)]);
        sensitivity.connect_value_changed(move |scale| {
            choose(Change::VoiceSensitivity(scale.value().round() as u8));
        });
        let detection = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .margin_start(12)
            .margin_end(12)
            .margin_top(10)
            .margin_bottom(10)
            .build();
        detection.append(&heading);
        detection.append(&sensitivity);
        detection.append(
            &gtk::Label::builder()
                .label(&help)
                .xalign(0.0)
                .wrap(true)
                .css_classes(["caption", "dimmed"])
                .build(),
        );
        // The keyboard goes straight to the slider.
        let detection = still_row(&detection);
        let bar = still_row(&progress);
        progress
            .bind_property("visible", &bar, "visible")
            .sync_create()
            .build();

        let group = adw::PreferencesGroup::new();
        group.add(&length);
        group.add(&status);
        group.add(&bar);
        // Chosen once, while the search is run for every file.
        group.add(&detection);
        Self {
            group,
            length,
            lengths,
            status,
            find,
            cancel,
            undo,
            progress,
            detection,
            sensitivity,
            is_showing,
        }
    }

    /// All of it.
    pub fn widget(&self) -> &adw::PreferencesGroup {
        &self.group
    }

    /// Show where the search stands, with its `choices`.
    pub fn show(&self, choices: &Choices, stage: &Stage<'_>) {
        let place = LENGTHS
            .iter()
            .position(|length| *length == choices.pause_length);
        self.is_showing.set(true);
        self.lengths.set_active(place.unwrap_or(1) as u32);
        self.sensitivity
            .set_value(f64::from(choices.voice_sensitivity));
        self.is_showing.set(false);

        let is_usable = !matches!(stage, Stage::NoFile | Stage::Missing);
        self.length.set_visible(is_usable);
        self.detection.set_visible(is_usable);
        let (title, subtitle, button) = self.told(stage);
        self.status.set_title(&title);
        self.status.set_subtitle(&subtitle);
        let had_focus = self.status.focus_child().is_some();
        for other in [&self.find, &self.cancel, &self.undo] {
            other.set_visible(Some(other) == button);
        }
        if let Some(button) = button.filter(|_| had_focus) {
            button.grab_focus();
        }
        let label = if matches!(stage, Stage::Failed(_)) {
            i18n("Try Again")
        } else {
            i18n("Find Pauses")
        };
        self.find.set_label(&label);
        if *stage == Stage::Ready {
            self.find.add_css_class("suggested-action");
        } else {
            self.find.remove_css_class("suggested-action");
        }
        self.progress
            .set_visible(matches!(stage, Stage::Searching(_)));
        if let Stage::Searching(percent) = stage {
            self.progress.set_fraction(f64::from(*percent) / 100.0);
        }
    }

    /// What to say of `stage`, and the button of its next step.
    fn told(&self, stage: &Stage<'_>) -> (String, String, Option<&gtk::Button>) {
        let nothing = String::new;
        match stage {
            Stage::NoFile => (i18n("Open a file to find its pauses"), nothing(), None),
            Stage::Missing => {
                let title = i18n("Unavailable: install {package}");
                (
                    title.replace("{package}", "dpdfnet-native"),
                    nothing(),
                    None,
                )
            }
            Stage::Ready => (
                i18n("Takes about a minute for each hour of audio."),
                i18n("Made for speech. Pauses are found on the voice cleaned by DPDFNet."),
                Some(&self.find),
            ),
            Stage::Searching(percent) => {
                let title = i18n("Finding pauses: {percent}%");
                let title = title.replace("{percent}", &percent.to_string());
                (title, nothing(), Some(&self.cancel))
            }
            Stage::Failed(problem) => ((*problem).to_owned(), nothing(), Some(&self.find)),
            Stage::NoSpeech => (
                i18n("No speech found. Nothing would change."),
                nothing(),
                None,
            ),
            Stage::Found(pauses) => {
                let next = (pauses.count > 0).then_some(&self.find);
                (summary(*pauses), nothing(), next)
            }
            Stage::Marked {
                pauses,
                parts,
                replaced,
            } => {
                let title = ni18n(
                    "Speech marked in {count} segment",
                    "Speech marked in {count} segments",
                    *parts as u64,
                );
                let mut notes = vec![summary(*pauses)];
                if *replaced > 0 {
                    let note = ni18n(
                        "This replaces the {count} segment already marked on the file.",
                        "This replaces the {count} segments already marked on the file.",
                        *replaced as u64,
                    );
                    notes.push(note.replace("{count}", &replaced.to_string()));
                }
                notes.push(i18n("Nothing is deleted from the original file."));
                (
                    title.replace("{count}", &parts.to_string()),
                    notes.join("\n"),
                    Some(&self.undo),
                )
            }
        }
    }
}

fn summary(pauses: Pauses) -> String {
    if pauses.count == 0 {
        return i18n("No pauses found. Nothing would change.");
    }
    ni18n(
        "{count} pause · {duration} shorter",
        "{count} pauses · {duration} shorter",
        pauses.count as u64,
    )
    .replace("{count}", &pauses.count.to_string())
    .replace("{duration}", &playback_time(pauses.seconds))
}

/// A row of `content` that is no control itself.
fn still_row(content: &impl IsA<gtk::Widget>) -> gtk::ListBoxRow {
    gtk::ListBoxRow::builder()
        .child(content)
        .activatable(false)
        .selectable(false)
        .focusable(false)
        .build()
}
