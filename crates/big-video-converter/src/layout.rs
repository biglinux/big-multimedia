//! The widgets of the window, and what each one asks for.

use std::rc::Rc;

use adw::prelude::*;
use big_converter_ui::{WorkBand, show_shortcuts, take_drops};
use big_media_data::i18n::i18n;
use big_media_runtime::app::about_dialog;
use big_relm4_components::feedback::announce::announce_from_window;
use big_relm4_components::input::switch::named_switch;
use big_relm4_components::layout::hamburger_menu::popover_menu;
use big_relm4_components::layout::window_handle::header_bar;
use gtk::{gio, glib, pango};

use crate::app::{ABOUT, KEYS};
use crate::choices::Choices;
use crate::queue::Queue;
use crate::queue_view::{Line, Shared, actions, queue_list};
use crate::sidebar::Sidebar;
use crate::welcome;
use crate::window::{EntryAct, Input, opened};

/// The action that says where the new files go: the folder as text, or nothing
/// for that of each original.
pub const SAVE_TO: &str = "save-to";

/// The action, on or off, that shuts the computer down after a conversion.
pub const SHUT_DOWN: &str = "shut-down-when-finished";

/// The widgets that change.
pub struct Parts {
    pub sidebar: Sidebar,
    /// Adds and converts; not there without a video.
    pub acting: gtk::Box,
    pub convert: gtk::Button,
    pub band: WorkBand,
    pub notices: adw::Bin,
    pub pages: gtk::Stack,
    pub foot: Foot,
}

/// Under the queue: what it comes to, where the files go, and whether the
/// originals stay.
pub struct Foot {
    pub widget: gtk::Box,
    /// All of the queue in a line.
    pub sum: gtk::Label,
    /// What is left out of it.
    pub rest: gtk::Label,
    /// The room they lack, in the place of both.
    pub lacking: Line,
    /// Removes the originals of what was converted.
    pub spare: gtk::Button,
    /// What waits while videos are converted.
    pub options: adw::WrapBox,
    pub place: gtk::MenuButton,
    pub places: gio::Menu,
    pub removes_originals: gtk::Switch,
    /// How safe that is, while it is on.
    pub removal: gtk::Label,
}

/// The actions of the window, for its buttons, menus and keys.
pub fn add_actions(root: &adw::ApplicationWindow, choices: &Choices, input: &relm4::Sender<Input>) {
    let simple = |name: &str, act: fn() -> Input| {
        let input = input.clone();
        gio::ActionEntry::builder(name)
            .activate(move |_: &adw::ApplicationWindow, _, _| {
                let _ = input.send(act());
            })
            .build()
    };
    let on_entry = |name: &str, act: EntryAct| {
        let input = input.clone();
        gio::ActionEntry::builder(name)
            .parameter_type(Some(glib::VariantTy::UINT64))
            .activate(move |_: &adw::ApplicationWindow, _, id| {
                if let Some(id) = id.and_then(glib::Variant::get) {
                    let _ = input.send(Input::Entry(act, id));
                }
            })
            .build()
    };
    let switch = |name: &str, is_on: bool, act: fn(bool) -> Input| {
        let input = input.clone();
        gio::ActionEntry::builder(name)
            .state(is_on.to_variant())
            .change_state(move |_: &adw::ApplicationWindow, action, state| {
                if let Some(state) = state {
                    action.set_state(state);
                    let _ = input.send(act(state.get().unwrap_or(false)));
                }
            })
            .build()
    };
    let save_to = gio::ActionEntry::builder(SAVE_TO)
        .parameter_type(Some(glib::VariantTy::STRING))
        .state("".to_variant())
        .change_state({
            let input = input.clone();
            move |_: &adw::ApplicationWindow, _, state| {
                if let Some(folder) = state.and_then(glib::Variant::get::<String>) {
                    let folder = (!folder.is_empty()).then_some(folder);
                    let _ = input.send(Input::Folder(folder));
                }
            }
        })
        .build();
    let about = gio::ActionEntry::builder("about")
        .activate(|root: &adw::ApplicationWindow, _, _| {
            about_dialog(&ABOUT).present(Some(root));
        })
        .build();
    let shortcuts = gio::ActionEntry::builder("show-shortcuts")
        .activate(|root: &adw::ApplicationWindow, _, _| show_shortcuts(root, &KEYS, &[]))
        .build();
    let welcome = gio::ActionEntry::builder("show-welcome")
        .activate(|root: &adw::ApplicationWindow, _, _| welcome::show(root))
        .build();
    root.add_action_entries([
        about,
        shortcuts,
        welcome,
        simple("add-files", || Input::ChooseVideos),
        simple("add-folder", || Input::ChooseSourceFolder),
        simple("make-video", || Input::Start),
        simple("choose-folder", || Input::ChooseFolder),
        simple("convert", || Input::Convert),
        simple("cancel-conversion", || Input::Cancel),
        simple("clear-queue", || Input::Clear),
        simple("remove-originals", || Input::AskForOriginals),
        simple("reset-settings", || Input::AskToReset),
        simple("quit", || Input::Quit),
        on_entry(actions::REMOVE, EntryAct::Remove),
        on_entry(actions::PLAY, EntryAct::Play),
        on_entry(actions::SPLIT, EntryAct::Split),
        on_entry(actions::CONVERT_ANYWAY, EntryAct::ConvertAnyway),
        on_entry(actions::SAVE_ELSEWHERE, EntryAct::SaveElsewhere),
        on_entry(actions::EDIT, EntryAct::Edit),
        on_entry(actions::SHOW_OPTIONS, EntryAct::ShowOptions),
        on_entry(actions::SHOW_DETAILS, EntryAct::ShowDetails),
        on_entry(actions::DESCRIBE, EntryAct::Describe),
        on_entry(actions::SHOW_SOURCE, EntryAct::ShowSource),
        on_entry(actions::DELETE, EntryAct::Delete),
        switch("skip-trash", choices.skips_trash, Input::SkipsTrash),
        switch(SHUT_DOWN, false, Input::ShutsDown),
        save_to,
    ]);
}

/// Fill `root` with a view of `queue`.
pub fn build(
    root: &adw::ApplicationWindow,
    queue: &Queue,
    shared: &Rc<Shared>,
    input: &relm4::Sender<Input>,
) -> Parts {
    // The cards and what is dragged in show over the whole window.
    let layer = gtk::Overlay::new();
    let emit = input.clone();
    let sidebar = Sidebar::new(&layer, move |event| {
        let _ = emit.send(Input::Sidebar(event));
    });
    let split = adw::OverlaySplitView::builder()
        .min_sidebar_width(280.0)
        .max_sidebar_width(400.0)
        .sidebar_width_fraction(0.34)
        .build();
    let options = adw::ToolbarView::builder()
        .content(sidebar.widget())
        .build();
    options.add_top_bar(&header_bar(
        adw::HeaderBar::builder()
            .decoration_layout("")
            .title_widget(&adw::WindowTitle::new(ABOUT.app_name, "")),
    ));
    split.set_sidebar(Some(&options));

    let header = queue_header(&split);
    let content = adw::ToolbarView::builder().width_request(320).build();
    // The menus of the rows open on what does not scroll.
    let scrolled = gtk::ScrolledWindow::builder()
        .child(&queue_list(queue, shared, &content))
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    let pages = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .build();
    pages.add_named(&empty_page(), Some("empty"));
    pages.add_named(&scrolled, Some("videos"));
    let band = WorkBand::new("win.cancel-conversion");
    let notices = adw::Bin::builder()
        .margin_start(12)
        .margin_end(12)
        .margin_top(6)
        .margin_bottom(6)
        .visible(false)
        .build();
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .build();
    column.append(band.widget());
    column.append(&notices);
    column.append(&pages);
    let foot = foot(input);
    content.set_content(Some(&column));
    content.add_top_bar(&header.bar);
    content.add_bottom_bar(&foot.widget);
    split.set_content(Some(&content));

    layer.set_child(Some(&split));
    take_drops(
        root,
        &layer,
        {
            let shared = Rc::clone(shared);
            move || shared.ordering.is_open.get()
        },
        {
            let input = input.clone();
            move |files| _ = input.send(opened(&files))
        },
    );
    root.set_content(Some(&layer));
    add_breakpoints(root, &split, &header);
    Parts {
        sidebar,
        acting: header.acting,
        convert: header.convert,
        band,
        notices,
        pages,
        foot,
    }
}

impl Parts {
    /// Say `title` over the queue in `notice`, or nothing there.
    pub fn say(&self, notice: Option<(&gtk::Box, &str)>) {
        self.notices.set_child(notice.map(|(widget, _)| widget));
        self.notices.set_visible(notice.is_some());
        if let Some((widget, title)) = notice {
            let priority = gtk::AccessibleAnnouncementPriority::Medium;
            announce_from_window(widget, title, priority);
        }
    }
}

fn empty_page() -> adw::StatusPage {
    let (add, _) = add_button();
    add.set_css_classes(&["suggested-action", "pill"]);
    let make = gtk::Button::builder()
        .label(make_video())
        .action_name("win.make-video")
        .css_classes(["pill"])
        .build();
    let buttons = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .halign(gtk::Align::Center)
        .build();
    buttons.append(&add);
    buttons.append(&make);
    adw::StatusPage::builder()
        .icon_name("video-x-generic-symbolic")
        .title(i18n("Add Videos"))
        .description(i18n(
            "Drag them here or choose the files. Whole folders work too.",
        ))
        .child(&buttons)
        .build()
}

fn make_video() -> String {
    i18n("Make a Video of Photos and Recordings")
}

fn add_button() -> (gtk::Button, adw::ButtonContent) {
    let name = i18n("Add Videos");
    let face = adw::ButtonContent::builder()
        .icon_name("list-add-symbolic")
        .label(&name)
        .build();
    let add = gtk::Button::builder()
        .child(&face)
        .action_name("win.add-files")
        .build();
    // Its label leaves in a narrow window.
    add.update_property(&[gtk::accessible::Property::Label(&name)]);
    (add, face)
}

/// The bar over the queue and what changes in it.
struct Header {
    bar: adw::HeaderBar,
    options: gtk::ToggleButton,
    acting: gtk::Box,
    add_face: adw::ButtonContent,
    convert: gtk::Button,
}

fn queue_header(split: &adw::OverlaySplitView) -> Header {
    let options = big_gtk_kit::tooltip::icon_toggle_button(
        "sidebar-show-symbolic",
        &i18n("Show settings"),
        true,
        &[],
    );
    options.set_visible(false);
    split
        .bind_property("show-sidebar", &options, "active")
        .bidirectional()
        .sync_create()
        .build();

    let (add, add_face) = add_button();
    let convert = gtk::Button::builder()
        .action_name("win.convert")
        .css_classes(["suggested-action"])
        .build();
    let acting = gtk::Box::builder().spacing(8).build();
    acting.append(&add);
    acting.append(&convert);

    let menu =
        big_gtk_kit::tooltip::icon_menu_button("open-menu-symbolic", &i18n("Main menu"), &[]);
    menu.set_primary(true);
    menu.set_popover(Some(&popover_menu(Some(main_menu().upcast_ref()))));
    let bar = header_bar(
        adw::HeaderBar::builder()
            .decoration_layout(":minimize,maximize,close")
            .title_widget(&acting),
    );
    bar.pack_start(&options);
    bar.pack_end(&menu);
    Header {
        bar,
        options,
        acting,
        add_face,
        convert,
    }
}

fn main_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    for (key, items) in [
        (
            "converter-queue",
            vec![
                (i18n("Add a Folder…"), "win.add-folder"),
                (make_video(), "win.make-video"),
                (i18n("Remove All from the List"), "win.clear-queue"),
            ],
        ),
        (
            "converter-options",
            vec![
                (
                    i18n("Shut Down When Finished"),
                    "win.shut-down-when-finished",
                ),
                (i18n("Delete Without Using the Trash"), "win.skip-trash"),
            ],
        ),
        (
            "converter-about",
            vec![
                (i18n("Reset All Settings…"), "win.reset-settings"),
                (i18n("Welcome Screen"), "win.show-welcome"),
                (i18n("Keyboard Shortcuts"), "win.show-shortcuts"),
                (i18n("About"), "win.about"),
            ],
        ),
    ] {
        big_gtk_kit::menu::append_shared_section(&menu, None, key, || {
            let section = gio::Menu::new();
            for (label, action) in items {
                section.append(Some(&label), Some(action));
            }
            section
        });
    }
    menu
}

fn foot(input: &relm4::Sender<Input>) -> Foot {
    let sum = foot_label(&["numeric"]);
    let rest = foot_label(&["dimmed", "numeric"]);
    let told = adw::WrapBox::builder()
        .child_spacing(12)
        .line_spacing(4)
        .build();
    told.append(&sum);
    told.append(&rest);
    let lacking = Line::new();
    lacking.widget.set_visible(false);
    told.append(&lacking.widget);
    let spare = gtk::Button::builder()
        .action_name("win.remove-originals")
        .halign(gtk::Align::End)
        .hexpand(true)
        .visible(false)
        .build();
    told.append(&spare);

    let places = gio::Menu::new();
    let place = place_button(&places, input);
    let name = i18n("Delete Original Files");
    let removes_originals = named_switch(false, &name);
    removes_originals.set_valign(gtk::Align::Center);
    removes_originals.connect_active_notify({
        let input = input.clone();
        move |switch| _ = input.send(Input::RemovesOriginals(switch.is_active()))
    });
    let removal = foot_label(&["caption", "dimmed"]);
    let words = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .valign(gtk::Align::Center)
        .build();
    let label = foot_label(&[]);
    label.set_label(&name);
    words.append(&label);
    words.append(&removal);
    let removing = gtk::Box::builder().spacing(12).build();
    removing.append(&words);
    removing.append(&removes_originals);
    let options = adw::WrapBox::builder()
        .child_spacing(12)
        .line_spacing(8)
        .justify(adw::JustifyMode::Spread)
        .justify_last_line(true)
        .build();
    options.append(&place);
    options.append(&removing);

    let widget = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .css_classes(["queue-foot"])
        .build();
    widget.append(&told);
    widget.append(&options);
    Foot {
        widget,
        sum,
        rest,
        lacking,
        spare,
        options,
        place,
        places,
        removes_originals,
        removal,
    }
}

/// Says where the new files go and offers `places`, listed again as it opens.
pub fn place_button(places: &gio::Menu, input: &relm4::Sender<Input>) -> gtk::MenuButton {
    let place = gtk::MenuButton::builder()
        .always_show_arrow(true)
        .can_shrink(true)
        .popover(&popover_menu(Some(places.upcast_ref())))
        .build();
    place.connect_active_notify({
        let input = input.clone();
        move |place| {
            if place.is_active() {
                let _ = input.send(Input::ListPlaces);
            }
        }
    });
    place
}

fn foot_label(classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .css_classes(classes)
        .build()
}

/// Narrow windows fold the sidebar over the queue, then name Add Videos by its
/// icon. One applies at a time, so each repeats the wider one's changes.
fn add_breakpoints(root: &adw::ApplicationWindow, split: &adw::OverlaySplitView, header: &Header) {
    for (width, is_least) in [(860.0, false), (560.0, true)] {
        let breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            width,
            adw::LengthUnit::Sp,
        ));
        breakpoint.add_setter(split, "collapsed", Some(&true.to_value()));
        breakpoint.add_setter(&header.options, "visible", Some(&true.to_value()));
        if is_least {
            breakpoint.add_setter(&header.add_face, "label", Some(&"".to_value()));
        }
        big_gtk_kit::breakpoint::add(root, breakpoint);
    }
}
