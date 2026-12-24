//! The widgets of the window, and what each one asks for.

use std::rc::Rc;

use adw::prelude::*;
use big_media_data::i18n::i18n;
use big_media_widgets::layout::media_window::plain_banner;
use big_relm4_components::input::dropdown;
use big_relm4_components::input::switch::named_switch;
use big_relm4_components::layout::hamburger_menu::popover_menu;
use big_relm4_components::layout::window_handle::header_bar;
use gtk::{gdk, gio, glib};

use crate::choices::Choices;
use crate::queue::Queue;
use crate::queue_view::{Shared, actions, queue_list};
use crate::sidebar::Sidebar;
use crate::window::{EntryAct, Input, opened};

/// The widgets that change.
pub struct Parts {
    pub toasts: adw::ToastOverlay,
    pub sidebar: Sidebar,
    pub sidebar_button: gtk::ToggleButton,
    pub adjustments: gtk::Label,
    pub summary: gtk::Label,
    pub clear: gtk::Button,
    pub convert: gtk::Button,
    pub banner: adw::Banner,
    pub pages: gtk::Stack,
    pub destination: gtk::Box,
    pub place: gtk::DropDown,
    pub folder: gtk::Button,
    pub folder_name: adw::ButtonContent,
    pub removes_originals: gtk::Switch,
    pub removal: gtk::Box,
}

/// The actions of the window, for its buttons, menu and keys.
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
    let skips_trash = gio::ActionEntry::builder("skip-trash")
        .state(choices.skips_trash.to_variant())
        .change_state({
            let input = input.clone();
            move |_: &adw::ApplicationWindow, action, state| {
                if let Some(state) = state {
                    action.set_state(state);
                    let _ = input.send(Input::SkipsTrash(state.get().unwrap_or(false)));
                }
            }
        })
        .build();
    root.add_action_entries([
        simple("add-files", || Input::ChooseFiles),
        simple("convert", || Input::Convert),
        simple("cancel-conversion", || Input::Cancel),
        simple("clear-queue", || Input::AskToClear),
        simple("reset-settings", || Input::AskToReset),
        on_entry(actions::REMOVE, EntryAct::Remove),
        on_entry(actions::SHOW_SOURCE, EntryAct::ShowSource),
        on_entry(actions::SHOW_OUTPUT, EntryAct::ShowOutput),
        on_entry(actions::DESCRIBE, EntryAct::Describe),
        on_entry(actions::DELETE, EntryAct::Delete),
        skips_trash,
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
    let title = adw::WindowTitle::new("Big Audio Converter", "");
    options.add_top_bar(&header_bar(
        adw::HeaderBar::builder()
            .decoration_layout("")
            .title_widget(&title),
    ));
    split.set_sidebar(Some(&options));

    let header = queue_header(&split);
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
    let add = i18n("Add Files");
    let how = i18n("Drag files here or use {button}.").replace("{button}", &add);
    let tracks = i18n("Each audio track of a video becomes its own entry.");
    let empty = adw::StatusPage::builder()
        .icon_name("big-audio-converter")
        .title(i18n("Add Audio or Video Files"))
        .description(format!("{how}\n{tracks}"))
        .build();
    let pages = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .build();
    pages.add_named(&empty, Some("empty"));
    pages.add_named(&scrolled, Some("files"));
    let place = destination(input);
    let content = adw::ToolbarView::builder()
        .content(&pages)
        .width_request(320)
        .build();
    content.add_top_bar(&header.bar);
    content.add_top_bar(&banner);
    content.add_bottom_bar(&place.bar);
    split.set_content(Some(&content));

    layer.set_child(Some(&split));
    let drop = adw::StatusPage::builder()
        .icon_name("list-add-symbolic")
        .title(i18n("Drop to Add"))
        .css_classes(["drop-overlay"])
        .can_target(false)
        .visible(false)
        .build();
    layer.add_overlay(&drop);
    take_drops(root, &drop, shared, input);
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&layer));
    root.set_content(Some(&toasts));

    add_breakpoints(root, &split, &header);
    Parts {
        toasts,
        sidebar,
        sidebar_button: header.sidebar,
        adjustments: header.adjustments,
        summary: header.summary,
        clear: header.clear,
        convert: header.convert,
        banner,
        pages,
        destination: place.bar,
        place: place.choice,
        folder: place.folder,
        folder_name: place.folder_name,
        removes_originals: place.removes_originals,
        removal: place.removal,
    }
}

/// The bar over the queue and what changes in it.
struct Header {
    bar: adw::HeaderBar,
    sidebar: gtk::ToggleButton,
    adjustments: gtk::Label,
    /// Holds the adjustments, which hide by themselves when there are none.
    adjustments_place: gtk::Box,
    /// What leaves first as the window narrows.
    info: gtk::Box,
    summary: gtk::Label,
    clear: gtk::Button,
    add_face: gtk::Stack,
    convert: gtk::Button,
}

fn queue_header(split: &adw::OverlaySplitView) -> Header {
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
    big_gtk_kit::tooltip::name_control(&sidebar, &i18n("Show settings"));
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
                .label(i18n("Clear Queue"))
                .build(),
        )
        .action_name("win.clear-queue")
        .css_classes(["flat"])
        .build();
    clear.update_property(&[gtk::accessible::Property::Label(&i18n("Clear Queue"))]);
    let summary = gtk::Label::builder()
        .margin_start(4)
        .margin_end(8)
        .css_classes(["caption", "dimmed", "numeric"])
        .build();
    let info = gtk::Box::builder()
        .spacing(4)
        .valign(gtk::Align::Center)
        .build();
    info.append(&clear);
    info.append(&summary);

    let add_face = gtk::Stack::builder()
        .hhomogeneous(false)
        .interpolate_size(true)
        .build();
    add_face.add_named(&gtk::Label::new(Some(&i18n("Add Files"))), Some("label"));
    add_face.add_named(
        &gtk::Image::from_icon_name("list-add-symbolic"),
        Some("icon"),
    );
    let add = gtk::Button::builder()
        .child(&add_face)
        .action_name("win.add-files")
        .css_classes(["suggested-action"])
        .build();
    add.update_property(&[gtk::accessible::Property::Label(&i18n("Add Files"))]);
    let convert = gtk::Button::new();
    let center = gtk::Box::builder().spacing(8).build();
    center.append(&add);
    center.append(&convert);

    let menu =
        big_gtk_kit::tooltip::icon_menu_button("open-menu-symbolic", &i18n("Main menu"), &[]);
    menu.set_primary(true);
    menu.set_popover(Some(&popover_menu(Some(main_menu().upcast_ref()))));
    let bar = header_bar(
        adw::HeaderBar::builder()
            .decoration_layout(":minimize,maximize,close")
            .title_widget(&center),
    );
    bar.pack_start(&sidebar);
    bar.pack_start(&info);
    bar.pack_end(&menu);
    Header {
        bar,
        sidebar,
        adjustments,
        adjustments_place,
        info,
        summary,
        clear,
        add_face,
        convert,
    }
}

fn main_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    for (key, items) in [
        (
            "converter-options",
            vec![(i18n("Delete Without Using the Trash"), "win.skip-trash")],
        ),
        (
            "converter-queue",
            vec![
                (i18n("Clear Queue"), "win.clear-queue"),
                (i18n("Reset All Settings…"), "win.reset-settings"),
            ],
        ),
        ("converter-about", vec![(i18n("About"), "app.about")]),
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

/// The bar under the queue: where the files go, and whether sources stay.
struct Destination {
    bar: gtk::Box,
    choice: gtk::DropDown,
    folder: gtk::Button,
    folder_name: adw::ButtonContent,
    removes_originals: gtk::Switch,
    removal: gtk::Box,
}

fn destination(input: &relm4::Sender<Input>) -> Destination {
    let places = [
        i18n("Save in the same folder as the original file"),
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
    let folder_name = adw::ButtonContent::builder()
        .icon_name("folder-open-symbolic")
        .can_shrink(true)
        .build();
    let folder = gtk::Button::builder()
        .child(&folder_name)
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
    let removal = gtk::Box::builder()
        .spacing(8)
        .hexpand(true)
        .halign(gtk::Align::End)
        .build();
    let label = gtk::Label::builder()
        .label(&name)
        .wrap(true)
        .xalign(1.0)
        .build();
    removal.append(&label);
    removal.append(&removes_originals);
    let bar = gtk::Box::builder()
        .spacing(6)
        .css_classes(["destination-bar"])
        .build();
    bar.append(&choice);
    bar.append(&folder);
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

/// Files dropped anywhere on the window join the queue; `shown` says so while
/// they are over it.
fn take_drops(
    root: &adw::ApplicationWindow,
    shown: &adw::StatusPage,
    shared: &Rc<Shared>,
    input: &relm4::Sender<Input>,
) {
    let target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    let show = |shown: &glib::WeakRef<adw::StatusPage>, is_over| {
        if let Some(shown) = shown.upgrade() {
            shown.set_visible(is_over);
        }
    };
    target.connect_enter({
        let shown = shown.downgrade();
        let shared = Rc::clone(shared);
        move |_, _, _| {
            if shared.is_converting.get() {
                return gdk::DragAction::empty();
            }
            show(&shown, true);
            gdk::DragAction::COPY
        }
    });
    target.connect_leave({
        let shown = shown.downgrade();
        move |_| show(&shown, false)
    });
    target.connect_drop({
        let shown = shown.downgrade();
        let shared = Rc::clone(shared);
        let input = input.clone();
        move |_, value, _, _| {
            show(&shown, false);
            let Ok(files) = value.get::<gdk::FileList>() else {
                return false;
            };
            !shared.is_converting.get() && input.send(opened(&files.files())).is_ok()
        }
    });
    root.add_controller(target);
}

/// Narrow windows lose the queue's summary, then fold the sidebar over the
/// queue, then name Add Files by its icon. One applies at a time, so each
/// repeats the wider one's changes.
fn add_breakpoints(root: &adw::ApplicationWindow, split: &adw::OverlaySplitView, header: &Header) {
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
        breakpoint.add_setter(&header.info, "visible", Some(&false.to_value()));
        if is_folded {
            breakpoint.add_setter(split, "collapsed", Some(&true.to_value()));
            breakpoint.add_setter(&header.sidebar, "visible", Some(&true.to_value()));
        }
        if is_least {
            let icon = "icon".to_value();
            breakpoint.add_setter(&header.add_face, "visible-child-name", Some(&icon));
            let hidden = false.to_value();
            breakpoint.add_setter(&header.adjustments_place, "visible", Some(&hidden));
        }
        big_gtk_kit::breakpoint::add(root, breakpoint);
    }
}
