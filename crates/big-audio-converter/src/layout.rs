//! The widgets of the window, and what each one asks for.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use big_converter_ui::{
    Named, WorkBand, action, action_on_id, add_button, show_shortcuts, switch_action, take_drops,
};
use big_media_data::i18n::{gettext_noop, i18n};
use big_media_runtime::app::about_dialog;
use big_media_widgets::layout::media_window::{MediaNotice, plain_banner};
use big_media_widgets::layout::menu::append_items;
use big_relm4_components::input::dropdown;
use big_relm4_components::input::switch::named_switch;
use big_relm4_components::layout::hamburger_menu::popover_menu;
use big_relm4_components::layout::window_handle::header_bar;
use gtk::{gio, glib, pango};

use crate::app::{ABOUT, KEYS};
use crate::choices::Choices;
use crate::player_bar::{BarEvent, LEAST_WAVEFORM, PlayerPanel};
use crate::queue::Queue;
use crate::queue_view::{Shared, actions, queue_list};
use crate::sidebar::Sidebar;
use crate::window::{EntryAct, Input, opened};

/// The widgets that change.
pub struct Widgets {
    /// What went wrong, until the person closes it.
    pub notice: MediaNotice,
    pub sidebar: Sidebar,
    pub sidebar_button: gtk::ToggleButton,
    pub adjustments: gtk::Label,
    pub summary: gtk::Label,
    pub clear: gtk::Button,
    /// Add Files and Convert, once there are files.
    pub acting: gtk::Box,
    pub convert: gtk::Button,
    pub banner: adw::Banner,
    pub band: WorkBand,
    pub pages: gtk::Stack,
    pub destination: adw::WrapBox,
    pub place: gtk::DropDown,
    pub folder: gtk::Button,
    pub folder_name: gtk::Label,
    pub removes_originals: gtk::Switch,
    pub removal: gtk::Box,
    pub panel: PlayerPanel,
    /// The outputs the sound can go to, listed when the menu opens.
    pub outputs: gio::Menu,
}

/// What keys do in the waveform.
const WAVE_KEYS: [Named; 2] = [
    (
        "<Control>plus <Control>minus",
        gettext_noop("Zoom in the Waveform"),
    ),
    ("<Control>0", gettext_noop("Show the Whole Waveform")),
];

/// The actions of the window, for its buttons, menu and keys.
pub fn add_actions(root: &adw::ApplicationWindow, choices: &Choices, input: &relm4::Sender<Input>) {
    let simple = |name: &str, act: fn() -> Input| action(input, name, act);
    let on_entry =
        |name: &str, act: EntryAct| action_on_id(input, name, move |id| Input::Entry(act, id));
    let switch = |name: &str, is_on, act| switch_action(input, name, is_on, act);
    let output = gio::ActionEntry::builder("audio-output")
        .parameter_type(Some(glib::VariantTy::STRING))
        .state("auto".to_variant())
        .change_state({
            let input = input.clone();
            move |_: &adw::ApplicationWindow, action, state| {
                if let Some(state) = state {
                    action.set_state(state);
                    let _ = input.send(Input::Output(state.get().unwrap_or_default()));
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
        .activate(|root: &adw::ApplicationWindow, _, _| show_shortcuts(root, &KEYS, &WAVE_KEYS))
        .build();
    root.add_action_entries([
        about,
        shortcuts,
        simple("add-files", || Input::ChooseFiles),
        simple("add-source-folder", || Input::ChooseSourceFolder),
        simple("convert", || Input::Convert),
        simple("cancel-conversion", || Input::Cancel),
        simple("clear-queue", || Input::AskToClear),
        simple("reset-settings", || Input::AskToReset),
        simple("quit", || Input::Quit),
        on_entry(actions::REMOVE, EntryAct::Remove),
        on_entry(actions::SHOW_SOURCE, EntryAct::ShowSource),
        on_entry(actions::SHOW_OUTPUT, EntryAct::ShowOutput),
        on_entry(actions::SHOW_DETAILS, EntryAct::ShowDetails),
        on_entry(actions::DESCRIBE, EntryAct::Describe),
        on_entry(actions::DELETE, EntryAct::Delete),
        on_entry(actions::SHOW, EntryAct::Show),
        on_entry(actions::PLAY, EntryAct::Play),
        simple("play-pause", || Input::Bar(BarEvent::PlayPause)),
        simple("edit-segments", || Input::Bar(BarEvent::EditParts)),
        switch("skip-trash", choices.skips_trash, Input::SkipsTrash),
        switch("play-next", choices.plays_next, Input::PlaysNext),
        output,
    ]);
}

/// Fill `root` with a view of `queue`.
pub fn build(
    root: &adw::ApplicationWindow,
    queue: &Queue,
    shared: &Rc<Shared>,
    choices: &Choices,
    input: &relm4::Sender<Input>,
) -> Widgets {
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
    let title = adw::WindowTitle::new("Big Audio Converter", "");
    options.add_top_bar(&header_bar(
        adw::HeaderBar::builder()
            .decoration_layout("")
            .title_widget(&title),
    ));
    split.set_sidebar(Some(&options));

    let outputs = gio::Menu::new();
    let header = queue_header(&split, &outputs, input);
    let banner = plain_banner();
    banner.connect_button_clicked({
        let input = input.clone();
        move |_| {
            let _ = input.send(Input::FollowUp);
        }
    });
    let scrolled = gtk::ScrolledWindow::builder()
        .child(&queue_list(queue, shared))
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    let (add, _) = add_button(&i18n("Add Files"));
    add.set_css_classes(&["suggested-action", "pill"]);
    add.set_halign(gtk::Align::Center);
    let empty = adw::StatusPage::builder()
        .icon_name("big-audio-converter")
        .title(i18n("Add Audio or Video Files"))
        .description(i18n(
            "Drag them here or choose the files. Each audio track of a video becomes its own entry.",
        ))
        .child(&add)
        .build();
    let pages = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .build();
    pages.add_named(&empty, Some("empty"));
    pages.add_named(&scrolled, Some("files"));
    let band = WorkBand::new("win.cancel-conversion");
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .build();
    column.append(band.widget());
    column.append(&pages);
    let place = destination(input);
    let content = adw::ToolbarView::builder()
        .content(&column)
        .width_request(320)
        .build();
    content.add_top_bar(&header.bar);
    let notice = MediaNotice::new();
    content.add_top_bar(notice.widget());
    content.add_top_bar(&banner);
    content.add_bottom_bar(&place.bar);
    split.set_content(Some(&content));
    big_gtk_kit::accessible::relate(
        &header.convert,
        gtk::AccessibleRelation::DescribedBy,
        &[header.summary.upcast_ref()],
    );

    let panel = PlayerPanel::new(choices, {
        let input = input.clone();
        move |event| _ = input.send(Input::Bar(event))
    });
    layer.set_child(Some(&panes(&split, &panel, choices.waveform_height)));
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

    add_breakpoints(root, &split, &header, &panel.layout);
    Widgets {
        notice,
        sidebar,
        sidebar_button: header.sidebar,
        adjustments: header.adjustments,
        summary: header.summary,
        clear: header.clear,
        acting: header.acting,
        convert: header.convert,
        banner,
        band,
        pages,
        destination: place.bar,
        place: place.choice,
        folder: place.folder,
        folder_name: place.folder_name,
        removes_originals: place.removes_originals,
        removal: place.removal,
        panel,
        outputs,
    }
}

/// The queue over the panel, whose waveform is `height` pixels high when it
/// first shows and then as high as the person makes it.
fn panes(queue: &adw::OverlaySplitView, panel: &PlayerPanel, height: i32) -> gtk::Paned {
    let panes = gtk::Paned::builder()
        .orientation(gtk::Orientation::Vertical)
        .start_child(queue)
        .end_child(&panel.widget)
        .shrink_start_child(false)
        .shrink_end_child(false)
        .resize_end_child(false)
        .build();
    // Known once the panel has its place: the farthest the handle goes leaves
    // the waveform at its least height.
    let first = Cell::new(true);
    let widget = panel.widget.downgrade();
    panes.connect_max_position_notify(move |panes| {
        let is_shown = widget.upgrade().is_some_and(|widget| widget.is_visible());
        if is_shown && panes.max_position() < i32::MAX && first.replace(false) {
            let panes = panes.clone();
            // Not while it takes its size.
            glib::idle_add_local_once(move || {
                panes.set_position(panes.max_position() - (height - LEAST_WAVEFORM));
            });
        }
    });
    panes
}

/// The bar over the queue and what changes in it.
struct Header {
    bar: adw::HeaderBar,
    sidebar: gtk::ToggleButton,
    adjustments: gtk::Label,
    /// Holds the adjustments, which hide by themselves when there are none.
    adjustments_place: gtk::Box,
    /// What leaves first as the window narrows.
    list_status: gtk::Box,
    summary: gtk::Label,
    clear: gtk::Button,
    acting: gtk::Box,
    add_face: adw::ButtonContent,
    convert: gtk::Button,
}

fn queue_header(
    split: &adw::OverlaySplitView,
    outputs: &gio::Menu,
    input: &relm4::Sender<Input>,
) -> Header {
    let adjustments = gtk::Label::builder().margin_start(6).visible(false).build();
    let adjustments_place = gtk::Box::default();
    adjustments_place.append(&adjustments);
    let face = gtk::Box::default();
    face.append(&gtk::Image::from_icon_name("sidebar-show-symbolic"));
    face.append(&adjustments_place);
    let sidebar = gtk::ToggleButton::builder()
        .child(&face)
        .visible(false)
        .build();
    big_gtk_kit::tooltip::name_control(&sidebar, &i18n("Show Settings"));
    split
        .bind_property("show-sidebar", &sidebar, "active")
        .bidirectional()
        .sync_create()
        .build();

    // Named in words: the rows' own remove buttons use an icon.
    let clear = gtk::Button::builder()
        .child(
            &adw::ButtonContent::builder()
                .icon_name("edit-clear-all-symbolic")
                .label(i18n("Remove All from the List"))
                .build(),
        )
        .action_name("win.clear-queue")
        .css_classes(["flat"])
        .build();
    clear.update_property(&[gtk::accessible::Property::Label(&i18n(
        "Remove All from the List",
    ))]);
    let summary = gtk::Label::builder()
        .margin_start(4)
        .margin_end(8)
        .css_classes(["caption", "dimmed", "numeric"])
        .build();
    let list_status = gtk::Box::builder()
        .spacing(4)
        .valign(gtk::Align::Center)
        .build();
    list_status.append(&clear);
    list_status.append(&summary);

    let (add, add_face) = add_button(&i18n("Add Files"));
    let convert = gtk::Button::builder()
        .action_name("win.convert")
        .css_classes(["suggested-action"])
        .build();
    let acting = gtk::Box::builder().spacing(8).build();
    acting.append(&add);
    acting.append(&convert);

    let menu =
        big_gtk_kit::tooltip::icon_menu_button("open-menu-symbolic", &i18n("Main Menu"), &[]);
    menu.set_primary(true);
    menu.set_popover(Some(&popover_menu(Some(main_menu(outputs).upcast_ref()))));
    menu.connect_active_notify({
        let input = input.clone();
        move |menu| {
            if menu.is_active() {
                let _ = input.send(Input::ListOutputs);
            }
        }
    });
    let bar = header_bar(
        adw::HeaderBar::builder()
            .decoration_layout(":minimize,maximize,close")
            .title_widget(&acting),
    );
    bar.pack_start(&sidebar);
    bar.pack_start(&list_status);
    bar.pack_end(&menu);
    Header {
        bar,
        sidebar,
        adjustments,
        adjustments_place,
        list_status,
        summary,
        clear,
        acting,
        add_face,
        convert,
    }
}

fn main_menu(outputs: &gio::Menu) -> gio::Menu {
    let menu = gio::Menu::new();
    big_gtk_kit::menu::append_shared_section(&menu, None, "converter-playback", || {
        let section = gio::Menu::new();
        let next = i18n("Play the Next File Automatically");
        section.append(Some(&next), Some("win.play-next"));
        section.append_submenu(Some(&i18n("Audio Output")), outputs);
        section
    });
    for (key, items) in [
        (
            "converter-options",
            vec![(i18n("Delete Without Using the Trash"), "win.skip-trash")],
        ),
        (
            "converter-queue",
            vec![
                (i18n("Add Folder…"), "win.add-source-folder"),
                (i18n("Remove All from the List"), "win.clear-queue"),
                (i18n("Reset All Settings…"), "win.reset-settings"),
            ],
        ),
        (
            "converter-about",
            vec![
                (i18n("Keyboard Shortcuts"), "win.show-shortcuts"),
                (i18n("About"), "win.about"),
            ],
        ),
    ] {
        append_items(&menu, key, &items);
    }
    menu
}

/// The bar under the queue: where the files go, and whether sources stay.
struct Destination {
    bar: adw::WrapBox,
    choice: gtk::DropDown,
    folder: gtk::Button,
    folder_name: gtk::Label,
    removes_originals: gtk::Switch,
    removal: gtk::Box,
}

fn destination(input: &relm4::Sender<Input>) -> Destination {
    let places = [
        i18n("Save in the same folder as the original"),
        i18n("Folder to save"),
    ];
    let choice = dropdown::named_drop_down(
        gtk::DropDown::builder()
            .model(&gtk::StringList::new(
                &places.each_ref().map(String::as_str),
            ))
            .css_classes(["flat"]),
        &i18n("Save to"),
    );
    // The end of a long path is the folder itself.
    let folder_name = gtk::Label::builder()
        .ellipsize(pango::EllipsizeMode::Start)
        .build();
    let content = gtk::Box::builder().spacing(6).build();
    content.append(&gtk::Image::from_icon_name("folder-open-symbolic"));
    content.append(&folder_name);
    let folder = gtk::Button::builder()
        .child(&content)
        .css_classes(["flat"])
        .visible(false)
        .build();
    big_gtk_kit::tooltip::name_control(&folder, &i18n("Choose Output Folder"));
    choice.connect_selected_notify({
        let input = input.clone();
        let folder = folder.downgrade();
        move |choice| {
            // The button shows with a folder chosen: this is then no new choice.
            let has_folder = folder.upgrade().is_some_and(|folder| folder.get_visible());
            match (choice.selected(), has_folder) {
                (0, true) => _ = input.send(Input::Folder(None)),
                (1, false) => _ = input.send(Input::ChooseFolder),
                _ => {}
            }
        }
    });
    folder.connect_clicked({
        let input = input.clone();
        move |_| _ = input.send(Input::ChooseFolder)
    });
    let name = i18n("Delete Original Files");
    let removes_originals = named_switch(false, &name);
    removes_originals.connect_active_notify({
        let input = input.clone();
        move |switch| _ = input.send(Input::RemovesOriginals(switch.is_active()))
    });
    let removal = gtk::Box::builder().spacing(8).build();
    let label = gtk::Label::builder().label(&name).wrap(true).build();
    removal.append(&label);
    removal.append(&removes_originals);
    let place = gtk::Box::builder().spacing(6).build();
    place.append(&choice);
    place.append(&folder);
    let bar = adw::WrapBox::builder()
        .child_spacing(12)
        .line_spacing(8)
        .justify(adw::JustifyMode::Spread)
        .justify_last_line(true)
        .css_classes(["destination-bar"])
        .build();
    bar.append(&place);
    bar.append(&removal);
    Destination {
        bar,
        choice,
        folder,
        folder_name,
        removes_originals,
        removal,
    }
}

/// Narrow windows lose the queue's summary, then fold the sidebar over the
/// queue and put the player's controls in two lines, then name Add Files by its
/// icon. One applies at a time, so each repeats the wider one's changes.
fn add_breakpoints(
    root: &adw::ApplicationWindow,
    split: &adw::OverlaySplitView,
    header: &Header,
    controls: &adw::MultiLayoutView,
) {
    for (width, is_folded, is_least) in [
        (1080.0, false, false),
        (860.0, true, false),
        (600.0, true, true),
    ] {
        let breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            width,
            adw::LengthUnit::Sp,
        ));
        breakpoint.add_setter(&header.list_status, "visible", Some(&false.to_value()));
        if is_folded {
            breakpoint.add_setter(split, "collapsed", Some(&true.to_value()));
            breakpoint.add_setter(controls, "layout-name", Some(&"narrow".to_value()));
            breakpoint.add_setter(&header.sidebar, "visible", Some(&true.to_value()));
        }
        if is_least {
            breakpoint.add_setter(&header.add_face, "label", Some(&"".to_value()));
            let hidden = false.to_value();
            breakpoint.add_setter(&header.adjustments_place, "visible", Some(&hidden));
        }
        big_gtk_kit::breakpoint::add(root, breakpoint);
    }
}
