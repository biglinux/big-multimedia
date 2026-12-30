//! The card that finds pauses: which to look for, how far the search got and
//! what it found.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use big_media_components::audio::voice_detection::{voice_detection_controls, voice_level_names};
use big_media_components::text::decimal_text;
use big_media_data::i18n::i18n;

use crate::pauses::{PAUSE_LENGTHS, PauseStage};

/// What a person asks for in the card.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PauseAct {
    /// Look for the pauses.
    Find,
    /// Stop looking.
    Cancel,
    /// Put the pauses back.
    Undo,
    /// The least pause to find, in seconds.
    Length(f64),
    /// How clear a voice must be not to count as a pause, from 1 to 5.
    Sensitivity(u8),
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

impl PauseCard {
    /// The card; `act` hears of what a person does in it.
    #[must_use]
    pub fn new(act: impl Fn(PauseAct) + 'static) -> Self {
        let act = Rc::new(act);
        let is_showing = Rc::new(Cell::new(false));
        let choose = {
            let (act, is_showing) = (Rc::clone(&act), Rc::clone(&is_showing));
            Rc::new(move |choice| {
                if !is_showing.get() {
                    act(choice);
                }
            })
        };
        let longer_than = i18n("Pauses longer than");
        let lengths = adw::ToggleGroup::builder()
            .valign(gtk::Align::Center)
            .build();
        for length in PAUSE_LENGTHS {
            let places = usize::from(length.fract() != 0.0);
            let label = i18n("{seconds} s").replace("{seconds}", &decimal_text(length, places));
            lengths.add(adw::Toggle::builder().label(label).build());
        }
        lengths.update_property(&[gtk::accessible::Property::Label(&longer_than)]);
        lengths.connect_active_notify({
            let choose = Rc::clone(&choose);
            move |lengths| {
                if let Some(&length) = PAUSE_LENGTHS.get(lengths.active() as usize) {
                    choose(PauseAct::Length(length));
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
        let button = |label: String, asked| {
            let button = gtk::Button::builder()
                .label(label)
                .valign(gtk::Align::Center)
                .build();
            let act = Rc::clone(&act);
            button.connect_clicked(move |_| act(asked));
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
            choose(PauseAct::Sensitivity(scale.value().round() as u8));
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
    #[must_use]
    pub fn widget(&self) -> &adw::PreferencesGroup {
        &self.group
    }

    /// Show where the search for pauses of `least` seconds stands, with the
    /// voice's `sensitivity`.
    pub fn show(&self, least: f64, sensitivity: u8, stage: &PauseStage<'_>) {
        let place = PAUSE_LENGTHS.iter().position(|length| *length == least);
        self.is_showing.set(true);
        self.lengths.set_active(place.unwrap_or(1) as u32);
        self.sensitivity.set_value(f64::from(sensitivity));
        self.is_showing.set(false);

        let is_usable = !matches!(stage, PauseStage::Nowhere(_) | PauseStage::Missing);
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
        let label = if matches!(stage, PauseStage::Failed(_)) {
            i18n("Try Again")
        } else {
            i18n("Find Pauses")
        };
        self.find.set_label(&label);
        self.progress
            .set_visible(matches!(stage, PauseStage::Searching(_)));
        if let PauseStage::Searching(percent) = stage {
            self.progress.set_fraction(f64::from(*percent) / 100.0);
        }
    }

    /// What to say of `stage`, and the button of its next step.
    fn told(&self, stage: &PauseStage<'_>) -> (String, String, Option<&gtk::Button>) {
        let nothing = String::new;
        match stage {
            PauseStage::Nowhere(why) => (why.clone(), nothing(), None),
            PauseStage::Missing => {
                let title = i18n("Unavailable: install {package}");
                (
                    title.replace("{package}", "dpdfnet-native"),
                    nothing(),
                    None,
                )
            }
            PauseStage::Ready => (
                i18n("Takes about a minute for each hour of audio."),
                i18n(
                    "Made for speech. Pauses are found on the voice without its background noise.",
                ),
                Some(&self.find),
            ),
            PauseStage::Searching(percent) => {
                let title = i18n("Finding pauses: {percent}%");
                let title = title.replace("{percent}", &percent.to_string());
                (title, nothing(), Some(&self.cancel))
            }
            PauseStage::Failed(problem) => ((*problem).to_owned(), nothing(), Some(&self.find)),
            PauseStage::NoSpeech => (
                i18n("No speech found. Nothing would change."),
                nothing(),
                None,
            ),
            PauseStage::Found(pauses) => {
                let next = (pauses.count > 0).then_some(&self.find);
                (pauses.text(), nothing(), next)
            }
            PauseStage::Used { title, notes, .. } => {
                (title.clone(), notes.clone(), Some(&self.undo))
            }
        }
    }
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
