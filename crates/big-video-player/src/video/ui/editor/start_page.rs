//! What the editor shows before there is a video in it: the edits of other days
//! to go on with, and the button that begins another.

use std::cell::Cell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use adw::prelude::*;
use big_converter_ui::Shot;
use big_gtk_kit::tooltip::icon_menu_button;
use big_media_app::files::file_name;
use big_relm4_components::layout::hamburger_menu::{
    BigContextMenu, BigContextMenuContent, BigMenuModelPopoverLabels, attach_context_menu,
    popover_menu,
};
use big_relm4_components::layout::window_handle::header_bar;
use big_video_converter::{KeptEdit, making_way};
use gtk::{gio, glib};

use super::Input;
use super::days::{date_in_words, days_since};
use super::files::add_dropped;
use crate::video::ui::video_shell::cutting::clock::length_text;
use big_media_data::i18n::i18n;

/// The picture of an edit, in pixels.
const PICTURE: (i32, i32) = (256, 144);
/// How many edits are beside each other, and show before a person asks for all.
const ACROSS: i32 = 3;
const FIRST: usize = 6;
/// Between two of them.
const GAP: i32 = 16;

pub(super) struct StartPage {
    pub(super) root: adw::ToolbarView,
    /// To the converter's list, where that is on screen.
    pub(super) back: gtk::Button,
    pages: gtk::Stack,
    row: adw::WrapBox,
    /// The edits by their names, in that row.
    cards: Vec<(u64, gtk::Button)>,
    all: gtk::Button,
    /// What starting another does to them.
    pub(super) note: gtk::Label,
    menu: BigContextMenu,
    input: relm4::Sender<Input>,
}

impl StartPage {
    pub(super) fn new(input: &relm4::Sender<Input>) -> Self {
        let first = adw::StatusPage::builder()
            .icon_name("video-x-generic-symbolic")
            .title(i18n("Make a Video of Your Photos and Recordings"))
            .description(i18n("Your original files do not change."))
            .child(&add_button())
            .build();

        let row = adw::WrapBox::builder()
            .child_spacing(GAP)
            .line_spacing(GAP)
            .align(0.5)
            .build();
        let across = ACROSS * (PICTURE.0 + GAP) - GAP;
        let narrow = adw::Clamp::builder()
            .maximum_size(across)
            .tightening_threshold(across)
            .unit(adw::LengthUnit::Px)
            .child(&row)
            .build();
        let all = gtk::Button::builder()
            .label(i18n("Show All"))
            .halign(gtk::Align::Center)
            .build();
        all.connect_clicked({
            let row = row.downgrade();
            move |all| {
                let cards = row.upgrade().into_iter();
                for card in cards.flat_map(|row| big_gtk_kit::widget_tree::children(&row)) {
                    card.set_visible(true);
                }
                all.set_visible(false);
            }
        });
        let title = |text: String| {
            gtk::Label::builder()
                .label(text)
                .css_classes(["title-2"])
                .accessible_role(gtk::AccessibleRole::Heading)
                .build()
        };
        let note = gtk::Label::builder()
            .css_classes(["dimmed"])
            .wrap(true)
            .justify(gtk::Justification::Center)
            .build();
        let column = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(16)
            .margin_start(24)
            .margin_end(24)
            .margin_top(24)
            .margin_bottom(24)
            .valign(gtk::Align::Center)
            .build();
        let another = title(i18n("Start Another"));
        another.set_margin_top(16);
        column.append(&title(i18n("Continue")));
        column.append(&narrow);
        column.append(&all);
        column.append(&another);
        column.append(&add_button());
        column.append(&note);
        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&column)
            .build();

        let reading = adw::StatusPage::builder()
            .paintable(&adw::SpinnerPaintable::new(None::<&gtk::Widget>))
            .title(i18n("Reading the files added…"))
            .build();
        let pages = gtk::Stack::builder().vexpand(true).build();
        pages.add_named(&first, Some("first"));
        pages.add_named(&scrolled, Some("kept"));
        pages.add_named(&reading, Some("reading"));

        let layer = gtk::Overlay::builder().child(&pages).build();
        add_dropped(&layer, &layer, input);
        let root = adw::ToolbarView::builder()
            .content(&layer)
            .visible(false)
            .build();
        let back = gtk::Button::builder()
            .label(i18n("Back to the List"))
            .action_name("window.close")
            .visible(false)
            .build();
        let bar = header();
        bar.pack_start(&back);
        root.add_top_bar(&bar);
        let leave = gtk::CallbackAction::new({
            let back = back.downgrade();
            move |_, _| {
                let Some(back) = back.upgrade().filter(WidgetExt::get_visible) else {
                    return glib::Propagation::Proceed;
                };
                back.emit_clicked();
                glib::Propagation::Stop
            }
        });
        let keys = gtk::ShortcutController::new();
        keys.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("Escape"),
            Some(leave),
        ));
        root.add_controller(keys);
        Self {
            back,
            menu: BigContextMenu::new(&layer),
            root,
            pages,
            row,
            cards: Vec::new(),
            all,
            note,
            input: input.clone(),
        }
    }

    /// Wait for the files that were added.
    pub(super) fn wait(&self) {
        self.pages.set_visible_child_name("reading");
    }

    /// Offer `kept` to go on with.
    pub(super) fn show(&mut self, kept: &[KeptEdit]) {
        self.row.remove_all();
        self.cards.clear();
        for (at, edit) in kept.iter().enumerate() {
            let card = self.card(edit);
            card.set_visible(at < FIRST);
            self.row.append(&card);
            self.cards.push((edit.id, card));
        }
        self.all.set_visible(kept.len() > FIRST);
        self.tell_making_way(making_way(kept));
        let page = if kept.is_empty() { "first" } else { "kept" };
        self.pages.set_visible_child_name(page);
        self.pages.child_focus(gtk::DirectionType::TabForward);
    }

    /// Take the edit `id` out. The one after it comes into its place.
    pub(super) fn remove(&mut self, id: u64) {
        let Some(at) = self.cards.iter().position(|(card, _)| *card == id) else {
            return;
        };
        let (_, gone) = self.cards.remove(at);
        let mut hidden = self.cards.iter().filter(|(_, card)| !card.get_visible());
        if let Some((_, next)) = hidden.next() {
            next.set_visible(true);
        }
        self.all.set_visible(hidden.next().is_some());
        match self.cards.get(at).or(self.cards.last()) {
            Some((_, next)) => _ = next.grab_focus(),
            None => self.show(&[]),
        }
        self.row.remove(&gone);
        self.tell_making_way(None);
    }

    /// Say that another one takes the place of `oldest`, or that all stay.
    fn tell_making_way(&self, oldest: Option<&KeptEdit>) {
        let told = match oldest {
            Some(oldest) => i18n(
                "There is no room for more edits: starting another deletes the oldest, “{name}”. Your original files do not change.",
            )
            .replace("{name}", &oldest.title()),
            None => i18n("Starting another keeps these. Your original files do not change."),
        };
        self.note.set_label(&told);
    }

    fn card(&self, edit: &KeptEdit) -> gtk::Button {
        let shot = Shot::default();
        shot.set_size_request(PICTURE.0, PICTURE.1);
        let without = gtk::Image::builder()
            .icon_name("video-x-generic-symbolic")
            .pixel_size(32)
            .css_classes(["dimmed"])
            .visible(false)
            .build();
        let picture = gtk::Overlay::builder().child(&shot).build();
        picture.add_overlay(&without);
        let title = edit.title();
        let told = told(edit);
        // The card is as wide as its picture.
        let name = gtk::Label::builder()
            .label(&title)
            .xalign(0.0)
            .max_width_chars(1)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .css_classes(["heading"])
            .build();
        let about = gtk::Label::builder()
            .label(&told)
            .xalign(0.0)
            .max_width_chars(1)
            .wrap(true)
            .css_classes(["caption", "dimmed"])
            .build();
        let words = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .css_classes(["kept-words"])
            .build();
        words.append(&name);
        words.append(&about);
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .build();
        content.append(&picture);
        content.append(&words);
        let card = gtk::Button::builder()
            .child(&content)
            .css_classes(["card", "kept-edit"])
            .overflow(gtk::Overflow::Hidden)
            .build();
        big_gtk_kit::tooltip::name_control(&card, &format!("{title}\n{told}"));
        card.connect_clicked({
            let (input, id) = (self.input.clone(), edit.id);
            move |_| _ = input.send(Input::GoOn(id))
        });
        let (id, called) = (edit.id, title);
        attach_context_menu(&card, &self.menu, move |_, _, _| {
            let item = gio::MenuItem::new(Some(&i18n("Delete This Edit…")), None);
            item.set_action_and_target_value(Some("win.forget"), Some(&id.to_variant()));
            let menu = gio::Menu::new();
            menu.append_item(&item);
            let labels = BigMenuModelPopoverLabels::new(called.clone());
            Some(BigContextMenuContent::new(menu, labels))
        });

        // Those behind Show All are not read before they are seen.
        let edit = Cell::new(Some(edit.clone()));
        let looks = Looks {
            card: card.downgrade(),
            shot: shot.downgrade(),
            without: without.downgrade(),
            about: about.downgrade(),
        };
        shot.connect_map(move |_| {
            if let Some(edit) = edit.take() {
                glib::spawn_future_local(looks.clone().tell(edit));
            }
        });
        card
    }
}

/// What a card shows once the files of its edit were looked at.
#[derive(Clone)]
struct Looks {
    card: glib::WeakRef<gtk::Button>,
    shot: glib::WeakRef<Shot>,
    without: glib::WeakRef<gtk::Image>,
    about: glib::WeakRef<gtk::Label>,
}

impl Looks {
    /// Show the picture of `edit`, or say which file it lacks.
    async fn tell(self, edit: KeptEdit) {
        let files: Vec<PathBuf> = edit.files().map(Path::to_owned).collect();
        let missing = gio::spawn_blocking(move || missing(&files)).await;
        let (Some(card), Some(about)) = (self.card.upgrade(), self.about.upgrade()) else {
            return;
        };
        if let Ok([name, ..]) = missing.as_deref() {
            let told = i18n("{name} is missing").replace("{name}", name);
            about.set_label(&told);
            let name = format!("{}\n{told}", edit.title());
            big_gtk_kit::tooltip::name_control(&card, &name);
        }
        let picture = edit.picture().await;
        if let (Some(shot), Some(without)) = (self.shot.upgrade(), self.without.upgrade()) {
            without.set_visible(picture.is_none());
            shot.set_picture(picture.as_ref(), edit.is_covering());
        }
    }
}

/// The names of `files` that are not where they were.
pub(super) fn missing(files: &[PathBuf]) -> Vec<String> {
    let mut told = HashSet::new();
    files
        .iter()
        .filter(|file| !file.exists() && told.insert(file.as_path()))
        .map(|file| file_name(file))
        .collect()
}

fn header() -> adw::HeaderBar {
    let items = gio::Menu::new();
    items.append(
        Some(&i18n("Keyboard Shortcuts")),
        Some("win.show-shortcuts"),
    );
    let menu = icon_menu_button("open-menu-symbolic", &i18n("Main menu"), &[]);
    menu.set_primary(true);
    menu.set_popover(Some(&popover_menu(Some(items.upcast_ref()))));
    let bar = header_bar(
        adw::HeaderBar::builder()
            .decoration_layout(":minimize,maximize,close")
            .title_widget(&adw::WindowTitle::new(&i18n("Edit Video"), "")),
    );
    bar.pack_end(&menu);
    bar
}

fn add_button() -> gtk::Button {
    gtk::Button::builder()
        .label(i18n("Add Photos and Videos"))
        .action_name("win.add")
        .halign(gtk::Align::Center)
        .css_classes(["suggested-action", "pill"])
        .build()
}

/// When `edit` was changed, and how long the video is.
fn told(edit: &KeptEdit) -> String {
    let at = glib::DateTime::from_unix_local(edit.changed).ok();
    let days = at.as_ref().and_then(days_since);
    let told = match days {
        Some(0) => i18n("Changed today, {length}"),
        Some(1) => i18n("Changed yesterday, {length}"),
        _ => i18n("Changed on {date}, {length}"),
    };
    let date = at.as_ref().map_or_default(date_in_words);
    told.replace("{date}", &date)
        .replace("{length}", &length_text(edit.seconds.unwrap_or(0.0)))
}
