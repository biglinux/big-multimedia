//! The dialog that finds the photos and videos of this computer and of what is
//! connected to it, to put some into the video.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use adw::prelude::*;
use big_gtk_kit::dialog::{Dialog, WeakDialog};
use big_gtk_kit::file_dialog::{FileRequest, local_path, present};
use big_gtk_kit::tooltip::{icon_toggle_button, labeled_icon_button};
use big_item_view::ItemView;
use big_media_app::files::mounted_drives;
use big_os_kit::settings::{UserDir, home_dir, user_dir};
use big_relm4_components::feedback::announce::announce_from_window;
use big_relm4_components::layout::window_handle::header_bar;
use gtk::{gio, glib, pango};

use super::Input;
use super::found::{Found, find_in, sort};
use super::on_top::OnTopAct;
use super::tiles::{Chosen, Tiles};
use crate::i18n::{i18n, ni18n};

/// Width under which the places go over the files.
const LEAST_BESIDE: f64 = 640.0;

/// What is shown of a place.
const LOOKING: &str = "looking";
const NONE: &str = "none";
const FILES: &str = "files";

/// A folder with photos and videos, or those of several.
struct Place {
    row: gtk::ListBoxRow,
    name: String,
    /// None for those WhatsApp made, wherever they are.
    folder: Option<PathBuf>,
    /// One of the account's own folders.
    is_own: bool,
    /// How many files it has, beside its name.
    count: gtk::Stack,
    files: RefCell<Option<Rc<[Found]>>>,
}

struct Picker {
    window: glib::WeakRef<adw::ApplicationWindow>,
    dialog: WeakDialog,
    split: adw::OverlaySplitView,
    title: adw::WindowTitle,
    list: gtk::ListBox,
    /// As they are in that list.
    places: RefCell<Vec<Rc<Place>>>,
    /// Whether the drives are among them yet.
    knows_drives: Cell<bool>,
    /// Where the files of the video are.
    near: Option<PathBuf>,
    pages: gtk::Stack,
    /// The button of the page that says there is nothing.
    other_here: gtk::Button,
    view: ItemView,
    tiles: Rc<Tiles>,
    wanted: Wanted,
    told: gtk::Label,
    add: gtk::Button,
    /// Ends the search of the folders.
    stop: Arc<AtomicBool>,
    input: relm4::Sender<Input>,
}

/// What a person is asked for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Wanted {
    /// Any number of them, to put into the video.
    PhotosAndVideos,
    /// One of them, to put over the picture.
    OnTop,
}

impl Wanted {
    fn title(self) -> String {
        match self {
            Self::PhotosAndVideos => i18n("Add Photos and Videos"),
            Self::OnTop => i18n("Choose a Photo or Video"),
        }
    }
}

/// Ask over `window` for what is `wanted`. The files of the video are in the
/// folder `near`.
pub(super) fn pick(
    window: &adw::ApplicationWindow,
    near: Option<&Path>,
    wanted: Wanted,
    input: &relm4::Sender<Input>,
) -> WeakDialog {
    let picker = open(window, near, wanted, input, mounted);
    picker.dialog.clone()
}

fn open(
    window: &adw::ApplicationWindow,
    near: Option<&Path>,
    wanted: Wanted,
    input: &relm4::Sender<Input>,
    find_drives: impl FnOnce() -> Vec<Drive> + Send + 'static,
) -> Rc<Picker> {
    let tiles = Tiles::new(wanted == Wanted::PhotosAndVideos);
    let view = tiles.view();
    view.set_enable_rubberband(wanted != Wanted::OnTop);
    let other_here = other_folder();
    let pages = pages(&view, &other_here);
    let list = gtk::ListBox::builder()
        .css_classes(["navigation-sidebar"])
        // The focus that a dialog gives its first row would choose it.
        .selection_mode(gtk::SelectionMode::None)
        .build();
    list.update_property(&[gtk::accessible::Property::Label(&i18n("Folders"))]);
    let other = other_folder();
    let split = adw::OverlaySplitView::builder()
        .min_sidebar_width(220.0)
        .max_sidebar_width(280.0)
        .sidebar(&sidebar(&list, &other))
        .content(&pages)
        .build();

    let title = adw::WindowTitle::new(&wanted.title(), "");
    let shows_places = icon_toggle_button("sidebar-show-symbolic", &i18n("Folders"), true, &[]);
    shows_places.set_visible(false);
    split
        .bind_property("show-sidebar", &shows_places, "active")
        .bidirectional()
        .sync_create()
        .build();
    let bar = header_bar(adw::HeaderBar::builder().title_widget(&title));
    bar.pack_start(&shows_places);

    let told = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .build();
    let cancel = gtk::Button::with_label(&i18n("Cancel"));
    let add = gtk::Button::builder()
        .css_classes(["suggested-action"])
        .build();
    let foot = gtk::Box::builder()
        .spacing(12)
        .margin_start(16)
        .margin_end(16)
        .margin_top(12)
        .margin_bottom(12)
        .build();
    foot.append(&told);
    foot.append(&cancel);
    foot.append(&add);
    let content = adw::ToolbarView::builder().content(&split).build();
    content.add_top_bar(&bar);
    content.add_bottom_bar(&foot);

    let dialog = Dialog::builder(Some(window))
        .title(wanted.title())
        .content_width(960)
        .content_height(640)
        .child(&content)
        .build();
    fold(&dialog, &split, &shows_places);

    let picker = Rc::new(Picker {
        window: window.downgrade(),
        dialog: dialog.downgrade(),
        split,
        title,
        list,
        places: RefCell::default(),
        knows_drives: Cell::default(),
        near: near.map(Path::to_owned),
        pages,
        other_here,
        view,
        tiles,
        wanted,
        told,
        add,
        stop: Arc::default(),
        input: input.clone(),
    });
    picker.connect(&other);
    picker.tell();
    for (at, place) in own_places().enumerate() {
        picker.look_in(at, place);
    }
    picker.look_for_drives(find_drives);
    cancel.connect_clicked({
        let dialog = dialog.downgrade();
        move |_| {
            if let Some(dialog) = dialog.upgrade() {
                dialog.close();
            }
        }
    });
    // The dialog keeps it until it closes.
    let kept = Rc::clone(&picker);
    dialog.connect_closed(move |_| kept.stop.store(true, Ordering::Relaxed));
    dialog.present();
    picker
}

impl Picker {
    fn connect(self: &Rc<Self>, other: &gtk::Button) {
        let picker = Rc::downgrade(self);
        self.list.connect_row_selected(move |_, row| {
            if let (Some(picker), Some(row)) = (picker.upgrade(), row) {
                picker.show_files_of(row.index());
            }
        });
        let picker = Rc::downgrade(self);
        self.list.connect_row_activated(move |_, row| {
            if let Some(picker) = picker.upgrade() {
                picker.choose_place(row);
            }
        });
        let picker = Rc::downgrade(self);
        self.split.connect_collapsed_notify(move |_| {
            if let Some(picker) = picker.upgrade() {
                picker.say_place();
            }
        });
        for other in [other, &self.other_here] {
            let picker = Rc::downgrade(self);
            other.connect_clicked(move |_| {
                if let Some(picker) = picker.upgrade() {
                    picker.ask_folder();
                }
            });
        }
        let picker = Rc::downgrade(self);
        self.add.connect_clicked(move |_| {
            if let Some(picker) = picker.upgrade() {
                picker.finish();
            }
        });
        let picker = Rc::downgrade(self);
        self.view.connect_activate(move |view, at| {
            if let Some(picker) = picker.upgrade() {
                if picker.tiles.chosen.borrow().len() == 0
                    && let Some(model) = view.model()
                {
                    model.select_item(at, false);
                }
                picker.finish();
            }
        });
    }

    /// Hand over the files chosen.
    fn finish(&self) {
        let mut chosen = self.tiles.chosen.take().into_order();
        match self.wanted {
            _ if chosen.is_empty() => {}
            Wanted::PhotosAndVideos => {
                let _ = self.input.send(Input::AddInOrder(chosen));
            }
            Wanted::OnTop => {
                let file = chosen.pop().map(OnTopAct::AddFile);
                let _ = file.map(|act| self.input.send(Input::OnTop(act)));
            }
        }
        if let Some(dialog) = self.dialog.upgrade() {
            dialog.close();
        }
    }

    fn ask_folder(self: &Rc<Self>) {
        let request = FileRequest::select_folder().titled(i18n("Other Folder"));
        let window = self.window.upgrade();
        let picker = Rc::downgrade(self);
        present(window.and_upcast_ref(), request, move |answer| {
            if let (Some(picker), Some(folder)) = (picker.upgrade(), local_path(answer)) {
                picker.go_to(folder);
            }
        });
    }

    /// Show the files in `folder`, which joins the places.
    fn go_to(self: &Rc<Self>, folder: PathBuf) {
        let row = {
            let places = self.places.borrow();
            let known = places
                .iter()
                .find(|place| place.folder.as_ref() == Some(&folder));
            known.map(|place| place.row.clone())
        };
        let row = row.unwrap_or_else(|| {
            let place = Place::of(folder);
            let row = place.row.clone();
            let end = self.places.borrow().len();
            self.look_in(end, place);
            row
        });
        self.choose_place(&row);
    }

    fn choose_place(&self, row: &gtk::ListBoxRow) {
        self.list.set_selection_mode(gtk::SelectionMode::Single);
        self.list.select_row(Some(row));
        if self.split.is_collapsed() {
            self.split.set_show_sidebar(false);
        }
    }

    /// Look for the drives beside the window: one that sleeps answers late.
    fn look_for_drives(self: &Rc<Self>, find: impl FnOnce() -> Vec<Drive> + Send + 'static) {
        let picker = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let drives = gio::spawn_blocking(find).await;
            if let Some(picker) = picker.upgrade() {
                picker.add_drives(drives.unwrap_or_default());
            }
        });
    }

    /// Put `drives` before the account's folders, and the folder of the video
    /// after them where no place holds it.
    fn add_drives(self: &Rc<Self>, drives: Vec<Drive>) {
        let has_whatsapp = {
            let places = self.places.borrow();
            places.first().is_some_and(|place| place.folder.is_none())
        };
        for (at, drive) in (usize::from(has_whatsapp)..).zip(drives) {
            self.look_in(at, drive.place());
        }
        if let Some(near) = self.near.clone() {
            let end = {
                let places = self.places.borrow();
                let is_held = places.iter().any(|place| place.holds(&near));
                (!is_held).then_some(places.len())
            };
            if let Some(end) = end {
                self.look_in(end, Place::of(near));
            }
        }
        self.knows_drives.set(true);
        if self.list.selected_row().is_none() {
            self.settle();
        }
    }

    /// Put `place` at `at` of the list, and look for its files.
    fn look_in(self: &Rc<Self>, at: usize, place: Place) {
        let place = Rc::new(place);
        self.places.borrow_mut().insert(at, Rc::clone(&place));
        self.list
            .insert(&place.row, i32::try_from(at).unwrap_or(-1));
        let Some(folder) = place.folder.clone() else {
            return;
        };
        let (picker, place) = (Rc::downgrade(self), Rc::downgrade(&place));
        let stop = Arc::clone(&self.stop);
        glib::spawn_future_local(async move {
            let look = move || folder.is_dir().then(|| find_in(&folder, &stop));
            let files = gio::spawn_blocking(look).await;
            if let (Some(picker), Some(place)) = (picker.upgrade(), place.upgrade()) {
                picker.found(&place, files.unwrap_or_default());
            }
        });
    }

    /// Take the `files` of `place`, or None where there is no such folder.
    fn found(self: &Rc<Self>, place: &Place, files: Option<Vec<Found>>) {
        if place.is_own && files.is_none() {
            self.places.borrow_mut().retain(|it| it.row != place.row);
            self.list.remove(&place.row);
        } else {
            place.fill(files.unwrap_or_default());
        }
        if place.is_own && self.own().all(|place| place.is_known()) {
            self.gather_whatsapp();
        }
        match self.list.selected_row() {
            Some(row) if row == place.row => self.show_files_of(row.index()),
            Some(_) => {}
            None => self.settle(),
        }
    }

    fn own(&self) -> impl Iterator<Item = Rc<Place>> {
        let places = self.places.borrow().clone();
        places.into_iter().filter(|place| place.is_own)
    }

    /// Offer apart what WhatsApp put into the account's folders.
    fn gather_whatsapp(&self) {
        let mut files = Vec::new();
        for place in self.own() {
            let all = place.files.borrow();
            let all = all.iter().flat_map(|files| files.iter());
            files.extend(all.filter(|file| file.is_from_whatsapp()).cloned());
        }
        if files.is_empty() {
            return;
        }
        sort(&mut files);
        // A folder inside another was read twice.
        files.dedup_by(|one, other| one.path == other.path);
        let place = Place::new("WhatsApp".to_owned(), "phone-symbolic", None);
        place.fill(files);
        self.list.prepend(&place.row);
        self.places.borrow_mut().insert(0, Rc::new(place));
    }

    /// Choose a place for a person who did not: the one of the video, or else
    /// the first with files. An account may have no place at all.
    fn settle(&self) {
        let places = self.places.borrow().clone();
        let near = self.near.as_deref();
        let near = near.and_then(|near| places.iter().find(|place| place.holds(near)));
        let waits = near.is_some_and(|near| !near.is_known())
            // The account's folders tell of WhatsApp too.
            || self.own().any(|place| !place.is_known());
        if waits {
            return;
        }
        let near = near.filter(|near| near.has_files());
        if near.is_none() && !self.knows_drives.get() {
            return;
        }
        let first = || {
            let mut rest = places.iter();
            rest.find(|place| place.has_files() || !place.is_known())
                .or(places.first())
        };
        let Some(place) = near.or_else(first) else {
            self.pages.set_visible_child_name(NONE);
            if let Some(dialog) = self.dialog.upgrade() {
                dialog.dialog().set_focus(Some(&self.other_here));
            }
            return;
        };
        if place.is_known() {
            self.choose_place(&place.row);
            self.view.grab_focus();
        }
    }

    /// Show the files of the place at `index` of the list.
    fn show_files_of(self: &Rc<Self>, index: i32) {
        let place = usize::try_from(index).ok();
        let place = place.and_then(|index| self.places.borrow().get(index).cloned());
        let Some(place) = place else {
            return;
        };
        self.say_place();
        let files = place.files.borrow().clone();
        let page = match &files {
            None => LOOKING,
            Some(files) if files.is_empty() => NONE,
            Some(_) => FILES,
        };
        self.pages.set_visible_child_name(page);
        let files = files.unwrap_or_default();
        self.tiles.show(&files);
        self.view.set_model(Some(&self.selection(&files)));
        self.view.start_over();
    }

    /// Name the place that is shown where the list of them is not.
    fn say_place(&self) {
        let row = self.list.selected_row();
        let row = row.filter(|_| self.split.is_collapsed());
        let index = row.and_then(|row| usize::try_from(row.index()).ok());
        let places = self.places.borrow();
        let place = index.and_then(|index| places.get(index));
        self.title
            .set_subtitle(place.map_or("", |place| &place.name));
    }

    /// A model of `files` by days, with those chosen before selected.
    fn selection(self: &Rc<Self>, files: &Rc<[Found]>) -> gtk::SelectionModel {
        let mut days = gio::ListStore::new::<glib::BoxedAnyObject>();
        days.extend(files.iter().map(|file| glib::BoxedAnyObject::new(file.day)));
        let by_day = gtk::SortListModel::new(Some(days), None::<gtk::Sorter>);
        let day = |item: &glib::Object| {
            let item = item.downcast_ref::<glib::BoxedAnyObject>();
            item.map(|day| *day.borrow::<i32>())
        };
        by_day.set_section_sorter(Some(&gtk::CustomSorter::new(move |one, other| {
            day(other).cmp(&day(one)).into()
        })));
        if self.wanted == Wanted::OnTop {
            return self.one_of(by_day, files);
        }
        let model = gtk::MultiSelection::new(Some(by_day));
        let selected = gtk::Bitset::new_empty();
        {
            let chosen = self.tiles.chosen.borrow();
            for (at, _) in (0..)
                .zip(files.iter())
                .filter(|(_, file)| chosen.has(&file.path))
            {
                selected.add(at);
            }
        }
        model.set_selection(&selected, &gtk::Bitset::new_range(0, model.n_items()));
        let (picker, files) = (Rc::downgrade(self), Rc::clone(files));
        model.connect_selection_changed(move |model, from, count| {
            let Some(picker) = picker.upgrade() else {
                return;
            };
            let changed = (from..from + count).zip(&files[from as usize..]);
            let changed = changed.map(|(at, file)| (&*file.path, model.is_selected(at)));
            picker.tiles.chosen.borrow_mut().change(changed);
            // One left out moves the numbers of those after it.
            picker.view.refresh_all();
            picker.tell();
            announce_from_window(
                &picker.told,
                &picker.told.label(),
                gtk::AccessibleAnnouncementPriority::Medium,
            );
        });
        model.upcast()
    }

    /// The same, of which one can be selected.
    fn one_of(
        self: &Rc<Self>,
        by_day: gtk::SortListModel,
        files: &Rc<[Found]>,
    ) -> gtk::SelectionModel {
        let chosen = self.tiles.chosen.borrow();
        let at = files.iter().position(|file| chosen.has(&file.path));
        let at = at.and_then(|at| u32::try_from(at).ok());
        let model = gtk::SingleSelection::builder()
            .model(&by_day)
            .autoselect(false)
            .can_unselect(true)
            .selected(at.unwrap_or(gtk::INVALID_LIST_POSITION))
            .build();
        let (picker, files) = (Rc::downgrade(self), Rc::clone(files));
        model.connect_selected_notify(move |model| {
            if let Some(picker) = picker.upgrade() {
                let file = files.get(model.selected() as usize);
                let mut chosen = Chosen::default();
                chosen.change(file.map(|file| (&*file.path, true)).into_iter());
                picker.tiles.chosen.replace(chosen);
                picker.view.refresh_all();
                picker.tell();
            }
        });
        model.upcast()
    }

    /// Say how many files are chosen.
    fn tell(&self) {
        let count = self.tiles.chosen.borrow().len();
        self.add.set_sensitive(count > 0);
        if self.wanted == Wanted::OnTop {
            self.told
                .set_label(&i18n("Click the photo or video you want."));
            self.add.set_label(&i18n("Put on Top"));
            return;
        }
        if count == 0 {
            self.told
                .set_label(&i18n("Click the photos and videos you want."));
            self.add.set_label(&i18n("Add"));
            return;
        }
        let told = ni18n(
            "{count} chosen. Click it again to leave it out.",
            "{count} chosen. Click one again to leave it out.",
            count as u64,
        );
        let count = count.to_string();
        self.told.set_label(&told.replace("{count}", &count));
        self.add
            .set_label(&i18n("Add {count}").replace("{count}", &count));
    }
}

impl Place {
    fn new(name: String, icon: &str, folder: Option<PathBuf>) -> Self {
        let label = gtk::Label::builder()
            .label(&name)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(pango::EllipsizeMode::Middle)
            .build();
        let count = gtk::Stack::builder().hhomogeneous(false).build();
        count.add_child(&adw::Spinner::new());
        let content = gtk::Box::builder().spacing(12).build();
        content.append(&gtk::Image::from_icon_name(icon));
        content.append(&label);
        content.append(&count);
        let row = gtk::ListBoxRow::builder().child(&content).build();
        row.update_property(&[gtk::accessible::Property::Label(&name)]);
        Self {
            row,
            name,
            folder,
            is_own: false,
            count,
            files: RefCell::default(),
        }
    }

    /// The place at `folder`.
    fn of(folder: PathBuf) -> Self {
        Self::new(name_of(&folder), "folder-symbolic", Some(folder))
    }

    /// Whether it was looked through.
    fn is_known(&self) -> bool {
        self.files.borrow().is_some()
    }

    fn has_files(&self) -> bool {
        let files = self.files.borrow();
        files.as_ref().is_some_and(|files| !files.is_empty())
    }

    fn holds(&self, folder: &Path) -> bool {
        self.folder
            .as_ref()
            .is_some_and(|own| folder.starts_with(own))
    }

    fn fill(&self, files: Vec<Found>) {
        let count = gtk::Label::builder()
            .label(files.len().to_string())
            .css_classes(["caption", "numeric", "dimmed"])
            .build();
        self.count.add_child(&count);
        self.count.set_visible_child(&count);
        self.files.replace(Some(files.into()));
    }
}

/// The account's folders, of which some may not exist.
fn own_places() -> impl Iterator<Item = Place> {
    let own = [
        (UserDir::Downloads, "folder-download-symbolic"),
        (UserDir::Pictures, "folder-pictures-symbolic"),
        (UserDir::Videos, "folder-videos-symbolic"),
    ];
    own.into_iter().filter_map(|(which, icon)| {
        // An account without such a folder names its home for it.
        let folder = user_dir(which).filter(|folder| home_dir().as_ref() != Some(folder))?;
        Some(Place {
            is_own: true,
            ..Place::new(name_of(&folder), icon, Some(folder))
        })
    })
}

struct Drive {
    folder: PathBuf,
    /// It may be the card of a camera.
    is_camera: bool,
}

impl Drive {
    fn place(self) -> Place {
        let name = name_of(&self.folder);
        if self.is_camera {
            let name = i18n("Camera ({drive})").replace("{drive}", &name);
            Place::new(name, "camera-photo-symbolic", Some(self.folder))
        } else {
            Place::new(name, "drive-removable-media-symbolic", Some(self.folder))
        }
    }
}

/// The drives that are connected, once each of them answered.
fn mounted() -> Vec<Drive> {
    let drives = mounted_drives().into_iter().map(|folder| Drive {
        is_camera: folder.join("DCIM").is_dir(),
        folder,
    });
    drives.collect()
}

fn name_of(folder: &Path) -> String {
    let name = folder.file_name().unwrap_or(folder.as_os_str());
    name.to_string_lossy().into_owned()
}

/// What is shown of a place.
fn pages(view: &ItemView, other: &gtk::Button) -> gtk::Stack {
    let files = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(view)
        .build();
    let looking = adw::StatusPage::builder()
        .paintable(&adw::SpinnerPaintable::new(None::<&gtk::Widget>))
        .title(i18n("Looking for Photos and Videos…"))
        .build();
    let none = adw::StatusPage::builder()
        .icon_name("folder-symbolic")
        .title(i18n("No Photos or Videos Here"))
        .description(i18n("Choose another folder."))
        .child(other)
        .build();
    let pages = gtk::Stack::builder()
        .hexpand(true)
        .css_classes(["view"])
        .build();
    pages.add_named(&looking, Some(LOOKING));
    pages.add_named(&none, Some(NONE));
    pages.add_named(&files, Some(FILES));
    pages
}

fn other_folder() -> gtk::Button {
    let button = labeled_icon_button(
        "folder-open-symbolic",
        &i18n("Other Folder…"),
        &i18n("Look for photos and videos in another folder"),
        &[],
    );
    button.set_halign(gtk::Align::Center);
    button
}

fn sidebar(places: &gtk::ListBox, other: &gtk::Button) -> gtk::ScrolledWindow {
    other.set_margin_start(12);
    other.set_margin_end(12);
    other.set_margin_bottom(12);
    other.set_halign(gtk::Align::Start);
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .build();
    column.append(places);
    column.append(other);
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&column)
        .build()
}

/// Put the places over the files where `dialog` is narrow.
fn fold(dialog: &Dialog, split: &adw::OverlaySplitView, shows_places: &gtk::ToggleButton) {
    let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        LEAST_BESIDE,
        adw::LengthUnit::Sp,
    ));
    narrow.add_setter(split, "collapsed", Some(&true.to_value()));
    narrow.add_setter(shows_places, "visible", Some(&true.to_value()));
    // Libadwaita asks for the least size of what has a breakpoint.
    dialog.dialog().set_size_request(320, 240);
    big_gtk_kit::breakpoint::add(dialog.dialog(), narrow);
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn window() -> adw::ApplicationWindow {
        gtk::init().expect("GTK");
        adw::init().expect("libadwaita");
        let window = adw::ApplicationWindow::builder()
            .default_width(1000)
            .default_height(700)
            .build();
        window.present();
        window
    }

    fn wait(what: &str, is_done: &dyn Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !is_done() {
            assert!(Instant::now() < end, "no {what}");
            while glib::MainContext::default().iteration(false) {}
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    #[ignore = "requires an isolated GTK session whose home has no folders"]
    fn account_without_folders_is_told_so() {
        let window = window();
        let (input, _asked) = relm4::channel();
        let picker = open(&window, None, Wanted::PhotosAndVideos, &input, Vec::new);
        wait("word that there is nothing", &|| {
            picker.pages.visible_child_name().as_deref() == Some(NONE)
        });
        wait("focus on the way out", &|| {
            let focus = gtk::prelude::GtkWindowExt::focus(&window);
            focus.is_some_and(|focus| focus == picker.other_here)
        });
        window.destroy();
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn window_opens_beside_sleeping_drive() {
        let window = window();
        let card = tempfile::tempdir().unwrap();
        std::fs::write(card.path().join("IMG_20241224_101010.png"), "").unwrap();
        let folder = card.path().to_owned();
        let (wake, sleeps) = std::sync::mpsc::channel::<()>();
        let (input, _asked) = relm4::channel();
        let picker = open(&window, None, Wanted::PhotosAndVideos, &input, move || {
            sleeps.recv().expect("the window goes on");
            vec![Drive {
                folder,
                is_camera: true,
            }]
        });
        let page = || picker.pages.visible_child_name().unwrap_or_default();
        while glib::MainContext::default().iteration(false) {}
        assert_eq!(page(), LOOKING);

        wake.send(()).unwrap();
        wait("files of the card", &|| page() == FILES);
        assert!(picker.places.borrow()[0].name.starts_with("Camera ("));
        window.destroy();
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn files_are_chosen_across_folders() {
        let window = window();
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| dir.path().join(name);
        for folder in ["trip", "home"] {
            std::fs::create_dir(file(folder)).unwrap();
        }
        let names = [
            "trip/IMG_20241224_101010.png",
            "trip/IMG_20241223_101010.png",
            "home/IMG_20241222_101010.png",
        ];
        for name in names {
            std::fs::write(file(name), "").unwrap();
        }
        let (input, asked) = relm4::channel();
        let picker = open(
            &window,
            Some(&file("trip")),
            Wanted::PhotosAndVideos,
            &input,
            Vec::new,
        );
        let model = || picker.view.model().expect("files");
        let shows = |count: u32| {
            let model = picker.view.model();
            model.is_some_and(|model| model.n_items() == count)
        };

        // A dialog focuses the first row before the files are found.
        picker.list.child_focus(gtk::DirectionType::TabForward);
        assert!(picker.list.selected_row().is_none());

        // The folder of the video is shown, its newest file first.
        wait("files of the video's folder", &|| shows(2));
        model().select_item(1, false);
        picker.go_to(file("home"));
        wait("files of the other folder", &|| shows(1));
        model().select_item(0, false);
        assert_eq!(picker.add.label().as_deref(), Some("Add 2"));
        picker.go_to(file("trip"));
        assert!(!model().is_selected(0) && model().is_selected(1));
        model().select_item(0, false);
        model().unselect_item(1);
        model().select_item(1, false);

        picker.add.emit_clicked();
        let Some(Input::AddInOrder(paths)) = asked.recv_sync() else {
            panic!("no files");
        };
        assert_eq!(paths, [names[2], names[0], names[1]].map(file));
        let picker = {
            let kept = Rc::downgrade(&picker);
            drop(picker);
            kept
        };
        wait("end of the dialog", &|| picker.upgrade().is_none());
        window.destroy();
    }
}
