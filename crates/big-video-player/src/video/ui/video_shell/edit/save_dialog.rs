//! The Save dialog of edit mode: video or sound only, a line saying what the
//! new file holds and which of the player's changes it leaves out, and the
//! button that hands it to the converter, which decides the rest (name,
//! folder, quality, track and format) in its window.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use big_gtk_kit::dialog_page::BigDialogPage;
use big_media_runtime::converter_handoff;

use super::super::adjustments::Adjustment;
use super::parts::PartsMode;
use super::save_plan::{SaveCase, SavePlan, SaveTarget, offer};
use crate::i18n::i18n;

/// Cancel's flat label stands its button's padding in from the header's
/// edge; the filled button's edge stands as far in.
const PROCEED_INSET: i32 = 10;

/// The marked parts of the video being saved.
pub(super) struct SaveRequest {
    pub(super) parts: Vec<(f64, f64)>,
    pub(super) mode: PartsMode,
    pub(super) duration: f64,
    /// Every change from normal the player shows.
    pub(super) player_changes: Vec<Adjustment>,
    /// The sound changes only the player makes, by name.
    pub(super) player_only_sound: Vec<String>,
    /// Whether the Stabilize tool asks for a steadied picture.
    pub(super) stabilize: bool,
    /// The GPU effects on that the converter takes (sharpness, smooth
    /// gradients), by name.
    pub(super) shader_effects: Vec<String>,
}

/// The dialog's page and the rows that change with the choices.
struct SaveForm {
    page: BigDialogPage,
    cancel: gtk::Button,
    proceed: gtk::Button,
    target: adw::ToggleGroup,
    from: adw::ToggleGroup,
    source: adw::ActionRow,
    summary: gtk::Label,
    separate_files: gtk::Label,
    /// The changes made to the picture and the sound of the new file.
    in_picture: gtk::Label,
    in_sound: gtk::Label,
    /// The player's changes the new file leaves out.
    left_out: gtk::Label,
    problem: gtk::Label,
    note: gtk::Label,
}

impl SaveForm {
    fn new(mode: PartsMode) -> Self {
        let (page, cancel, proceed) = dialog_page();
        let target = toggles(
            &i18n("What to save"),
            &[("video", i18n("Video")), ("sound", i18n("Sound only"))],
        );
        let (from, source) = source_row(mode);
        let choices = adw::PreferencesGroup::new();
        choices.add(&choice_row(&i18n("What to save"), &target));
        choices.add(&source);
        let summary = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .css_classes(["heading"])
            .build();
        let [separate_files, in_picture, in_sound, left_out] =
            std::array::from_fn(|_| gtk::Label::builder().wrap(true).xalign(0.0).build());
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
            choices.upcast_ref::<gtk::Widget>(),
            summary.upcast_ref(),
            separate_files.upcast_ref(),
            in_picture.upcast_ref(),
            in_sound.upcast_ref(),
            left_out.upcast_ref(),
            problem.upcast_ref(),
            note.upcast_ref(),
        ] {
            page.content().append(widget);
        }
        Self {
            page,
            cancel,
            proceed,
            target,
            from,
            source,
            summary,
            separate_files,
            in_picture,
            in_sound,
            left_out,
            problem,
            note,
        }
    }

    fn show(&self, plan: &SavePlan, sound: bool) {
        self.source.set_visible(plan.source_choice);
        self.summary.set_visible(!plan.nothing_left);
        self.summary.set_label(&plan.summary);
        self.separate_files
            .set_visible(plan.separate_files.is_some());
        self.separate_files
            .set_label(plan.separate_files.as_deref().unwrap_or_default());
        for (label, heading, names) in [
            (
                &self.in_picture,
                i18n("Changes to the picture:"),
                &plan.in_picture,
            ),
            (
                &self.in_sound,
                i18n("Changes to the sound:"),
                &plan.in_sound,
            ),
            (
                &self.left_out,
                i18n("Not included, only in the player:"),
                &plan.left_out,
            ),
        ] {
            label.set_visible(!plan.nothing_left && !names.is_empty());
            label.set_label(&format!("{heading}\n{}", names.join("\n")));
        }
        let (proceed, converter, missing) = if sound {
            (
                i18n("Continue in Audio Converter"),
                i18n(
                    "Big Audio Converter opens with the sound to save. Converting there keeps the original file, unless you turned on deleting originals in it. You can close it: the player keeps playing.",
                ),
                i18n("Install Big Audio Converter to save the sound."),
            )
        } else {
            (
                i18n("Continue in Video Converter"),
                i18n(
                    "Big Video Converter opens with the video and your edits. Converting there saves a new file and keeps the original, unless you turned on deleting originals in it. You can close it: the player keeps playing.",
                ),
                i18n("Install Big Video Converter to save the video."),
            )
        };
        let problem = if plan.nothing_left {
            Some(i18n(
                "Nothing is left to save: the cuts cover the whole video.",
            ))
        } else if converter_handoff::is_installed(plan.program) {
            None
        } else {
            Some(missing)
        };
        self.problem.set_visible(problem.is_some());
        self.problem
            .set_label(problem.as_deref().unwrap_or_default());
        let note = if plan.remade() {
            format!(
                "{converter} {}",
                i18n("The video is made again with your changes: it takes longer.")
            )
        } else {
            converter
        };
        self.note.set_label(&note);
        self.proceed.set_label(&proceed);
        self.proceed.set_sensitive(problem.is_none());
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
            player_changes: &self.request.player_changes,
            player_only_sound: &self.request.player_only_sound,
            stabilize: self.request.stabilize,
            shader_effects: &self.request.shader_effects,
        })
    }
}

/// Show the dialog on `parent`; its main button hands `handoff` the plan to
/// send.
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
    form.proceed.connect_clicked({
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

/// The page with Cancel and the button that continues in the converter in
/// its header, and no title between them to read as a third button.
fn dialog_page() -> (BigDialogPage, gtk::Button, gtk::Button) {
    let page = BigDialogPage::plain();
    page.header().set_show_start_title_buttons(false);
    page.header().set_show_end_title_buttons(false);
    page.header().set_show_title(false);
    let cancel = gtk::Button::builder()
        .label(i18n("Cancel"))
        .css_classes(["flat"])
        .build();
    let proceed = gtk::Button::builder()
        .margin_end(PROCEED_INSET)
        .css_classes(["suggested-action"])
        .build();
    page.header().pack_start(&cancel);
    page.header().pack_end(&proceed);
    page.content().set_spacing(18);
    (page, cancel, proceed)
}

/// Where sound only comes from, as `mode` words the marked parts.
fn source_row(mode: PartsMode) -> (adw::ToggleGroup, adw::ActionRow) {
    let parts_label = match mode {
        PartsMode::Keep => i18n("Only the cuts"),
        PartsMode::Remove => i18n("Without the cuts"),
    };
    let from = toggles(
        &i18n("From"),
        &[("whole", i18n("Whole video")), ("parts", parts_label)],
    );
    from.set_active_name(Some("parts"));
    let source = choice_row(&i18n("From"), &from);
    (from, source)
}

/// A row for a choice the person makes here: its title and `choice`.
fn choice_row(title: &str, choice: &adw::ToggleGroup) -> adw::ActionRow {
    // Tab goes straight to the choice; the row itself does nothing.
    let row = adw::ActionRow::builder()
        .title(title)
        .activatable(false)
        .focusable(false)
        .build();
    row.add_suffix(choice);
    row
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
