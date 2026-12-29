//! The widgets of the window around the picture and the tray.

use adw::prelude::*;
use big_gtk_kit::tooltip::{icon_button, icon_menu_button, icon_toggle_button, name_control};
use big_media_components::surface::{MediaNotice, plain_banner};
use big_media_data::i18n::i18n;
use big_relm4_components::layout::hamburger_menu::popover_menu;
use big_relm4_components::layout::window_handle::header_bar;
use gtk::gio;

use super::Input;
use super::adding::files::add_dropped;
use super::adding::start_page::StartPage;
use super::over_picture::beside_picture::Sides;
use super::over_picture::box_layer::BoxLayer;
use super::over_picture::covers::CoverAct;
use super::over_picture::on_top::OnTopAct;
use super::over_picture::title_layer::TitleLayer;
use super::over_picture::titles::TitleAct;
use super::row::bottom::Bottom;
use super::row::transport::Transport;
use super::saving::Finish;
use super::tools::crop_frame::CropFrame;
use crate::video::ui::video_shell::cutting::tray::face;
use crate::video::ui::video_shell::render::Screen;

/// The side with the tools, whose rows of the player's own are made for it.
const SIDE_WIDTH: f64 = 340.0;

/// The widgets that change.
pub(super) struct Parts {
    /// All there is of a video, in the place of which others are offered.
    pub(super) column: gtk::Box,
    pub(super) title: gtk::Label,
    /// Whether the changes are kept, under the title.
    pub(super) told: gtk::Label,
    pub(super) undo: gtk::Button,
    pub(super) redo: gtk::Button,
    pub(super) finish: Finish,
    pub(super) notice: MediaNotice,
    pub(super) making_way: adw::Banner,
    /// Keeps the shape of the picture.
    pub(super) picture: gtk::AspectFrame,
    /// The last picture of a clip, until that of the next one is there.
    pub(super) cover: gtk::Picture,
    /// What is beside a picture of another shape.
    pub(super) beside: Sides,
    pub(super) covers: BoxLayer,
    pub(super) on_top: BoxLayer,
    pub(super) titles: TitleLayer,
    pub(super) crop_frame: CropFrame,
    /// Has the tools beside the picture, or over it where there is no room.
    pub(super) split: adw::OverlaySplitView,
}

/// Fill `root` with what `screen` shows, `side` beside it and `bottom` under
/// both, or with `start`.
pub(super) fn build(
    root: &adw::ApplicationWindow,
    screen: &Screen,
    side: &gtk::Stack,
    bottom: &Bottom,
    start: &StartPage,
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
    let layers = gtk::Overlay::builder().child(&screen.overlay).build();
    let cover = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Fill)
        .can_target(false)
        .visible(false)
        .build();
    let beside = Sides::new();
    let covers = BoxLayer::new({
        let input = input.clone();
        move |handled| _ = input.send(Input::Cover(CoverAct::Handle(handled)))
    });
    covers.add_css_class("hiding");
    let on_top = BoxLayer::new({
        let input = input.clone();
        move |handled| _ = input.send(Input::OnTop(OnTopAct::Handle(handled)))
    });
    on_top.place([0.0, 0.0, 1.0, 1.0]);
    let titles = TitleLayer::new({
        let input = input.clone();
        move |touched| _ = input.send(Input::Title(TitleAct::Touch(touched)))
    });
    // All of them are as large as the picture, so a point is the same in each.
    titles.yield_to({
        let (on_top, covers) = (on_top.downgrade(), covers.downgrade());
        move |x, y| {
            let layers = [on_top.upgrade(), covers.upgrade()];
            layers
                .iter()
                .flatten()
                .any(|layer| layer.is_chosen_at(x, y))
        }
    });
    on_top.yield_to({
        let covers = covers.downgrade();
        move |x, y| {
            covers
                .upgrade()
                .is_some_and(|covers| covers.is_chosen_at(x, y))
        }
    });
    on_top.ask_above({
        let titles = titles.downgrade();
        move |x, y| {
            titles
                .upgrade()
                .is_some_and(|titles| titles.choose_at(x, y))
        }
    });
    covers.ask_above({
        let (titles, on_top) = (titles.downgrade(), on_top.downgrade());
        move |x, y| {
            titles
                .upgrade()
                .is_some_and(|titles| titles.choose_at(x, y))
                || on_top
                    .upgrade()
                    .is_some_and(|on_top| on_top.choose_at(x, y))
        }
    });
    layers.add_overlay(&cover);
    layers.add_overlay(&beside);
    layers.add_overlay(&covers);
    layers.add_overlay(&on_top);
    layers.add_overlay(&titles);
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
    let making_way = plain_banner();
    making_way.set_button_label(Some(&i18n("Your Edits")));
    making_way.set_action_name(Some("win.home"));
    // Under an `AdwToolbarView` the video shows about one picture a second.
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .build();
    add_dropped(&column, &layers, input);
    column.append(&header.bar);
    column.append(notice.widget());
    column.append(&making_way);
    column.append(&split);
    column.append(&bottom.root);
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .build();
    content.append(&start.root);
    content.append(&column);
    root.set_content(Some(&content));
    header.fold_with(root, &split, &bottom.transport);
    Parts {
        column,
        title: header.title,
        told: header.told,
        undo: header.undo,
        redo: header.redo,
        finish: header.finish,
        notice,
        making_way,
        picture,
        cover,
        beside,
        covers,
        on_top,
        titles,
        crop_frame,
        split,
    }
}

struct Header {
    bar: adw::HeaderBar,
    title: gtk::Label,
    told: gtk::Label,
    home: gtk::Button,
    add_name: gtk::Label,
    undo: gtk::Button,
    undo_name: gtk::Label,
    redo: gtk::Button,
    finish: Finish,
    /// Shows the side where it has no room of its own.
    tools: gtk::ToggleButton,
}

impl Header {
    fn new(split: &adw::OverlaySplitView, input: &relm4::Sender<Input>) -> Self {
        let named = |icon: &str, name: String| {
            let (face, label) = face(&gtk::Image::from_icon_name(icon), &name);
            let button = gtk::Button::builder().child(&face).build();
            name_control(&button, &name);
            (button, label)
        };
        let (add, add_name) = named("list-add-symbolic", i18n("Add Photos and Videos"));
        add.set_action_name(Some("win.add"));
        // Has a shape of its own in the bar, as what is written alone has.
        add.add_css_class("text-button");
        let home = icon_button("go-home-symbolic", &i18n("Your Edits"), &["image-button"]);
        home.set_action_name(Some("win.home"));
        let (undo, undo_name) = named("edit-undo-symbolic", i18n("Undo"));
        let redo = icon_button("edit-redo-symbolic", &i18n("Redo"), &["image-button"]);
        let finish = Finish::new(input);
        for (button, act) in [
            (&undo, (|| Input::Undo) as fn() -> Input),
            (&redo, || Input::Redo),
        ] {
            let input = input.clone();
            button.connect_clicked(move |_| _ = input.send(act()));
        }
        let menu = icon_menu_button("open-menu-symbolic", &i18n("Main menu"), &[]);
        menu.set_primary(true);
        let items = gio::Menu::new();
        items.append(Some(&i18n("Save New Video…")), Some("win.save"));
        items.append(Some(&i18n("Your Edits")), Some("win.home"));
        // One of them, as there are other clips or none.
        for (name, action) in [
            (i18n("Undo All Changes"), "win.clear"),
            (i18n("Undo the Changes of This Clip"), "win.clear-clip"),
        ] {
            let item = gio::MenuItem::new(Some(&name), Some(action));
            item.set_attribute_value("hidden-when", Some(&"action-disabled".to_variant()));
            items.append_item(&item);
        }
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
        let line = |class| {
            gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .css_classes([class])
                .build()
        };
        let (title, told) = (line("heading"), line("caption"));
        told.add_css_class("dimmed");
        told.set_visible(false);
        let words = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .css_classes(["two-lines"])
            .build();
        for line in [&title, &told] {
            line.set_vexpand(true);
            words.append(line);
        }
        let bar = header_bar(
            adw::HeaderBar::builder()
                .decoration_layout(":minimize,maximize,close")
                .show_title(false),
        );
        bar.pack_start(&words);
        let steps = gtk::Box::builder().css_classes(["linked"]).build();
        for button in [&home, &undo, &redo] {
            steps.append(button);
        }
        let from_the_end: [&gtk::Widget; 5] = [
            menu.upcast_ref(),
            tools.upcast_ref(),
            finish.button.upcast_ref(),
            add.upcast_ref(),
            steps.upcast_ref(),
        ];
        // Two lines of large text make the bar higher than its buttons.
        for button in from_the_end {
            button.set_valign(gtk::Align::Center);
            bar.pack_end(button);
        }
        Self {
            bar,
            title,
            told,
            home,
            add_name,
            undo,
            undo_name,
            redo,
            finish,
            tools,
        }
    }

    /// Where `root` is narrow what the buttons say becomes short, and at last
    /// the side goes over the picture.
    /// The words of the `transport` go in two steps, last the ones of its middle.
    fn fold_with(
        &self,
        root: &adw::ApplicationWindow,
        split: &adw::OverlaySplitView,
        transport: &Transport,
    ) {
        let under = |width| {
            let breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
                adw::BreakpointConditionLengthType::MaxWidth,
                width,
                adw::LengthUnit::Sp,
            ));
            breakpoint.add_setter(&self.add_name, "visible", Some(&false.to_value()));
            breakpoint
        };
        let medium = under(1100.0);
        medium.add_setter(&transport.closer_word, "visible", Some(&false.to_value()));
        big_gtk_kit::breakpoint::add(root, medium);
        // The last one that applies is in force, alone.
        let folded = |width| {
            let narrow = under(width);
            narrow.add_setter(&self.undo_name, "visible", Some(&false.to_value()));
            narrow.add_setter(&self.finish.long, "visible", Some(&false.to_value()));
            narrow.add_setter(&self.finish.short, "visible", Some(&true.to_value()));
            for word in transport
                .adding_words
                .iter()
                .chain([&transport.closer_word])
            {
                narrow.add_setter(word, "visible", Some(&false.to_value()));
            }
            narrow
        };
        big_gtk_kit::breakpoint::add(root, folded(820.0));
        let least = folded(620.0);
        for word in transport.middle_words.iter().chain([&transport.shape.name]) {
            least.add_setter(word, "visible", Some(&false.to_value()));
        }
        least.add_setter(&transport.middle, "spacing", Some(&6.to_value()));
        // Side by side for as long as both fit: a crop, a title and what hides
        // a part are dragged on the picture with their options in sight.
        least.add_setter(split, "collapsed", Some(&true.to_value()));
        least.add_setter(&self.tools, "visible", Some(&true.to_value()));
        least.add_setter(&transport.watch, "width-request", Some(&(-1).to_value()));
        least.add_setter(&self.home, "visible", Some(&false.to_value()));
        least.add_setter(&self.bar, "decoration-layout", Some(&":close".to_value()));
        big_gtk_kit::breakpoint::add(root, least);
    }
}
