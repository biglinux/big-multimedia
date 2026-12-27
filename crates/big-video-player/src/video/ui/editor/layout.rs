//! The widgets of the window around the picture and the tray.

use adw::prelude::*;
use big_gtk_kit::tooltip::{icon_button, icon_menu_button, icon_toggle_button, name_control};
use big_media_components::surface::MediaNotice;
use big_relm4_components::layout::hamburger_menu::popover_menu;
use big_relm4_components::layout::window_handle::header_bar;
use gtk::gio;

use super::Input;
use super::crop_frame::CropFrame;
use crate::i18n::i18n;
use crate::video::ui::video_shell::render::Screen;

/// The side with the tools, whose rows of the player's own are made for it.
const SIDE_WIDTH: f64 = 340.0;

/// The widgets that change.
pub(super) struct Parts {
    pub(super) title: adw::WindowTitle,
    pub(super) undo: gtk::Button,
    pub(super) redo: gtk::Button,
    pub(super) finish: gtk::Button,
    pub(super) notice: MediaNotice,
    /// Keeps the shape of the picture.
    pub(super) picture: gtk::AspectFrame,
    pub(super) crop_frame: CropFrame,
}

/// Fill `root` with what `screen` shows, `side` beside it and `tray` under
/// both.
pub(super) fn build(
    root: &adw::ApplicationWindow,
    screen: &Screen,
    side: &gtk::Stack,
    tray: &adw::BreakpointBin,
    input: &relm4::Sender<Input>,
) -> Parts {
    let crop_frame = CropFrame::new({
        let input = input.clone();
        move |shown, is_over| _ = input.send(Input::Crop(shown, is_over))
    });
    crop_frame.set_visible(false);
    // A clip would draw the video over again for each picture of it; its
    // corners are covered instead.
    let corners = gtk::Box::builder()
        .css_classes(["picture-corners"])
        .can_target(false)
        .build();
    let layers = gtk::Overlay::builder()
        .child(screen.stack.overlay())
        .build();
    layers.add_overlay(&corners);
    layers.add_overlay(&crop_frame);
    let picture = gtk::AspectFrame::builder()
        .obey_child(false)
        .ratio(16.0 / 9.0)
        .child(&layers)
        .hexpand(true)
        .vexpand(true)
        .css_classes(["picture-stage"])
        .width_request(240)
        .height_request(135)
        .build();

    let split = adw::OverlaySplitView::builder()
        .content(&picture)
        .sidebar(side)
        .sidebar_position(gtk::PackType::End)
        .min_sidebar_width(SIDE_WIDTH)
        .max_sidebar_width(SIDE_WIDTH)
        .vexpand(true)
        .build();
    let header = Header::new(&split, input);
    let notice = MediaNotice::new();
    // Under an `AdwToolbarView` the video shows about one picture a second.
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .build();
    column.append(&header.bar);
    column.append(notice.widget());
    column.append(&split);
    column.append(tray);
    root.set_content(Some(&column));
    header.fold_with(root, &split);
    Parts {
        title: header.title,
        undo: header.undo,
        redo: header.redo,
        finish: header.finish,
        notice,
        picture,
        crop_frame,
    }
}

struct Header {
    bar: adw::HeaderBar,
    title: adw::WindowTitle,
    undo: gtk::Button,
    undo_name: gtk::Label,
    redo: gtk::Button,
    finish: gtk::Button,
    /// Shows the side where it has no room of its own.
    tools: gtk::ToggleButton,
}

impl Header {
    fn new(split: &adw::OverlaySplitView, input: &relm4::Sender<Input>) -> Self {
        let undo_name = gtk::Label::new(Some(&i18n("Undo")));
        let face = gtk::Box::builder().spacing(6).build();
        face.append(&gtk::Image::from_icon_name("edit-undo-symbolic"));
        face.append(&undo_name);
        let undo = gtk::Button::builder().child(&face).build();
        name_control(&undo, &i18n("Undo"));
        let redo = icon_button("edit-redo-symbolic", &i18n("Redo"), &["image-button"]);
        let finish = gtk::Button::builder()
            .label(i18n("Finish and Return to the List"))
            .css_classes(["suggested-action"])
            .build();
        for (button, act) in [
            (&undo, (|| Input::Undo) as fn() -> Input),
            (&redo, || Input::Redo),
            (&finish, || Input::Close { shows_list: true }),
        ] {
            let input = input.clone();
            button.connect_clicked(move |_| _ = input.send(act()));
        }
        let menu = icon_menu_button("open-menu-symbolic", &i18n("Main menu"), &[]);
        menu.set_primary(true);
        let items = gio::Menu::new();
        items.append(Some(&i18n("Undo All Changes")), Some("win.clear"));
        items.append(
            Some(&i18n("Keyboard Shortcuts")),
            Some("win.show-shortcuts"),
        );
        menu.set_popover(Some(&popover_menu(Some(items.upcast_ref()))));
        let tools = icon_toggle_button(
            "sidebar-show-right-symbolic",
            &i18n("Show settings"),
            true,
            &[],
        );
        tools.set_visible(false);
        split
            .bind_property("show-sidebar", &tools, "active")
            .bidirectional()
            .sync_create()
            .build();
        let title = adw::WindowTitle::new("", "");
        let bar = header_bar(
            adw::HeaderBar::builder()
                .decoration_layout(":minimize,maximize,close")
                .title_widget(&title),
        );
        bar.pack_start(&undo);
        bar.pack_start(&redo);
        bar.pack_end(&menu);
        bar.pack_end(&tools);
        bar.pack_end(&finish);
        Self {
            bar,
            title,
            undo,
            undo_name,
            redo,
            finish,
            tools,
        }
    }

    /// Where `root` is narrow the side goes over the picture, and what the
    /// buttons say becomes short.
    fn fold_with(&self, root: &adw::ApplicationWindow, split: &adw::OverlaySplitView) {
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            820.0,
            adw::LengthUnit::Sp,
        ));
        narrow.add_setter(split, "collapsed", Some(&true.to_value()));
        narrow.add_setter(&self.tools, "visible", Some(&true.to_value()));
        narrow.add_setter(&self.undo_name, "visible", Some(&false.to_value()));
        narrow.add_setter(&self.finish, "label", Some(&i18n("Done").to_value()));
        big_gtk_kit::breakpoint::add(root, narrow);
    }
}
