//! The queue on screen: a picture of each video, what it is, what becomes of
//! it and what may be done with it. Only the rows that show have widgets.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use big_converter_ui::{Ordering, Shot, order_by_dragging, order_with_keys};
use big_gtk_kit::tooltip::{icon_button, name_control};
use big_media_convert::{ConvertedVideo, Crop, Turn};
use big_media_data::i18n::{i18n, ni18n};
use big_relm4_components::feedback::announce::announce;
use big_relm4_components::layout::hamburger_menu::{
    BigContextMenu, BigContextMenuContent, BigMenuModelPopoverLabels, attach_context_menu,
};
use big_relm4_components::text::file_size;
use gtk::{gdk, gio, glib, pango};

use crate::conversion_details::running;
use crate::joined::Joined;
use crate::names;
use crate::one_video::still;
use crate::pictures::thumbnail;
use crate::plan::{Fate, about};
use crate::queue::{EntryState, Queue, QueueEntry, Work};

/// The window's actions on one video, each taking its [`QueueEntry::id`].
pub mod actions {
    /// Take it out of the queue.
    pub const REMOVE: &str = "remove-entry";
    /// Play it, or what was made of it.
    pub const PLAY: &str = "play-entry";
    /// Let it become several files instead of losing quality.
    pub const SPLIT: &str = "split-entry";
    /// Convert it even though it already is as wanted.
    pub const CONVERT_ANYWAY: &str = "convert-anyway";
    /// Choose another folder, after there was no room in one.
    pub const SAVE_ELSEWHERE: &str = "save-elsewhere";
    /// Change its picture, sound and length in the editor.
    pub const EDIT: &str = "edit-entry";
    /// Choose for it alone.
    pub const SHOW_OPTIONS: &str = "show-options";
    /// Tell how its conversion goes, or went.
    pub const SHOW_DETAILS: &str = "show-details";
    /// Tell all about the file.
    pub const DESCRIBE: &str = "describe-entry";
    /// Show the source in the file manager.
    pub const SHOW_SOURCE: &str = "show-source";
    /// Move the file to the Trash, or delete it.
    pub const DELETE: &str = "delete-entry";
}

/// The picture of a video, in pixels.
const THUMBNAIL: (i32, i32) = (128, 72);
/// Width under which the words of a row keep no button beside them.
const LEAST_WORDS: i32 = 180;

/// What the rows share.
pub struct Shared {
    /// How the queue is put in order.
    pub ordering: Rc<Ordering<QueueEntry>>,
    /// Play the file at this path.
    pub play: Box<dyn Fn(PathBuf)>,
}

/// A list of the videos of `queue`, whose menus open on `host`, a widget that
/// holds it and does not scroll.
#[must_use]
pub fn queue_list(
    queue: &Queue,
    shared: &Rc<Shared>,
    host: &impl IsA<gtk::Widget>,
) -> gtk::ListView {
    let factory = gtk::SignalListItemFactory::new();
    let menu = BigContextMenu::new(host);
    factory.connect_setup({
        let shared = Rc::clone(shared);
        move |_, item| {
            if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
                item.set_child(Some(&QueueRow::new(&shared, &menu, item)));
                item.set_activatable(false);
            }
        }
    });
    let row_of = |item: &glib::Object| {
        let item = item.downcast_ref::<gtk::ListItem>()?.clone();
        Some((item.child().and_downcast::<QueueRow>()?, item))
    };
    factory.connect_bind(move |_, item| {
        if let Some((row, item)) = row_of(item)
            && let Some(entry) = item.item().and_downcast::<QueueEntry>()
        {
            row.bind(entry);
        }
    });
    factory.connect_unbind(move |_, item| {
        if let Some((row, _)) = row_of(item) {
            row.unbind();
        }
    });
    let list = gtk::ListView::builder()
        .model(&gtk::NoSelection::new(Some(queue.model().clone())))
        .factory(&factory)
        .css_classes(["conversion-queue"])
        .build();
    list.update_property(&[gtk::accessible::Property::Label(&i18n("Videos to convert"))]);
    order_with_keys(&list, &shared.ordering, entry_of);
    list
}

/// The entry `row` shows.
fn entry_of(row: &gtk::Widget) -> Option<QueueEntry> {
    row.downcast_ref::<QueueRow>()?.entry()
}

mod imp {
    use std::cell::{OnceCell, RefCell};
    use std::rc::Rc;

    use adw::subclass::prelude::*;
    use gtk::glib;

    use super::Shared;
    use crate::queue::QueueEntry;

    #[derive(Default)]
    pub struct QueueRow {
        pub(super) parts: OnceCell<super::Parts>,
        pub(super) shared: OnceCell<Rc<Shared>>,
        /// What a screen reader stops at.
        pub(super) item: glib::WeakRef<gtk::ListItem>,
        pub(super) bound: RefCell<Option<(QueueEntry, glib::SignalHandlerId)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for QueueRow {
        const NAME: &'static str = "BigVideoConverterQueueRow";
        type Type = super::QueueRow;
        type ParentType = gtk::Box;
    }

    impl ObjectImpl for QueueRow {}
    impl WidgetImpl for QueueRow {}
    impl BoxImpl for QueueRow {}
}

glib::wrapper! {
    /// One video.
    pub struct QueueRow(ObjectSubclass<imp::QueueRow>)
        @extends gtk::Box, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

/// A line that starts with an icon.
pub struct Line {
    pub widget: gtk::Box,
    icon: gtk::Image,
    label: gtk::Label,
}

impl Line {
    pub fn new() -> Self {
        let icon = gtk::Image::builder()
            .valign(gtk::Align::Start)
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        let label = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(pango::WrapMode::WordChar)
            .css_classes(["numeric"])
            .build();
        let widget = gtk::Box::builder().spacing(8).build();
        widget.append(&icon);
        widget.append(&label);
        Self {
            widget,
            icon,
            label,
        }
    }

    /// Say `text` after the icon of `mark`; nothing shows without a text.
    pub fn show(&self, text: &str, mark: Option<Mark>) {
        self.widget.set_visible(!text.is_empty());
        self.label.set_label(text);
        self.icon.set_visible(mark.is_some());
        if let Some(mark) = mark {
            let (icon, class) = mark.icon();
            self.icon.set_icon_name(Some(icon));
            self.icon.set_css_classes(&[class]);
        }
    }
}

/// How what a line says is to be taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Good,
    Warning,
    Bad,
}

impl Mark {
    fn icon(self) -> (&'static str, &'static str) {
        match self {
            Self::Good => ("object-select-symbolic", "success"),
            Self::Warning => ("dialog-warning-symbolic", "warning"),
            Self::Bad => ("dialog-error-symbolic", "error"),
        }
    }
}

/// What the picture of a video depends on.
#[derive(Clone, PartialEq)]
struct Pictured {
    path: PathBuf,
    /// With the size of the picture it cuts.
    crop: Option<(Crop, (u32, u32))>,
    turned: (Turn, bool),
    /// Nothing shows beside it in the new video.
    is_covering: bool,
}

impl Pictured {
    fn of(state: &EntryState) -> Self {
        let crop = state.edits.as_ref().and_then(|edits| edits.crop);
        let size = state.source().map(|source| source.size());
        Self {
            path: state.path.clone(),
            crop: crop.zip(size),
            turned: state.own.turned(state.edits.as_ref()),
            is_covering: state.joined.as_ref().is_some_and(Joined::is_covering),
        }
    }

    async fn picture(&self) -> Option<gdk::Paintable> {
        let texture = thumbnail(self.path.clone()).await?;
        if self.crop.is_none() && self.turned == (Turn::None, false) {
            return Some(texture.upcast());
        }
        let (crop, size) = self.crop.unzip();
        still(&texture, size.unwrap_or_default(), crop, self.turned)
    }
}

struct Parts {
    picture: Shot,
    /// What the picture is of.
    pictured: RefCell<Option<Pictured>>,
    title: gtk::Label,
    about: gtk::Label,
    /// What becomes of it, or became.
    told: Line,
    /// What a person would miss.
    warnings: Line,
    /// The one thing to do about what they say.
    answer: gtk::Button,
    progress: gtk::ProgressBar,
    /// The files made, when they are several.
    files: gtk::ListBox,
    edit: gtk::Button,
    options: gtk::Button,
    watch: gtk::Button,
    details: gtk::Button,
    copy: gtk::Button,
    /// Takes it out of the queue, or stops its conversion.
    remove: gtk::Button,
    is_stopping: Cell<bool>,
    /// The buttons that act on the entry.
    acting: Vec<gtk::Button>,
}

impl QueueRow {
    fn new(shared: &Rc<Shared>, menu: &BigContextMenu, item: &gtk::ListItem) -> Self {
        let row: Self = glib::Object::builder()
            .property("spacing", 12)
            .property("css-classes", ["queue-row", "video-row"].as_slice())
            .build();
        let (thumbnail, picture) = thumbnail_button();
        let title = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::Middle)
            .build();
        let about = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dimmed", "numeric"])
            .build();
        let (told, warnings) = (Line::new(), Line::new());
        let answer = gtk::Button::builder().halign(gtk::Align::Start).build();
        let progress = gtk::ProgressBar::new();
        progress.update_property(&[gtk::accessible::Property::Label(&i18n("Converting"))]);
        let files = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["new-files"])
            .build();
        files.update_property(&[gtk::accessible::Property::Label(&i18n("New files"))]);
        let words = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .width_request(LEAST_WORDS)
            .build();
        for part in [
            title.upcast_ref::<gtk::Widget>(),
            about.upcast_ref(),
            told.widget.upcast_ref(),
            progress.upcast_ref(),
            warnings.widget.upcast_ref(),
            answer.upcast_ref(),
            files.upcast_ref(),
        ] {
            words.append(part);
        }

        let classes = ["flat", "circular", "image-button"];
        let edit = icon_button("document-edit-symbolic", &i18n("Edit"), &classes);
        edit.set_action_name(Some(&format!("win.{}", actions::EDIT)));
        let options = gtk::Button::builder()
            .label(i18n("Options"))
            .action_name(format!("win.{}", actions::SHOW_OPTIONS))
            .build();
        let watch = watch_button();
        watch.set_action_name(Some(&format!("win.{}", actions::PLAY)));
        let details = gtk::Button::builder()
            .label(i18n("Details"))
            .action_name(format!("win.{}", actions::SHOW_DETAILS))
            .build();
        let copy = icon_button("edit-copy-symbolic", &i18n("Copy the new file"), &classes);
        copy.connect_clicked({
            let row = row.downgrade();
            move |copy| {
                let entry = row.upgrade().and_then(|row| row.entry());
                if let Some(made) = entry
                    .as_ref()
                    .map(QueueEntry::state)
                    .as_deref()
                    .and_then(made)
                {
                    copy_files(made, copy);
                    copy.set_icon_name("object-select-symbolic");
                }
            }
        });
        let remove = icon_button(
            "window-close-symbolic",
            &i18n("Remove from the List"),
            &classes,
        );
        remove.set_action_name(Some(&format!("win.{}", actions::REMOVE)));
        let offers = gtk::Box::builder()
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();
        for button in [&edit, &options, &watch, &details, &copy] {
            offers.append(button);
        }
        // Under the words where the window leaves them little room.
        let told_and_offers = adw::WrapBox::builder()
            .child_spacing(12)
            .line_spacing(8)
            .wrap_policy(adw::WrapPolicy::Minimum)
            .justify(adw::JustifyMode::Fill)
            .justify_last_line(true)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        told_and_offers.append(&words);
        told_and_offers.append(&offers);
        remove.set_valign(gtk::Align::Center);
        row.append(&thumbnail);
        row.append(&told_and_offers);
        row.append(&remove);
        let acting = vec![
            thumbnail,
            answer.clone(),
            edit.clone(),
            options.clone(),
            watch.clone(),
            details.clone(),
            remove.clone(),
        ];
        let _ = row.imp().parts.set(Parts {
            picture,
            pictured: RefCell::default(),
            title,
            about,
            told,
            warnings,
            answer,
            progress,
            files,
            edit,
            options,
            watch,
            details,
            copy,
            remove,
            is_stopping: Cell::new(false),
            acting,
        });
        let _ = row.imp().shared.set(Rc::clone(shared));
        row.imp().item.set(Some(item));
        order_by_dragging(&row, &shared.ordering, entry_of);
        attach_context_menu(&row, menu, |row, _, _| {
            let entry = entry_of(row.upcast_ref())?;
            let labels = BigMenuModelPopoverLabels::new(entry.state().title());
            let menu = entry_menu(entry.id(), entry.state().joined.is_some());
            Some(BigContextMenuContent::new(menu, labels))
        });
        row
    }

    /// The entry it shows.
    #[must_use]
    pub fn entry(&self) -> Option<QueueEntry> {
        let bound = self.imp().bound.borrow();
        bound.as_ref().map(|(entry, _)| entry.clone())
    }

    fn bind(&self, entry: QueueEntry) {
        let Some(parts) = self.imp().parts.get() else {
            return;
        };
        for button in &parts.acting {
            button.set_action_target_value(Some(&entry.id().to_variant()));
        }
        let row = self.downgrade();
        let changed = entry.connect_changed(move |entry| {
            if let Some(row) = row.upgrade() {
                row.show_state(&entry.state());
            }
        });
        self.show_state(&entry.state());
        self.imp().bound.replace(Some((entry, changed)));
    }

    /// Show how the video of `state` looks, cut, turned and mirrored.
    fn show_picture(&self, parts: &Parts, state: &EntryState) {
        let pictured = Pictured::of(state);
        if parts.pictured.borrow().as_ref() == Some(&pictured) {
            return;
        }
        parts.pictured.replace(Some(pictured.clone()));
        let row = self.downgrade();
        glib::spawn_future_local(async move {
            let picture = pictured.picture().await;
            // The row may show another video since.
            if let Some(row) = row.upgrade()
                && let Some(parts) = row.imp().parts.get()
                && parts.pictured.borrow().as_ref() == Some(&pictured)
            {
                let is_covering = pictured.is_covering;
                parts.picture.set_picture(picture.as_ref(), is_covering);
            }
        });
    }

    fn unbind(&self) {
        if let Some((entry, changed)) = self.imp().bound.take() {
            entry.disconnect(changed);
        }
        if let Some(parts) = self.imp().parts.get() {
            parts.picture.set_picture(None, false);
            parts.pictured.take();
            parts.files.remove_all();
        }
    }

    fn show_state(&self, state: &EntryState) {
        let (Some(parts), Some(shared)) = (self.imp().parts.get(), self.imp().shared.get()) else {
            return;
        };
        self.show_picture(parts, state);
        let made = made(state);
        let videos: Vec<_> = made.map_or_default(|made| made.videos().collect());
        let title = match videos.as_slice() {
            [(video, _)] => name_of(video),
            _ => state.title(),
        };
        parts.title.set_label(&title);
        parts.title.set_tooltip_text(Some(&title));
        if let Some(item) = self.imp().item.upgrade() {
            item.set_accessible_label(&title);
        }
        let about = if videos.len() == 1 {
            String::new()
        } else {
            about(state)
        };
        parts.about.set_label(&about);
        parts.about.set_visible(!about.is_empty());

        let (text, mark) = told(state);
        parts.told.show(&text, mark);
        parts.warnings.show(&warnings(state), Some(Mark::Warning));
        let is_working = state.work.is_some();
        let answer = answer(state).filter(|_| !is_working);
        parts.answer.set_visible(answer.is_some());
        if let Some((label, action)) = answer {
            parts.answer.set_label(&label);
            parts.answer.set_action_name(Some(&format!("win.{action}")));
        }

        let fraction = match &state.work {
            Some(Work::Running(pace)) => Some(pace.fraction()),
            Some(Work::Waiting) | None => None,
        };
        parts.progress.set_visible(fraction.is_some());
        parts.progress.set_fraction(fraction.unwrap_or(0.0));
        let is_open = matches!(state.fate(), Some(fate) if fate != Fate::HasNone);
        for button in [&parts.edit, &parts.options] {
            button.set_visible(is_open && !is_working);
        }
        parts.watch.set_visible(videos.len() == 1);
        parts.copy.set_visible(made.is_some());
        parts.copy.set_icon_name("edit-copy-symbolic");
        let has_details = state.outcome.is_some() || fraction.is_some();
        parts.details.set_visible(has_details);
        parts.show_files(&videos, shared);
        let stops = matches!(state.work, Some(Work::Running(_)));
        if parts.is_stopping.replace(stops) != stops {
            let name = if stops {
                i18n("Cancel This Video")
            } else {
                i18n("Remove from the List")
            };
            name_control(&parts.remove, &name);
        }
    }
}

impl Parts {
    /// List `videos` when they are several.
    fn show_files(&self, videos: &[(&Path, u64)], shared: &Rc<Shared>) {
        let is_listed = videos.len() > 1;
        self.files.set_visible(is_listed);
        // They change only with a new conversion.
        if is_listed == self.files.first_child().is_some() {
            return;
        }
        self.files.remove_all();
        for (path, bytes) in videos.iter().filter(|_| is_listed) {
            let name = name_of(path);
            let label = gtk::Label::builder()
                .label(&name)
                .tooltip_text(&name)
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(pango::EllipsizeMode::Middle)
                .build();
            let size = gtk::Label::builder()
                .label(file_size(*bytes))
                .css_classes(["dimmed", "numeric"])
                .build();
            let named = i18n("Watch {name}").replace("{name}", &name);
            let watch = icon_button(
                "media-playback-start-symbolic",
                &named,
                &["flat", "circular", "image-button"],
            );
            watch.connect_clicked({
                let (shared, path) = (Rc::clone(shared), path.to_path_buf());
                move |_| (shared.play)(path.clone())
            });
            let line = gtk::Box::builder().spacing(12).build();
            line.append(&label);
            line.append(&size);
            line.append(&watch);
            let row = gtk::ListBoxRow::builder()
                .child(&line)
                .activatable(false)
                .focusable(false)
                .build();
            self.files.append(&row);
        }
    }
}

/// The picture of a video in a button that plays it.
fn thumbnail_button() -> (gtk::Button, Shot) {
    let picture = Shot::default();
    let play = gtk::Image::builder()
        .icon_name("media-playback-start-symbolic")
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .css_classes(["play-mark"])
        .build();
    // Without a main child: the picture would ask for more width in a taller row.
    let overlay = gtk::Overlay::builder()
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["video-picture"])
        .width_request(THUMBNAIL.0)
        .height_request(THUMBNAIL.1)
        .build();
    overlay.add_overlay(&picture);
    overlay.add_overlay(&play);
    let button = gtk::Button::builder()
        .child(&overlay)
        .valign(gtk::Align::Center)
        .css_classes(["flat", "video-thumbnail"])
        .action_name(format!("win.{}", actions::PLAY))
        .build();
    name_control(&button, &i18n("Play Video"));
    (button, picture)
}

pub fn watch_button() -> gtk::Button {
    let content = adw::ButtonContent::builder()
        .icon_name("media-playback-start-symbolic")
        .label(i18n("Watch"))
        .build();
    gtk::Button::builder().child(&content).build()
}

/// What may be done with the entry `id` and, unless it is made of several, with
/// its file.
fn entry_menu(id: u64, is_joined: bool) -> gio::Menu {
    let mut file = vec![
        (i18n("Edit"), actions::EDIT),
        (i18n("Options"), actions::SHOW_OPTIONS),
    ];
    let mut queue = vec![(i18n("Remove from the List"), actions::REMOVE)];
    if !is_joined {
        file.extend([
            (i18n("Play Video"), actions::PLAY),
            (i18n("Video Information"), actions::DESCRIBE),
            (i18n("Open Containing Folder"), actions::SHOW_SOURCE),
        ]);
        queue.push((i18n("Delete From Disk…"), actions::DELETE));
    }
    let menu = gio::Menu::new();
    for (key, items) in [("video-entry-file", file), ("video-entry-queue", queue)] {
        big_gtk_kit::menu::append_refilled_section(&menu, None, key, |section| {
            for (label, action) in items {
                let item = gio::MenuItem::new(Some(&label), None);
                let action = format!("win.{action}");
                item.set_action_and_target_value(Some(&action), Some(&id.to_variant()));
                section.append_item(&item);
            }
        });
    }
    menu
}

fn name_of(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

fn made(state: &EntryState) -> Option<&ConvertedVideo> {
    state.outcome.as_ref()?.as_ref().ok()
}

/// Copy the new videos or, where there is none, the files of their subtitles,
/// and say so where `button` was pressed.
pub fn copy_files(made: &ConvertedVideo, button: &gtk::Button) {
    let mut files: Vec<_> = made
        .videos()
        .map(|(path, _)| gio::File::for_path(path))
        .collect();
    if files.is_empty() {
        files.extend(made.outputs.iter().map(gio::File::for_path));
    }
    button.clipboard().set(&gdk::FileList::from_array(&files));
    let priority = gtk::AccessibleAnnouncementPriority::Medium;
    announce(button, &i18n("New file copied"), priority);
}

/// What becomes of a video, how that goes, or what became of it.
fn told(state: &EntryState) -> (String, Option<Mark>) {
    match (&state.outcome, &state.work) {
        (Some(Ok(made)), _) => (made_of(state, made), Some(Mark::Good)),
        (Some(Err(error)), _) => (error.to_string(), Some(Mark::Bad)),
        (None, Some(Work::Running(_))) => (running(state).join(" · "), None),
        (None, Some(Work::Waiting)) => (i18n("Waiting"), None),
        (None, None) if state.waits_for_borders() => (i18n("Looking for black borders…"), None),
        (None, None) => match &state.plan {
            Some(plan) => {
                let mark = (plan.fate == Fate::Refused).then_some(Mark::Bad);
                (plan.text.clone(), mark)
            }
            None => (i18n("Reading…"), None),
        },
    }
}

/// "110 MB, was 380 MB"; the files of a split video are listed under it.
fn made_of(state: &EntryState, made: &ConvertedVideo) -> String {
    let count = made.videos().count();
    let new = file_size(made.videos().map(|(_, size)| size).sum());
    let mut text = match (count, &state.joined) {
        (0, _) => names::subtitle_files(made.outputs.len()),
        (1, None) => i18n("{size}, was {before}")
            .replace("{size}", &new)
            .replace("{before}", &file_size(state.bytes())),
        (1, Some(_)) => new,
        _ => ni18n(
            "{count} file, {size} in all",
            "{count} files, {size} in all",
            count as u64,
        )
        .replace("{count}", &count.to_string())
        .replace("{size}", &new),
    };
    if let Some(original) = &made.original {
        text = format!("{text}\n{}", original.message);
    }
    text
}

/// The words and the action of what there is to do about what a row says.
fn answer(state: &EntryState) -> Option<(String, &'static str)> {
    if state.lacked_room() {
        return Some((i18n("Save Somewhere Else…"), actions::SAVE_ELSEWHERE));
    }
    match state.fate()? {
        Fate::Stays | Fate::IsCopied => Some((i18n("Convert Anyway"), actions::CONVERT_ANYWAY)),
        Fate::Converts | Fate::HasNone | Fate::Refused => {
            let split = state.plan.as_ref()?.split.clone()?;
            Some((split, actions::SPLIT))
        }
    }
}

/// What the person would miss, until it was converted.
fn warnings(state: &EntryState) -> String {
    let Some(plan) = state.plan.as_ref().filter(|_| state.outcome.is_none()) else {
        return String::new();
    };
    let mut warnings = plan.warnings.clone();
    warnings.extend(state.stays().cloned());
    warnings.join("\n")
}
