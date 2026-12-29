//! What the window shows while no video is open: the ways to open one, and the
//! last ones to go on with.

use big_media_data::i18n::pi18n;
use big_relm4_components::layout::hamburger_menu::popover_menu;
use big_relm4_components::layout::widget_container::clear_box_children;
use big_relm4_components::task::spawn_blocking_result;

use super::panel::{CardDetail, offer_removal, recent_card};
use super::*;

/// The recent videos shown, which "See All" goes past.
const SHOWN: usize = 4;
const CARD_WIDTH: i32 = 203;
const CARD_SPACING: i32 = 16;
/// Below either, the recent videos would run into the header bar or be too small
/// to tell apart.
const HEIGHT_FOR_RECENT: f64 = 440.0;
const WIDTH_FOR_RECENT: f64 = 460.0;

pub(super) struct StartScreen {
    pub(super) root: adw::BreakpointBin,
    open_file: gtk::Button,
    /// The recent videos with their heading; hidden while there is none.
    recent: gtk::Box,
    recent_clamp: adw::Clamp,
    see_all: gtk::Button,
    cards: gtk::Box,
    settings: Settings,
    sender: relm4::Sender<VideoShellInput>,
}

impl StartScreen {
    pub(super) fn new(settings: &Settings, sender: &relm4::Sender<VideoShellInput>) -> Rc<Self> {
        let title = gtk::Label::builder()
            .label(i18n("Drop a file or open one to start"))
            .wrap(true)
            .justify(gtk::Justification::Center)
            .css_classes(["title-3"])
            .build();
        let open_file = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("folder-open-symbolic")
                    .label(i18n("Open File"))
                    .build(),
            )
            .action_name("win.open-file")
            .css_classes(["suggested-action"])
            .build();
        let buttons = adw::WrapBox::builder()
            .child_spacing(8)
            .line_spacing(8)
            .align(0.5)
            .build();
        buttons.append(&open_file);
        buttons.append(&other_sources());

        let heading = gtk::Label::builder()
            .label(i18n("Recent Files"))
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .accessible_role(gtk::AccessibleRole::Heading)
            .css_classes(["heading"])
            .build();
        let see_all = gtk::Button::builder()
            .label(pi18n("recent files", "See All"))
            .action_name("win.open-recent")
            .css_classes(["start-button"])
            .build();
        let head = gtk::Box::builder().spacing(12).build();
        head.append(&heading);
        head.append(&see_all);
        let cards = gtk::Box::builder()
            .spacing(CARD_SPACING)
            .homogeneous(true)
            .build();
        let recent = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_top(24)
            .visible(false)
            .build();
        recent.append(&head);
        recent.append(&cards);
        let recent_clamp = adw::Clamp::builder().child(&recent).build();

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .spacing(16)
            .margin_start(24)
            .margin_end(24)
            .css_classes(["start-screen"])
            .build();
        content.append(&title);
        content.append(&buttons);
        content.append(&recent_clamp);
        let root = adw::BreakpointBin::builder()
            .width_request(240)
            .height_request(160)
            .child(&content)
            .build();
        let small = adw::Breakpoint::new(adw::BreakpointCondition::new_or(
            adw::BreakpointCondition::new_length(
                adw::BreakpointConditionLengthType::MaxHeight,
                HEIGHT_FOR_RECENT,
                adw::LengthUnit::Sp,
            ),
            adw::BreakpointCondition::new_length(
                adw::BreakpointConditionLengthType::MaxWidth,
                WIDTH_FOR_RECENT,
                adw::LengthUnit::Sp,
            ),
        ));
        small.add_setter(&recent_clamp, "visible", Some(&false.to_value()));
        big_gtk_kit::breakpoint::add(&root, small);

        let screen = Rc::new(Self {
            root,
            open_file,
            recent,
            recent_clamp,
            see_all,
            cards,
            settings: settings.clone(),
            sender: sender.clone(),
        });
        // Each time it comes back, the video just closed leads the list.
        screen.root.connect_map({
            let screen = Rc::downgrade(&screen);
            move |_| {
                if let Some(screen) = screen.upgrade() {
                    screen.reload();
                }
            }
        });
        screen
    }

    /// Read the recent videos again. The history file may sit on a slow or
    /// stale home mount.
    pub(super) fn reload(self: &Rc<Self>) {
        let screen = Rc::downgrade(self);
        spawn_blocking_result(
            || big_media_runtime::recent::load_recent_for("video"),
            move |entries| {
                if let Some(screen) = screen.upgrade() {
                    screen.show(entries.into_iter().map(|entry| entry.path).collect());
                }
            },
        );
    }

    fn show(&self, paths: Vec<String>) {
        let focused =
            big_gtk_kit::widget_tree::children(&self.cards).position(|card| card.is_focus());
        clear_box_children(&self.cards);
        self.see_all.set_visible(paths.len() > SHOWN);
        self.recent.set_visible(!paths.is_empty());
        let shown = i32::try_from(paths.len().min(SHOWN)).unwrap_or_default();
        let width = (shown * (CARD_WIDTH + CARD_SPACING) - CARD_SPACING).max(0);
        self.recent_clamp.set_maximum_size(width);
        self.recent_clamp.set_tightening_threshold(width);
        let resumes = self.settings.get_bool(keys::RESUME_PLAYBACK);
        for path in paths.into_iter().take(SHOWN) {
            let card = recent_card(path.clone(), CardDetail::TimeLeft, resumes, &self.sender);
            offer_removal(&card, path, &self.sender, || {});
            self.cards.append(&card);
        }
        if let Some(focused) = focused {
            let card = big_gtk_kit::widget_tree::children(&self.cards)
                .take(focused + 1)
                .last();
            card.unwrap_or_else(|| self.open_file.clone().upcast())
                .grab_focus();
        }
    }
}

/// Where a video comes from when it is not a file.
fn other_sources() -> gtk::MenuButton {
    let items = gio::Menu::new();
    items.append(Some(&i18n("Open URL…")), Some("win.open-url"));
    items.append(Some(&i18n("Open Disc…")), Some("win.open-disc"));
    items.append(Some(&i18n("TV Channels (IPTV)…")), Some("win.iptv"));
    gtk::MenuButton::builder()
        .label(i18n("Link, Disc or TV"))
        .always_show_arrow(true)
        .popover(&popover_menu(Some(items.upcast_ref())))
        .css_classes(["start-button"])
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn latest_videos_open_from_the_start() {
        adw::init().unwrap();
        let (sender, receiver) = relm4::channel();
        let screen = StartScreen::new(&Settings::memory_only(), &sender);
        let shown = || big_gtk_kit::widget_tree::children(&screen.cards).count();

        screen.show(vec![]);
        assert!(!screen.recent.is_visible());

        let paths = |count| (0..count).map(|index| format!("/nowhere/{index}.mp4"));
        screen.show(paths(SHOWN).collect());
        assert!(screen.recent.is_visible() && !screen.see_all.is_visible());
        screen.show(paths(SHOWN + 1).collect());
        assert!(screen.see_all.is_visible());
        assert_eq!(shown(), SHOWN);

        let first = screen.cards.first_child().and_downcast::<gtk::Button>();
        first.unwrap().emit_clicked();
        let asked = glib::MainContext::default().block_on(receiver.recv());
        assert!(
            matches!(asked, Some(VideoShellInput::OpenFiles(paths)) if paths == ["/nowhere/0.mp4"])
        );
    }
}
