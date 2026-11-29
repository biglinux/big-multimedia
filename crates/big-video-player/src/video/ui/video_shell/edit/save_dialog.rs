//! The Save dialog of edit mode: video or sound only, and what the converter
//! receives. What the converter decides in its own window (name, folder,
//! quality, a file per part, track and format) shows here disabled, with the
//! reason.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use big_gtk_kit::dialog_page::BigDialogPage;
use big_media_runtime::converter_handoff;

use super::parts::PartsMode;
use super::save_plan::{SaveCase, SavePlan, SaveTarget, offer};
use crate::i18n::i18n;

/// The marked parts of the video being saved.
pub(super) struct SaveRequest {
    pub(super) parts: Vec<(f64, f64)>,
    pub(super) mode: PartsMode,
    pub(super) duration: f64,
    /// The colors are read another way than the file says.
    pub(super) recolor: bool,
}

/// The dialog's page and the rows that change with the choices.
struct SaveForm {
    page: BigDialogPage,
    cancel: gtk::Button,
    save: gtk::Button,
    target: adw::ToggleGroup,
    from: adw::ToggleGroup,
    video: adw::PreferencesGroup,
    sound: adw::PreferencesGroup,
    quality: adw::ActionRow,
    join: adw::ActionRow,
    source: adw::ActionRow,
    problem: gtk::Label,
    note: gtk::Label,
}

impl SaveForm {
    fn new(mode: PartsMode) -> Self {
        let (page, cancel, save) = dialog_page();
        let target = toggles(
            &i18n("What to save"),
            &[("video", i18n("Video")), ("sound", i18n("Sound only"))],
        );
        let first = adw::PreferencesGroup::new();
        first.add(&choice_row(&i18n("What to save"), &target));
        first.add(&decided_row(
            &i18n("Name and folder"),
            &i18n("Chosen in the converter, which opens next"),
        ));

        let (video, quality, join) = video_group();
        let (sound, from, source) = sound_group(mode);
        let problem = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .selectable(true)
            .css_classes(["error"])
            .build();
        let note = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .css_classes(["caption", "dimmed"])
            .build();
        for widget in [
            first.upcast_ref::<gtk::Widget>(),
            video.upcast_ref(),
            sound.upcast_ref(),
            problem.upcast_ref(),
            note.upcast_ref(),
        ] {
            page.content().append(widget);
        }
        Self {
            page,
            cancel,
            save,
            target,
            from,
            video,
            sound,
            quality,
            join,
            source,
            problem,
            note,
        }
    }

    fn show(&self, plan: &SavePlan, sound: bool) {
        self.video.set_visible(!sound);
        self.sound.set_visible(sound);
        self.join.set_visible(plan.join_choice);
        self.source.set_visible(plan.source_choice);
        self.quality.set_subtitle(&if plan.remade {
            i18n("Chosen in Big Video Converter. The colors are read as you chose, so the video is made again: it takes longer.")
        } else {
            i18n("Chosen in Big Video Converter")
        });
        let (converter, missing) = if sound {
            (
                i18n(
                    "Big Audio Converter opens with the sound to save; convert there. You can close it: the player keeps playing.",
                ),
                i18n("Install Big Audio Converter to save the sound."),
            )
        } else {
            (
                i18n(
                    "Big Video Converter opens with the video and the parts to keep; convert there. You can close it: the player keeps playing.",
                ),
                i18n("Install Big Video Converter to save the video."),
            )
        };
        let problem = if plan.nothing_left {
            Some(i18n(
                "Nothing is left to save: the marked parts cover the whole video.",
            ))
        } else if converter_handoff::is_installed(plan.program) {
            None
        } else {
            Some(missing)
        };
        self.problem.set_visible(problem.is_some());
        self.problem
            .set_label(problem.as_deref().unwrap_or_default());
        self.note.set_label(&converter);
        self.save.set_sensitive(problem.is_none());
    }
}

/// The person's choices and the parts they apply to.
struct SaveChoice {
    request: SaveRequest,
    sound: Cell<bool>,
    from_parts: Cell<bool>,
}

impl SaveChoice {
    fn plan(&self) -> SavePlan {
        offer(&SaveCase {
            target: if self.sound.get() {
                SaveTarget::Sound
            } else {
                SaveTarget::Video
            },
            mode: self.request.mode,
            parts: &self.request.parts,
            duration: self.request.duration,
            sound_from_parts: self.from_parts.get(),
            recolor: self.request.recolor,
        })
    }
}

/// Show the dialog on `parent`; Save hands `handoff` the plan to send.
pub(super) fn present_save_dialog(
    parent: &impl IsA<gtk::Widget>,
    request: SaveRequest,
    handoff: impl Fn(SavePlan) + 'static,
) {
    let form = Rc::new(SaveForm::new(request.mode));
    let choice = Rc::new(SaveChoice {
        request,
        sound: Cell::new(false),
        from_parts: Cell::new(true),
    });
    let dialog = big_gtk_kit::dialog::Dialog::builder(Some(parent))
        .title(i18n("Save"))
        .content_width(520)
        .child(form.page.root())
        .build();
    follow_choices(&form, &choice);
    form.cancel.connect_clicked({
        let dialog = dialog.downgrade();
        move |_| close(&dialog)
    });
    form.save.connect_clicked({
        let dialog = dialog.downgrade();
        move |_| {
            handoff(choice.plan());
            close(&dialog);
        }
    });
    // The form lives until the dialog has closed; its handlers reach it weakly.
    dialog.connect_closed(move |_| {
        let _ = &form;
    });
    dialog.present();
}

/// Show the plan for the choices, and follow each change to them.
fn follow_choices(form: &Rc<SaveForm>, choice: &Rc<SaveChoice>) {
    let refresh = Rc::new({
        let form = Rc::downgrade(form);
        let choice = Rc::clone(choice);
        move || {
            if let Some(form) = form.upgrade() {
                form.show(&choice.plan(), choice.sound.get());
            }
        }
    });
    refresh();
    form.target.connect_active_name_notify({
        let (choice, refresh) = (Rc::clone(choice), Rc::clone(&refresh));
        move |target| {
            choice
                .sound
                .set(target.active_name().as_deref() == Some("sound"));
            refresh();
        }
    });
    form.from.connect_active_name_notify({
        let choice = Rc::clone(choice);
        move |from| {
            choice
                .from_parts
                .set(from.active_name().as_deref() == Some("parts"));
            refresh();
        }
    });
}

fn close(dialog: &big_gtk_kit::dialog::WeakDialog) {
    if let Some(dialog) = dialog.upgrade() {
        dialog.close();
    }
}

/// The page with Cancel and Save in its header.
fn dialog_page() -> (BigDialogPage, gtk::Button, gtk::Button) {
    let page = BigDialogPage::plain();
    page.header().set_show_start_title_buttons(false);
    page.header().set_show_end_title_buttons(false);
    let cancel = gtk::Button::builder().label(i18n("Cancel")).build();
    let save = gtk::Button::builder()
        .label(i18n("Save"))
        .css_classes(["suggested-action"])
        .build();
    page.header().pack_start(&cancel);
    page.header().pack_end(&save);
    page.content().set_spacing(18);
    (page, cancel, save)
}

/// The rows of a video: what Big Video Converter decides.
fn video_group() -> (adw::PreferencesGroup, adw::ActionRow, adw::ActionRow) {
    let quality = decided_row(&i18n("Quality"), &i18n("Chosen in Big Video Converter"));
    let join = decided_row(
        &i18n("The parts"),
        &i18n("Joined into one video; a file for each part is chosen in Big Video Converter"),
    );
    let video = adw::PreferencesGroup::new();
    video.add(&quality);
    video.add(&join);
    (video, quality, join)
}

/// The rows of sound only: where from, as `mode` words it, and what Big
/// Audio Converter decides.
fn sound_group(mode: PartsMode) -> (adw::PreferencesGroup, adw::ToggleGroup, adw::ActionRow) {
    let parts_label = match mode {
        PartsMode::Keep => i18n("Only the marked parts"),
        PartsMode::Remove => i18n("Without the marked parts"),
    };
    let from = toggles(
        &i18n("From"),
        &[("whole", i18n("Whole video")), ("parts", parts_label)],
    );
    from.set_active_name(Some("parts"));
    let source = choice_row(&i18n("From"), &from);
    let sound = adw::PreferencesGroup::new();
    sound.add(&source);
    sound.add(&decided_row(
        &i18n("Sound track and format"),
        &i18n("Chosen in Big Audio Converter"),
    ));
    (sound, from, source)
}

/// A row for a choice the person makes here: its title and `choice`.
fn choice_row(title: &str, choice: &adw::ToggleGroup) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).build();
    row.add_suffix(choice);
    row
}

/// A row for what the converter decides: its title and the reason, disabled.
fn decided_row(title: &str, reason: &str) -> adw::ActionRow {
    adw::ActionRow::builder()
        .title(title)
        .subtitle(reason)
        .sensitive(false)
        .build()
}

/// A linked choice named `name`, the first of `choices` active.
fn toggles(name: &str, choices: &[(&str, String)]) -> adw::ToggleGroup {
    let group = adw::ToggleGroup::builder()
        .valign(gtk::Align::Center)
        .build();
    for (id, label) in choices {
        group.add(
            adw::Toggle::builder()
                .name(*id)
                .label(label.as_str())
                .build(),
        );
    }
    if let Some((first, _)) = choices.first() {
        group.set_active_name(Some(first));
    }
    group.update_property(&[gtk::accessible::Property::Label(name)]);
    group
}
