//! The dialog that saves the marked video: its name, whether the player's
//! changes go with it, how long it takes and what stays out, then the progress
//! and where the new file is.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use big_gtk_kit::dialog::Dialog;
use big_gtk_kit::dialog_page::BigDialogPage;
use big_media_app::files;
use big_media_convert::{Cancel, Cut, Ends, Obstacle, Turn, VideoCut, plan_video_cut};
use big_media_data::i18n::i18n;
use big_media_widgets::input::entry_refusal::show_refusal;
use big_media_widgets::theme::set_class;
use big_relm4_components::feedback::announce::announce_from_window;
use big_relm4_components::input::entry_row;
use big_relm4_components::task::spawn_blocking_result;

use super::super::adjustments::Adjustment;
use super::super::edits::turn_by;
use super::CutAction;
use super::saving::{
    Change, Saving, copying_words, file_name, folder_for, left_out_name, obstacle_words,
    offered_name, shifts,
};
use crate::video::ui::marking::parts::PartsMode;
use crate::video::ui::marking::tray::outcome_title;

const WIDTH: i32 = 560;
/// What of the window stays on each side of the dialog.
const SIDE_ROOM: i32 = 24;
/// The least a line of text holds.
const LINE_CHARS: i32 = 44;
/// Lines of moved parts shown; a video of many parts has as many.
const MOST_SHIFTS: usize = 5;

/// The marked video to save.
#[derive(Clone)]
pub(super) struct SaveRequest {
    pub(super) path: PathBuf,
    /// The parts that stay; empty for the whole video, changed.
    pub(super) kept: Vec<Cut>,
    pub(super) mode: PartsMode,
    /// How many seconds it will have, and of what.
    pub(super) seconds: f64,
    pub(super) words: String,
    /// The degrees the picture is turned by in the player. Every new file has
    /// them: turning is how a video recorded on its side is set right.
    pub(super) turn: Option<i64>,
    /// The player's other changes a new file can have.
    pub(super) changes: Vec<Change>,
    /// The names of those it cannot.
    pub(super) player_only: Vec<String>,
}

impl SaveRequest {
    fn is_whole(&self) -> bool {
        self.kept.is_empty()
    }
}

/// What looking into the file found.
enum Looked {
    Asked,
    CanCopy(Box<VideoCut>),
    CannotCopy(Obstacle),
    Failed(String),
}

/// The choices of the dialog and what they lead to.
struct Form {
    request: SaveRequest,
    act: Rc<dyn Fn(CutAction)>,
    /// What was found for each way to cut, once it is asked for.
    exact: RefCell<Option<Looked>>,
    at_key_frames: RefCell<Option<Looked>>,
    folder: RefCell<Option<PathBuf>>,
    cancel: Arc<Cancel>,
    is_changed: Cell<bool>,
    chosen: RefCell<Vec<bool>>,

    pages: gtk::Stack,
    outcome: gtk::Label,
    name: adw::EntryRow,
    names: adw::PreferencesGroup,
    changes: adw::PreferencesGroup,
    left_out: gtk::Label,
    says: Says,
    advanced: adw::PreferencesGroup,
    key_frames: adw::SwitchRow,
    footer: gtk::Box,
    folder_note: gtk::Label,
    save: gtk::Button,
    progress: ProgressPage,
    failure: gtk::Label,
    done: gtk::Label,
    saved: RefCell<Option<PathBuf>>,
}

/// The line that says how the file is made and how long that takes.
struct Says {
    root: gtk::Box,
    icon: gtk::Image,
    title: gtk::Label,
    line: gtk::Label,
}

struct ProgressPage {
    title: gtk::Label,
    bar: gtk::ProgressBar,
}

/// The open dialog, until it closes.
pub(super) struct SaveDialog {
    dialog: Dialog,
    form: Rc<Form>,
}

impl SaveDialog {
    /// Ask on `parent` how to save `request`; `closed` runs when the dialog
    /// goes, however it does.
    pub(super) fn present(
        parent: &impl IsA<gtk::Widget>,
        request: SaveRequest,
        act: &Rc<dyn Fn(CutAction)>,
        closed: impl Fn() + 'static,
    ) -> Self {
        let page = BigDialogPage::scrolled();
        // As tall as what it shows, scrolling only where the window is shorter.
        let scroller = page.root().content().and_downcast::<gtk::ScrolledWindow>();
        if let Some(scroller) = scroller {
            scroller.set_propagate_natural_height(true);
        }
        let form = Form::new(&page, request, act);
        let dialog = Dialog::builder(Some(parent))
            .title(i18n("Save New Video"))
            .child(page.root())
            .build();
        // Its height follows the choices and then the progress; it takes its
        // width from the page, as wide as the window has room for.
        dialog.set_follows_content_size(true);
        let room = parent.as_ref().width() - 2 * SIDE_ROOM;
        page.root().set_width_request(WIDTH.min(room));
        // The form lives until the dialog has closed; its handlers reach it
        // weakly.
        dialog.connect_closed({
            let form = Rc::clone(&form);
            move |_| {
                form.cancel.cancel();
                closed();
            }
        });
        dialog.present();
        Self { dialog, form }
    }

    /// Look into the file and offer to save it.
    pub(super) fn look_into(&self) {
        self.form.begin();
    }

    /// Show how the saving goes, in the place of the choices.
    pub(super) fn show(&self, saving: &Saving) {
        self.form.show_saving(saving);
    }

    pub(super) fn close(&self) {
        self.dialog.close();
    }
}

impl Form {
    fn new(page: &BigDialogPage, request: SaveRequest, act: &Rc<dyn Fn(CutAction)>) -> Rc<Self> {
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(16)
            .build();
        let outcome = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .build();
        let title = line("");
        title.add_css_class("heading");
        outcome.append(&title);
        let words = line(&request.words);
        outcome.append(&words);
        content.append(&outcome);

        let name = entry_row::build(
            adw::EntryRow::builder()
                .title(i18n("Name"))
                .text(offered_name(&request.path, request.is_whole()))
                .activates_default(true),
        );
        big_gtk_kit::accessible::relate(
            &name,
            gtk::AccessibleRelation::DescribedBy,
            &[title.upcast_ref(), words.upcast_ref()],
        );
        let names = adw::PreferencesGroup::new();
        names.add(&name);
        content.append(&names);

        // The whole video is saved for its changes alone.
        let choice = adw::PreferencesGroup::builder()
            .visible(!request.changes.is_empty() && !request.is_whole())
            .build();
        let unchanged = radio(
            &choice,
            &i18n("Unchanged"),
            &i18n("Only cut, with the original picture and sound"),
            None,
        );
        let changed = radio(
            &choice,
            &i18n("With the Player's Adjustments"),
            &i18n("As you see and hear it now"),
            Some(&unchanged),
        );
        unchanged.set_active(true);
        content.append(&choice);

        let changes = adw::PreferencesGroup::builder()
            .title(i18n("What changes in the new video"))
            .build();
        let checks: Vec<gtk::CheckButton> = request
            .changes
            .iter()
            .map(|change| change_row(&changes, change))
            .collect();
        content.append(&changes);
        let left_out = line("");
        content.append(&left_out);

        let says = Says::new();
        content.append(&says.root);

        let key_frames = adw::SwitchRow::builder()
            .title(i18n("Cut only at key frames"))
            .build();
        let expander = adw::ExpanderRow::builder().title(i18n("Advanced")).build();
        expander.add_row(&key_frames);
        let advanced = adw::PreferencesGroup::new();
        advanced.add(&expander);
        content.append(&advanced);

        let folder_note = line("");
        folder_note.set_hexpand(true);
        folder_note.set_width_chars(-1);
        folder_note.add_css_class("dimmed");
        let save = gtk::Button::builder()
            .css_classes(["suggested-action"])
            .valign(gtk::Align::Center)
            .build();
        let footer = gtk::Box::builder()
            .spacing(12)
            .margin_start(16)
            .margin_end(16)
            .margin_top(12)
            .margin_bottom(12)
            .build();
        footer.append(&folder_note);
        footer.append(&save);
        page.root().add_bottom_bar(&footer);

        let (writing, progress) = progress_page(act);
        let failure = line("");
        failure.set_selectable(true);
        let (failed, again) = failed_page(&failure);
        let done = line("");
        let (saved_page, open, folder) = saved_page(&done);
        let pages = gtk::Stack::builder().vhomogeneous(false).build();
        pages.add_named(&content, Some("choose"));
        pages.add_named(&writing, Some("writing"));
        pages.add_named(&failed, Some("failed"));
        pages.add_named(&saved_page, Some("saved"));
        page.content().append(&pages);

        let form = Rc::new(Self {
            chosen: RefCell::new(vec![true; request.changes.len()]),
            is_changed: Cell::new(request.is_whole()),
            request,
            act: Rc::clone(act),
            exact: RefCell::default(),
            at_key_frames: RefCell::default(),
            folder: RefCell::default(),
            cancel: Arc::default(),
            pages,
            outcome: title,
            name,
            names,
            changes,
            left_out,
            says,
            advanced,
            key_frames,
            footer,
            folder_note,
            save,
            progress,
            failure,
            done,
            saved: RefCell::default(),
        });
        form.connect_choices(&changed, &checks);
        form.connect_buttons(&again, &open, &folder);
        form
    }

    fn connect_choices(self: &Rc<Self>, changed: &gtk::CheckButton, checks: &[gtk::CheckButton]) {
        changed.connect_toggled({
            let form = Rc::downgrade(self);
            move |changed| {
                if let Some(form) = form.upgrade() {
                    form.is_changed.set(changed.is_active());
                    form.show();
                }
            }
        });
        for (index, check) in checks.iter().enumerate() {
            let form = Rc::downgrade(self);
            check.connect_toggled(move |check| {
                if let Some(form) = form.upgrade() {
                    form.chosen.borrow_mut()[index] = check.is_active();
                    form.show();
                }
            });
        }
        self.name.connect_changed({
            let form = Rc::downgrade(self);
            move |_| {
                if let Some(form) = form.upgrade() {
                    form.show();
                }
            }
        });
        self.key_frames.connect_active_notify({
            let form = Rc::downgrade(self);
            move |row| {
                let Some(form) = form.upgrade() else {
                    return;
                };
                if row.is_active() && form.at_key_frames.borrow().is_none() {
                    form.at_key_frames.replace(Some(Looked::Asked));
                    form.look_into(Ends::KeyFrames);
                }
                form.show();
            }
        });
    }

    fn connect_buttons(
        self: &Rc<Self>,
        again: &gtk::Button,
        open: &gtk::Button,
        folder: &gtk::Button,
    ) {
        let on = |button: &gtk::Button, act: fn(&Rc<Self>)| {
            let form = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(form) = form.upgrade() {
                    act(&form);
                }
            });
        };
        on(&self.save, |form| form.proceed());
        on(again, Self::begin);
        on(open, |form| {
            if let Some(path) = &*form.saved.borrow() {
                (form.act)(CutAction::OpenSaved(path.clone()));
            }
        });
        on(folder, |form| {
            if let Some(path) = &*form.saved.borrow() {
                big_media_app::desktop::reveal_in_file_manager(path);
            }
        });
        let form = Rc::downgrade(self);
        self.name.connect_entry_activated(move |_| {
            if let Some(form) = form.upgrade()
                && form.save.is_sensitive()
            {
                form.proceed();
            }
        });
    }

    /// Offer the choices, looking into the file the first time.
    fn begin(self: &Rc<Self>) {
        self.pages.set_visible_child_name("choose");
        self.footer.set_visible(true);
        if self.exact.borrow().is_none() {
            self.exact.replace(Some(Looked::Asked));
            self.look_into(Ends::Exact);
        }
        self.show();
    }

    /// What was found for the cuts chosen, at key frames or not.
    fn looked(&self) -> std::cell::Ref<'_, Option<Looked>> {
        if self.at_key_frames() {
            self.at_key_frames.borrow()
        } else {
            self.exact.borrow()
        }
    }

    /// Whether any of the player's changes goes into the new file.
    fn takes_changes(&self) -> bool {
        self.is_changed.get() && self.chosen.borrow().contains(&true)
    }

    fn at_key_frames(&self) -> bool {
        !self.takes_changes() && self.key_frames.is_active()
    }

    /// Read the file on a worker, for cuts at `ends`.
    fn look_into(self: &Rc<Self>, ends: Ends) {
        let path = self.request.path.clone();
        let kept = if self.request.is_whole() {
            vec![Cut {
                start: 0.0,
                stop: self.request.seconds,
            }]
        } else {
            self.request.kept.clone()
        };
        let cancel = Arc::clone(&self.cancel);
        let form = Rc::downgrade(self);
        spawn_blocking_result(
            move || {
                let folder = folder_for(&path);
                (plan_video_cut(&path, &kept, ends, &cancel), folder)
            },
            move |(planned, folder)| {
                let Some(form) = form.upgrade() else {
                    return;
                };
                let looked = match planned {
                    Ok(Ok(cut)) => Looked::CanCopy(Box::new(cut)),
                    Ok(Err(obstacle)) => Looked::CannotCopy(obstacle),
                    Err(error) => {
                        log::warn!("the video could not be looked into: {error:?}");
                        Looked::Failed(error.to_string())
                    }
                };
                match ends {
                    Ends::Exact => {
                        form.exact.replace(Some(looked));
                    }
                    Ends::KeyFrames => {
                        form.at_key_frames.replace(Some(looked));
                    }
                }
                form.folder.replace(Some(folder));
                form.show();
            },
        );
    }

    /// Show what the choices lead to.
    fn show(&self) {
        let is_whole = self.request.is_whole();
        let refusal = file_name(&self.name.text()).err();
        let is_fit = refusal.is_none();
        show_refusal(&self.name, &i18n("Name"), refusal.as_deref());
        self.changes
            .set_visible(self.is_changed.get() && !self.request.changes.is_empty());
        let looked = self.looked();
        let looked = looked.as_ref().unwrap_or(&Looked::Asked);
        let by_converter = self.takes_changes() || matches!(looked, Looked::CannotCopy(_));
        self.show_words(looked);
        let seconds = match looked {
            Looked::CanCopy(cut) if self.at_key_frames() => {
                cut.parts().iter().map(|part| part.stop - part.start).sum()
            }
            _ => self.request.seconds,
        };
        self.outcome.set_label(&outcome_title(seconds));
        self.show_left_out(looked, by_converter);

        self.names.set_visible(!by_converter);
        self.advanced
            .set_visible(!by_converter && !is_whole && !matches!(looked, Looked::Failed(_)));
        self.key_frames
            .set_subtitle(&self.key_frame_words(self.at_key_frames.borrow().as_ref()));
        self.folder_note.set_label(&match &*self.folder.borrow() {
            Some(folder) if !by_converter => {
                i18n("In the folder {folder}. The original does not change.")
                    .replace("{folder}", &files::file_name(folder))
            }
            _ => String::new(),
        });
        self.save.set_label(&if by_converter {
            i18n("Continue in Big Video Converter")
        } else {
            i18n("Save")
        });
        // The whole video with nothing changed is the one there is.
        let is_new = !is_whole || self.request.turn.is_some();
        let can_save = is_fit && is_new && matches!(looked, Looked::CanCopy(_));
        self.save.set_sensitive(by_converter || can_save);
    }

    fn show_words(&self, looked: &Looked) {
        let converter = if self.request.is_whole() {
            i18n("Big Video Converter opens with the video ready.")
        } else {
            i18n("Big Video Converter opens with the segments ready.")
        };
        let ((title, line), is_warning) = match looked {
            _ if self.takes_changes() => (
                (
                    i18n("The video is made again with your changes"),
                    format!("{converter} {}", i18n("It takes longer than a copy.")),
                ),
                false,
            ),
            Looked::Asked => ((i18n("Looking into the video…"), String::new()), false),
            Looked::CanCopy(cut) => (copying_words(cut, self.at_key_frames()), false),
            Looked::CannotCopy(obstacle) => (
                (
                    i18n("The whole file has to be made again"),
                    format!("{} {converter}", obstacle_words(*obstacle)),
                ),
                true,
            ),
            Looked::Failed(message) => ((i18n("The video cannot be cut"), message.clone()), true),
        };
        let line = if self.request.turn.is_some() && !matches!(looked, Looked::Failed(_)) {
            format!("{line} {}", i18n("The picture stays turned as you see it."))
        } else {
            line
        };
        self.says.show(&title, &line, is_warning);
    }

    fn show_left_out(&self, looked: &Looked, by_converter: bool) {
        let mut names = Vec::new();
        // With nothing to choose, no "Unchanged" says it.
        if self.is_changed.get() || self.request.changes.is_empty() {
            names.clone_from(&self.request.player_only);
        }
        if let Looked::CanCopy(cut) = looked
            && !by_converter
        {
            names.extend(cut.left_out().map(left_out_name));
        }
        self.left_out.set_visible(!names.is_empty());
        self.left_out.set_label(
            &i18n("Not in the new file: {names}.").replace("{names}", &names.join(", ")),
        );
    }

    /// What cutting only at key frames would do to the parts.
    fn key_frame_words(&self, looked: Option<&Looked>) -> String {
        let mut words =
            i18n("Nothing is made again, but the cuts move and a little of what left may stay.");
        match looked {
            Some(Looked::CanCopy(cut)) => {
                let moved = shifts(&self.request.kept, &cut.parts(), self.request.mode);
                for line in moved.iter().take(MOST_SHIFTS) {
                    words.push('\n');
                    words.push_str(line);
                }
                if moved.len() > MOST_SHIFTS {
                    words.push_str("\n…");
                }
            }
            Some(Looked::CannotCopy(obstacle)) => {
                words.push('\n');
                words.push_str(&obstacle_words(*obstacle));
            }
            Some(Looked::Failed(message)) => {
                words.push('\n');
                words.push_str(message);
            }
            Some(Looked::Asked) | None => {}
        }
        // The row reads its subtitle as markup.
        gtk::glib::markup_escape_text(&words).into()
    }

    /// Save as chosen, or hand the parts to the converter.
    fn proceed(&self) {
        match &*self.looked() {
            Some(Looked::CanCopy(cut)) if !self.takes_changes() => {
                let (text, folder) = (self.name.text(), self.folder.borrow());
                if let (Ok(name), Some(folder)) = (file_name(&text), &*folder) {
                    let turn = self.request.turn.map_or(Turn::None, turn_by);
                    (self.act)(CutAction::Write {
                        cut: Box::new(cut.as_ref().clone().turned(turn)),
                        wanted: folder.join(format!("{name}.{}", cut.extension())),
                    });
                }
            }
            _ => {
                let chosen = self.chosen.borrow();
                let SaveRequest { turn, changes, .. } = &self.request;
                let changes = changes
                    .iter()
                    .zip(&*chosen)
                    .filter(|(_, is_chosen)| self.is_changed.get() && **is_chosen)
                    .map(|(change, _)| change);
                let turn = turn.map(|degrees| Change::Shown(Adjustment::Rotation(degrees)));
                let changes = turn.into_iter().chain(changes.cloned()).collect();
                (self.act)(CutAction::HandOver { changes });
            }
        }
    }

    fn show_saving(&self, saving: &Saving) {
        let page = match saving {
            Saving::Writing { name, fraction, .. } => {
                self.progress
                    .title
                    .set_label(&i18n("Saving “{name}”").replace("{name}", name));
                self.progress.bar.set_fraction(*fraction);
                "writing"
            }
            Saving::Failed(message) => {
                self.failure.set_label(message);
                "failed"
            }
            Saving::Saved(path) => {
                self.done.set_label(
                    &i18n("{name}, in the folder {folder}. The original did not change.")
                        .replace("{folder}", &path.parent().map_or_default(files::file_name))
                        .replace("{name}", &files::file_name(path)),
                );
                self.saved.replace(Some(path.clone()));
                "saved"
            }
        };
        self.footer.set_visible(false);
        if self.pages.visible_child_name().as_deref() == Some(page) {
            return;
        }
        self.pages.set_visible_child_name(page);
        let told = match saving {
            Saving::Writing { .. } => return,
            Saving::Failed(message) => {
                format!("{}. {message}", i18n("The new video was not saved"))
            }
            Saving::Saved(_) => format!("{}. {}", i18n("New video ready"), self.done.label()),
        };
        let priority = gtk::AccessibleAnnouncementPriority::Medium;
        announce_from_window(&self.pages, &told, priority);
    }
}

impl Says {
    fn new() -> Self {
        let root = gtk::Box::builder()
            .spacing(12)
            .css_classes(["cut-says"])
            .build();
        let icon = gtk::Image::builder()
            .valign(gtk::Align::Start)
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        let title = line("");
        title.add_css_class("heading");
        title.set_accessible_role(gtk::AccessibleRole::Status);
        let line = line("");
        let words = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .hexpand(true)
            .build();
        words.append(&title);
        words.append(&line);
        root.append(&icon);
        root.append(&words);
        Self {
            root,
            icon,
            title,
            line,
        }
    }

    fn show(&self, title: &str, line: &str, is_warning: bool) {
        self.title.set_label(title);
        self.line.set_visible(!line.is_empty());
        self.line.set_label(line);
        set_class(&self.root, "cannot-copy", is_warning);
        self.icon.set_icon_name(Some(if is_warning {
            "dialog-warning-symbolic"
        } else {
            "dialog-information-symbolic"
        }));
    }
}

fn line(words: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(words)
        // The dialog is as tall as its labels at their least width.
        .width_chars(LINE_CHARS)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .build()
}

/// A choice of the group `after` began, as a row of `rows`.
fn radio(
    rows: &adw::PreferencesGroup,
    title: &str,
    subtitle: &str,
    after: Option<&gtk::CheckButton>,
) -> gtk::CheckButton {
    let check = gtk::CheckButton::builder()
        .valign(gtk::Align::Center)
        .build();
    check.set_group(after);
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(subtitle)
        .activatable_widget(&check)
        .build();
    row.add_prefix(&check);
    check.update_property(&[gtk::accessible::Property::Label(title)]);
    rows.add(&row);
    check
}

/// A row of `rows` that takes `change` into the new file or leaves it out.
fn change_row(rows: &adw::PreferencesGroup, change: &Change) -> gtk::CheckButton {
    let check = gtk::CheckButton::builder()
        .active(true)
        .valign(gtk::Align::Center)
        .build();
    let row = adw::ActionRow::builder()
        .use_markup(false)
        .title(change.label())
        .activatable_widget(&check)
        .build();
    row.add_prefix(&check);
    row.add_suffix(
        &gtk::Label::builder()
            .label(change.part())
            .css_classes(["dimmed"])
            .build(),
    );
    check.update_property(&[gtk::accessible::Property::Label(&change.label())]);
    rows.add(&row);
    check
}

fn page() -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_bottom(12)
        .build()
}

fn progress_page(act: &Rc<dyn Fn(CutAction)>) -> (gtk::Box, ProgressPage) {
    let root = page();
    let title = line("");
    title.add_css_class("heading");
    let bar = gtk::ProgressBar::builder().show_text(true).build();
    bar.update_property(&[gtk::accessible::Property::Label(&i18n("Saving"))]);
    let cancel = gtk::Button::builder()
        .label(i18n("Cancel"))
        .halign(gtk::Align::Center)
        .build();
    cancel.connect_clicked({
        let act = Rc::clone(act);
        move |_| act(CutAction::CancelSaving)
    });
    root.append(&title);
    root.append(&bar);
    root.append(&line(&i18n(
        "You can close this and go back to watching: it goes on saving.",
    )));
    root.append(&cancel);
    (root, ProgressPage { title, bar })
}

fn failed_page(message: &gtk::Label) -> (gtk::Box, gtk::Button) {
    let root = page();
    let title = line(&i18n("The new video was not saved"));
    title.add_css_class("heading");
    let again = gtk::Button::builder()
        .label(i18n("Back"))
        .halign(gtk::Align::Center)
        .build();
    root.append(&title);
    root.append(message);
    root.append(&again);
    (root, again)
}

fn saved_page(words: &gtk::Label) -> (gtk::Box, gtk::Button, gtk::Button) {
    let root = page();
    let title = line(&i18n("New video ready"));
    title.add_css_class("title-3");
    let open = gtk::Button::builder()
        .label(i18n("Open the Video"))
        .css_classes(["suggested-action"])
        .build();
    let folder = gtk::Button::with_label(&i18n("Open Folder"));
    root.append(&title);
    root.append(words);
    root.append(&open);
    root.append(&folder);
    (root, open, folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the player's adjustments the parts go to the converter, only with
    /// the changes left checked and always turned as shown.
    #[test]
    #[cfg(not(miri))]
    #[ignore = "requires an isolated GTK session"]
    fn only_checked_changes_are_handed_over() {
        gtk::init().unwrap();
        adw::init().unwrap();
        let acted: Rc<RefCell<Vec<CutAction>>> = Rc::default();
        let act: Rc<dyn Fn(CutAction)> = {
            let acted = Rc::clone(&acted);
            Rc::new(move |action| acted.borrow_mut().push(action))
        };
        let request = SaveRequest {
            path: PathBuf::from("/v/Beach.mp4"),
            kept: vec![Cut {
                start: 1.0,
                stop: 2.0,
            }],
            mode: PartsMode::Keep,
            seconds: 0.0,
            words: String::new(),
            turn: Some(90),
            changes: vec![
                Change::Shown(Adjustment::SourceColors(1)),
                Change::Shown(Adjustment::AudioDelay(0.25)),
            ],
            player_only: vec!["Volume".to_owned()],
        };
        let nothing_to_choose = SaveRequest {
            changes: Vec::new(),
            ..request.clone()
        };
        let whole = SaveRequest {
            kept: Vec::new(),
            ..nothing_to_choose.clone()
        };
        let form = Form::new(&BigDialogPage::scrolled(), nothing_to_choose, &act);
        form.show();
        assert!(form.left_out.get_visible());

        let form = Form::new(&BigDialogPage::scrolled(), whole, &act);
        form.show();
        assert_eq!(form.name.text(), "Beach (turned)");
        assert!(!form.advanced.get_visible(), "there are no cuts to move");
        assert_eq!(form.save.label().unwrap(), "Save");

        let form = Form::new(&BigDialogPage::scrolled(), request, &act);
        form.show();
        assert!(!form.save.is_sensitive(), "the file is still looked into");
        assert!(!form.changes.get_visible());
        assert!(!form.left_out.get_visible());

        form.is_changed.set(true);
        form.chosen.borrow_mut()[0] = false;
        form.show();
        assert_eq!(
            form.save.label().unwrap(),
            "Continue in Big Video Converter"
        );
        assert_eq!(form.left_out.label(), "Not in the new file: Volume.");
        form.proceed();
        let acted = acted.take();
        let [CutAction::HandOver { changes }] = &acted[..] else {
            panic!("{acted:?}");
        };
        let labels: Vec<String> = changes.iter().map(Change::label).collect();
        let turned = Adjustment::Rotation(90);
        assert_eq!(
            labels,
            [turned.label(), Adjustment::AudioDelay(0.25).label()]
        );
    }
}
