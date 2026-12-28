//! The settings panel: one translucent card on the right, between the header
//! and the controls, in place of a menu of separate dialogs. Its first page
//! is a grid of blocks (Picture, Effects, Chapters, …) that each say, in
//! words, how that part is set now; a block opens its section in the same
//! card, with "Back". A shortcut, a chip or the right-click menu opens a
//! section directly, and then Esc closes the whole panel.
//!
//! What the controls bar already offers (volume, speed, tracks, subtitles,
//! the subtitle and audio options, voice) is not repeated here: one place
//! for each thing.
//!
//! Pages are rebuilt from mpv and `Settings` each time they open, so they
//! never show a stale value.

use super::adjustments::{Adjustment, changes_summary};
use super::*;
use big_gtk_kit::tooltip;
use big_relm4_components::feedback::announce::announce_from_window;

mod recent;
use recent::recent_page;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelPage {
    Home,
    Hdr,
    Picture,
    Framing,
    Effects,
    Chapters,
    SleepTimer,
    Tv,
    Recent,
}

impl PanelPage {
    fn title(self) -> String {
        match self {
            Self::Home => i18n("Main Menu"),
            Self::Hdr => i18n("HDR"),
            Self::Picture => i18n("Picture"),
            Self::Framing => i18n("Zoom and Position"),
            Self::Effects => i18n("Effects and Filters"),
            Self::Chapters => i18n("Chapters"),
            Self::SleepTimer => i18n("Stop After…"),
            Self::Tv => i18n("Play on a TV"),
            Self::Recent => i18n("Recent Files"),
        }
    }

    /// The card's (horizontal, vertical) corner: the TV page rises from its
    /// button in the controls' corner, Recent hangs below the Open menu on
    /// the left, the rest below the settings button.
    fn corner(self) -> (gtk::Align, gtk::Align) {
        match self {
            Self::Tv => (gtk::Align::End, gtk::Align::End),
            Self::Recent => (gtk::Align::Start, gtk::Align::Start),
            _ => (gtk::Align::End, gtk::Align::Start),
        }
    }

    /// Whether the page reads the open video from mpv: without mpv only the
    /// others open.
    fn is_of_video(self) -> bool {
        match self {
            Self::Hdr | Self::Picture | Self::Framing | Self::Effects | Self::Chapters => true,
            Self::Home | Self::SleepTimer | Self::Tv | Self::Recent => false,
        }
    }

    /// Where "Back" leads.
    fn parent(self) -> Option<Self> {
        match self {
            // Recent and the TV open on their own (the welcome screen, the
            // TV button): Back would lead into settings nobody asked for.
            Self::Home | Self::Recent | Self::Tv => None,
            _ => Some(Self::Home),
        }
    }
}

/// Where the panel sits and how its home page is laid out in a window of
/// `width` × `height` whose header bar and controls take `header` and
/// `controls` pixels.
#[derive(Debug, PartialEq, Eq)]
struct PanelLayout {
    width: i32,
    columns: usize,
    top: i32,
    bottom: i32,
    /// Little room between the bars: smaller blocks and spacing.
    compact: bool,
}

/// The card's inner margins around its head row and around a page.
const HEAD_INSET: i32 = 8;
const PAGE_INSET: i32 = 12;
/// The height the home page needs with its blocks in full size.
const ROOMY_PAGE: i32 = 448;
/// Longer than the slowest write delay of a section's control (a filter's
/// 300 ms), so the chip reads what the section wrote.
const CHANGES_SETTLE: Duration = Duration::from_millis(500);

fn panel_layout(width: i32, height: i32, header: i32, controls: i32) -> PanelLayout {
    // Just below the header, where the settings button is.
    let top = header + 4;
    // Clear of the seek bar and time even in a short window, where the card
    // scrolls instead.
    let bottom = (controls + 6).max(8);
    let room = width - 16;
    // One column wide enough for two blocks: the card stays beside the
    // video, never over most of it.
    let (columns, card) = if room >= 620 {
        (2, 440)
    } else if room >= 380 {
        (2, room)
    } else {
        (1, room)
    };
    PanelLayout {
        width: card.max(0),
        columns,
        top,
        bottom,
        compact: height - top - bottom < ROOMY_PAGE,
    }
}

pub(super) struct SettingsPanel {
    pub(super) revealer: gtk::Revealer,
    card: gtk::Box,
    title: gtk::Label,
    back: gtk::Button,
    scroller: gtk::ScrolledWindow,
    page: Cell<PanelPage>,
    /// Block columns on the home page: three when the window is wide.
    columns: Cell<usize>,
    /// Opened straight at a section: Esc closes instead of going back.
    direct: Cell<bool>,
    effects: RefCell<Option<Controller<VideoFiltersDialog>>>,
    /// The home page's blocks by the page each opens, to come back to.
    blocks: RefCell<Vec<(PanelPage, glib::WeakRef<gtk::Button>)>>,
    /// The page Back is leaving, whose block takes the keyboard at home.
    back_from: Cell<Option<PanelPage>>,
    /// What had the keyboard when the panel opened.
    opener: glib::WeakRef<gtk::Widget>,
}

impl SettingsPanel {
    pub(super) fn new(sender: &ComponentSender<VideoShell>) -> Rc<Self> {
        let back =
            tooltip::icon_button("go-previous-symbolic", &i18n("Back"), &["flat", "circular"]);
        let title = gtk::Label::builder()
            .hexpand(true)
            .xalign(0.0)
            .css_classes(["heading"])
            .build();
        let top = gtk::Box::builder()
            .spacing(6)
            // As tall as with Back beside the title, on the home page too.
            .height_request(34)
            .margin_top(HEAD_INSET)
            .margin_start(HEAD_INSET)
            .margin_end(HEAD_INSET)
            .build();
        top.append(&back);
        // No close button: a click outside the card, the settings button
        // again or Esc closes it.
        top.append(&title);

        let (card, scroller, revealer) = side_card(&top, &[SETTINGS_PANEL]);
        card.update_property(&[gtk::accessible::Property::Label(&i18n("Main Menu"))]);
        revealer.set_margin_end(8);

        back.connect_clicked({
            let sender = sender.clone();
            move |_| {
                let _ = sender.input_sender().send(VideoShellInput::PanelBack);
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed({
            let sender = sender.clone();
            move |_, key, _, _| {
                if key == gtk::gdk::Key::Escape {
                    let _ = sender.input_sender().send(VideoShellInput::PanelEscape);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        });
        card.add_controller(keys);
        // The sections write a moment after a control moves: the header chip
        // catches up once the hand rests.
        let settle = big_gtk_kit::timer::OnceTimer::new();
        let touched = gtk::EventControllerLegacy::new();
        touched.set_propagation_phase(gtk::PropagationPhase::Capture);
        touched.connect_event({
            let sender = sender.clone();
            move |_, event| {
                use gtk::gdk::EventType;
                if matches!(
                    event.event_type(),
                    EventType::ButtonRelease
                        | EventType::KeyRelease
                        | EventType::TouchEnd
                        | EventType::Scroll
                ) {
                    let sender = sender.clone();
                    settle.arm(CHANGES_SETTLE, move || {
                        let _ = sender
                            .input_sender()
                            .send(VideoShellInput::RefreshAdjustments);
                    });
                }
                glib::Propagation::Proceed
            }
        });
        card.add_controller(touched);

        Rc::new_cyclic(|panel: &std::rc::Weak<Self>| {
            // Opening, the page takes the keyboard once the card has slid in.
            revealer.connect_child_revealed_notify({
                let panel = panel.clone();
                move |revealer| {
                    if revealer.is_child_revealed()
                        && let Some(panel) = panel.upgrade()
                    {
                        panel.focus_page();
                    }
                }
            });
            Self {
                revealer,
                card,
                title,
                back,
                scroller,
                page: Cell::new(PanelPage::Home),
                columns: Cell::new(2),
                direct: Cell::new(false),
                effects: RefCell::new(None),
                blocks: RefCell::default(),
                back_from: Cell::new(None),
                opener: glib::WeakRef::new(),
            }
        })
    }

    /// Give the keyboard to the page shown: the block of the section Back
    /// left, the first block at home (not "Back to Normal" above them), or
    /// else the page's first control.
    fn focus_page(&self) {
        let Some(page) = self.scroller.child() else {
            return;
        };
        let left = self.back_from.take();
        let block = {
            let blocks = self.blocks.borrow();
            blocks
                .iter()
                .find(|(page, _)| Some(*page) == left)
                .or_else(|| {
                    blocks
                        .first()
                        .filter(|_| self.page.get() == PanelPage::Home)
                })
                .and_then(|(_, block)| block.upgrade())
        };
        let chapter = big_gtk_kit::widget_tree::descendants(&page)
            .find(|widget| widget.has_css_class(CURRENT_CHAPTER));
        if let Some(target) = block.map(Cast::upcast).or(chapter) {
            target.grab_focus();
        } else {
            focus_first(&page);
        }
        let priority = gtk::AccessibleAnnouncementPriority::Medium;
        announce_from_window(&self.card, &self.title.label(), priority);
    }

    pub(super) fn is_open(&self) -> bool {
        self.revealer.reveals_child()
    }
}

/// The style class of every card beside the video: the settings panel and the
/// playlist.
pub(crate) const SETTINGS_PANEL: &str = "settings-panel";

/// The card beside the video that holds `widget`, if any.
pub(crate) fn panel_holding(widget: &gtk::Widget) -> Option<gtk::Widget> {
    std::iter::successors(Some(widget.clone()), gtk::Widget::parent)
        .find(|widget| widget.has_css_class(SETTINGS_PANEL))
}

/// A card over the video at the right edge: `top` over a scroller, in a
/// revealer that slides it in. The card hugs its content and scrolls only
/// when the room between the revealer's margins is too short for it.
pub(super) fn side_card(
    top: &gtk::Box,
    classes: &[&str],
) -> (gtk::Box, gtk::ScrolledWindow, gtk::Revealer) {
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .build();
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .css_classes(classes)
        .build();
    card.append(top);
    card.append(&scroller);
    let revealer = gtk::Revealer::builder()
        .halign(gtk::Align::End)
        .valign(gtk::Align::Fill)
        .transition_type(gtk::RevealerTransitionType::SlideLeft)
        .transition_duration(150)
        .child(&card)
        .build();
    // Closed by a vertical slide, the revealer keeps the card's width and the
    // whole height between its margins: taking clicks then, it would cover
    // what lies under it, such as the TV card's buttons.
    revealer
        .bind_property("reveal-child", &revealer, "can-target")
        .sync_create()
        .build();
    (card, scroller, revealer)
}

/// One home block: what it is, how it is set now, and whether that is a
/// change from normal (then a dot and bold text say so, not color alone).
struct Block {
    icon: &'static str,
    name: String,
    state: String,
    changed: bool,
    target: BlockTarget,
}

enum BlockTarget {
    Page(PanelPage),
    Action(&'static str),
}

/// The home block (by page) an adjustment belongs to.
fn page_of(adjustment: &Adjustment) -> Option<PanelPage> {
    match adjustment {
        Adjustment::SourceColors(_) => Some(PanelPage::Hdr),
        Adjustment::Picture(_) | Adjustment::Temperature(_) => Some(PanelPage::Picture),
        Adjustment::Zoom { .. }
        | Adjustment::Rotation(_)
        | Adjustment::Flip { .. }
        | Adjustment::Crop { .. } => Some(PanelPage::Framing),
        Adjustment::Sharpness(_)
        | Adjustment::SmoothGradients(_)
        | Adjustment::VideoEffects(_)
        | Adjustment::ImageEnhancement(_) => Some(PanelPage::Effects),
        _ => None,
    }
}

fn group(title: &str, description: Option<&str>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title(title).build();
    if let Some(description) = description {
        group.set_description(Some(description));
    }
    group
}

/// Focus the first control of `page` in reading order: the first focusable
/// widget that holds no other, as a list holds its rows. GTK's own Tab order
/// sorts by position, which a page not laid out yet does not have.
pub(crate) fn focus_first(page: &gtk::Widget) {
    let takes_focus = |widget: &gtk::Widget| widget.is_focusable() && widget.is_drawable();
    let _ = big_gtk_kit::widget_tree::descendants(page).find(|widget| {
        takes_focus(widget)
            && widget.is_sensitive()
            && !big_gtk_kit::widget_tree::descendants(widget).any(|inner| takes_focus(&inner))
            && (widget.has_focus() || widget.grab_focus())
    });
}

pub(super) fn page_box() -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_start(PAGE_INSET)
        .margin_end(PAGE_INSET)
        .margin_bottom(PAGE_INSET)
        .build()
}

fn layout_between_bars(
    overlay: &gtk::Overlay,
    header_revealer: &gtk::Revealer,
    controls_revealer: &gtk::Revealer,
    settings: &Settings,
) -> PanelLayout {
    // The header bar itself: in the gradient look its box also holds
    // 80 px of fade.
    let header = header_revealer
        .child()
        .and_then(|header| header.first_child())
        .map_or(0, |bar| bar.measure(gtk::Orientation::Vertical, -1).1);
    panel_layout(
        overlay.width(),
        overlay.height(),
        header,
        super::osd::controls_bar_height(controls_revealer, settings),
    )
}

/// Keep `panels`, children of `overlay`, in the room between the header and
/// the controls while they are open too: the controls grow a seek bar with
/// the first video, and a notice over the content makes the window shorter.
pub(super) fn keep_between_bars(
    overlay: &gtk::Overlay,
    panels: &[&gtk::Revealer],
    osd: &super::osd::OsdState,
    settings: &Settings,
) {
    let panels: Vec<_> = panels.iter().map(|panel| panel.downgrade()).collect();
    let (header, controls) = (
        osd.header_revealer.downgrade(),
        osd.controls_revealer.downgrade(),
    );
    let settings = settings.clone();
    overlay.connect_get_child_position(move |overlay, child| {
        if !panels
            .iter()
            .any(|panel| panel.upgrade().is_some_and(|panel| *child == panel))
        {
            return None;
        }
        let layout =
            layout_between_bars(overlay, &header.upgrade()?, &controls.upgrade()?, &settings);
        // The panel aligns itself inside, and gets at least what it asks for.
        let least = child.measure(gtk::Orientation::Vertical, -1).0;
        Some(gtk::gdk::Rectangle::new(
            0,
            layout.top,
            overlay.width(),
            (overlay.height() - layout.top - layout.bottom).max(least),
        ))
    });
}

impl VideoShell {
    /// Where the floating panels sit in the window at its current size.
    fn panel_layout_now(&self) -> PanelLayout {
        layout_between_bars(
            &self.main_overlay,
            &self.osd.header_revealer,
            &self.osd.controls_revealer,
            &self.settings,
        )
    }

    /// Open (or switch) the panel at `page`; `direct` when a shortcut, chip or
    /// menu asked for that section itself.
    pub(super) fn show_panel(
        &mut self,
        page: PanelPage,
        direct: bool,
        sender: &ComponentSender<Self>,
    ) {
        let mpv = self.mpv.borrow().clone();
        if mpv.is_none() && page.is_of_video() {
            self.report_missing_engine();
            return;
        }
        let panel = self.panel.clone();
        // Asked again for the page it shows (the TV button, a shortcut): it
        // closes, as a toggle does.
        if direct && panel.is_open() && panel.page.get() == page {
            self.close_panel(sender);
            return;
        }
        // The chip says what the home page's "Changed" lists.
        self.refresh_adjustments(sender);
        let (halign, valign) = page.corner();
        if !panel.is_open() || (panel.revealer.halign(), panel.card.valign()) != (halign, valign) {
            let layout = self.panel_layout_now();
            panel.columns.set(layout.columns);
            // The card hangs at the top of the room between header and controls
            // or rests on its bottom, never past it.
            panel.revealer.set_halign(halign);
            let on_left = halign == gtk::Align::Start;
            panel.revealer.set_margin_start(if on_left { 8 } else { 0 });
            panel.revealer.set_margin_end(if on_left { 0 } else { 8 });
            panel.card.set_valign(valign);
            panel.revealer.set_transition_type(match page {
                PanelPage::Tv => gtk::RevealerTransitionType::SlideUp,
                PanelPage::Recent => gtk::RevealerTransitionType::SlideRight,
                _ => gtk::RevealerTransitionType::SlideLeft,
            });
            if layout.compact {
                panel.card.add_css_class("compact");
            } else {
                panel.card.remove_css_class("compact");
            }
        }
        // One width for every page, so the card does not jump at Back.
        panel.card.set_width_request(self.panel_layout_now().width);
        let content = match (page, mpv.as_ref()) {
            (PanelPage::Home, mpv) => self.home_page(mpv.map(AsRef::as_ref), sender),
            (PanelPage::SleepTimer, _) => self.sleep_timer_page(sender),
            (PanelPage::Tv, _) => self.tv_page(),
            (PanelPage::Recent, _) => recent_page(panel.columns.get(), sender),
            (PanelPage::Hdr, Some(mpv)) => {
                media_adjust::build_hdr_section(mpv, &self.video_transform)
            }
            (PanelPage::Picture, Some(mpv)) => media_adjust::build_picture_section(
                mpv,
                super::dialogs::video_still(&self.main_overlay, super::dialogs::TILE_STILL),
            ),
            (PanelPage::Framing, Some(mpv)) => {
                media_adjust::build_framing_section(mpv, &self.video_transform)
            }
            (PanelPage::Effects, Some(mpv)) => self.effects_page(mpv),
            (PanelPage::Chapters, Some(mpv)) => chapters_page(mpv, sender),
            (_, None) => return,
        };
        if page != PanelPage::Effects {
            panel.effects.take();
        }
        // A page left while a level was moving must not leave the card aside.
        panel.card.remove_css_class("peek");
        let wrapper = page_box();
        wrapper.append(&content);
        panel.scroller.set_child(Some(&wrapper));
        panel.title.set_label(&page.title());
        // On the left Recent reads as the sidebars do, with their centered title.
        panel
            .title
            .set_xalign(if page == PanelPage::Recent { 0.5 } else { 0.0 });
        panel.back.set_visible(page.parent().is_some());
        // Without Back beside it, the title starts at the content's edge.
        panel.title.set_margin_start(if page.parent().is_some() {
            0
        } else {
            PAGE_INSET - HEAD_INSET
        });
        if !panel.is_open() {
            panel.direct.set(direct);
            panel.opener.set(
                self.main_overlay
                    .root()
                    .and_then(|root| root.focus())
                    .as_ref(),
            );
            self.osd.show_and_schedule_hide();
            panel.revealer.set_reveal_child(true);
        }
        panel.page.set(page);
        self.show_menu_expanded();
        panel.scroller.vadjustment().set_value(0.0);
        // A switch inside the open card moves the keyboard into the new page,
        // shown by now; on opening, the revealer does it once the card is in.
        if panel.revealer.is_child_revealed() {
            panel.focus_page();
        }
    }

    /// Tell assistive technology whether the main menu button's panel is
    /// open; the TV and Recent pages open from their own buttons.
    fn show_menu_expanded(&self) {
        let open = self.panel.is_open()
            && !matches!(self.panel.page.get(), PanelPage::Tv | PanelPage::Recent);
        if let Some(menu) = self.osd_buttons.menu() {
            menu.update_state(&[gtk::accessible::State::Expanded(Some(open))]);
        }
    }

    pub(super) fn close_panel(&mut self, sender: &ComponentSender<Self>) {
        if !self.panel.is_open() {
            return;
        }
        self.panel.revealer.set_reveal_child(false);
        self.show_menu_expanded();
        self.panel.scroller.set_child(None::<&gtk::Widget>);
        self.panel.effects.take();
        self.last_reset = None;
        self.refresh_adjustments(sender);
        // The keyboard goes back to the main menu button, or, for a section
        // opened on its own (a shortcut, the TV button), where it was.
        let menu = self
            .osd_buttons
            .menu()
            .filter(|_| !self.panel.direct.get())
            .filter(|menu| menu.grab_focus());
        if menu.is_none()
            && let Some(opener) = self.panel.opener.upgrade()
        {
            opener.grab_focus();
        }
    }

    /// Redraw the home page if it is showing (a reset or undo changed it).
    pub(super) fn refresh_panel_home(&mut self, sender: &ComponentSender<Self>) {
        if self.panel.is_open() && self.panel.page.get() == PanelPage::Home {
            self.show_panel(PanelPage::Home, false, sender);
        }
    }

    /// Read the adjustments again for a new file, and redraw the open page
    /// when it still shows what the last file had changed.
    pub(super) fn refresh_panel_of_file(&self) {
        let page = self.panel.page.get();
        let changed = self.adjustments.iter().any(|adjustment| {
            matches!(
                adjustment,
                Adjustment::SourceColors(_)
                    | Adjustment::Rotation(_)
                    | Adjustment::Flip { .. }
                    | Adjustment::Crop { .. }
            ) && page_of(adjustment) == Some(page)
        });
        super::send_to_shell(if changed && self.panel.is_open() {
            VideoShellInput::PanelNavigate(page)
        } else {
            VideoShellInput::RefreshAdjustments
        });
    }

    pub(super) fn panel_back(&mut self, escape: bool, sender: &ComponentSender<Self>) {
        let parent = self.panel.page.get().parent();
        match parent {
            Some(page) if !(escape && self.panel.direct.get()) => {
                self.panel.back_from.set(Some(self.panel.page.get()));
                self.show_panel(page, false, sender);
            }
            _ => self.close_panel(sender),
        }
    }

    pub(super) fn toggle_panel(&mut self, sender: &ComponentSender<Self>) {
        if self.panel.is_open() {
            self.close_panel(sender);
        } else {
            self.show_panel(PanelPage::Home, false, sender);
        }
    }

    /// The blocks of the open video, none without `mpv`, over the links to
    /// the player's own settings.
    fn home_page(&self, mpv: Option<&MpvBackend>, sender: &ComponentSender<Self>) -> gtk::Widget {
        let blocks = mpv.map_or_default(|mpv| self.video_blocks(mpv));
        let grid = gtk::Grid::builder()
            .column_spacing(8)
            .row_spacing(8)
            .column_homogeneous(true)
            .build();
        let mut pages = Vec::new();
        for (index, block) in blocks.into_iter().enumerate() {
            let columns = self.panel.columns.get();
            let column = i32::try_from(index % columns).unwrap_or(0);
            let row = i32::try_from(index / columns).unwrap_or(0);
            let page = match block.target {
                BlockTarget::Page(page) => Some(page),
                BlockTarget::Action(_) => None,
            };
            let button = block_button(block, sender);
            if let Some(page) = page {
                pages.push((page, button.downgrade()));
            }
            grid.attach(&button, column, row, 1, 1);
        }
        self.panel.blocks.replace(pages);

        let page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .build();
        // Not on the bar: this, the right-click menu and its key take a picture.
        if mpv.is_some() {
            let capture = gtk::Button::builder()
                .child(
                    &adw::ButtonContent::builder()
                        .icon_name("camera-photo-symbolic")
                        .label(i18n("Screenshot"))
                        .build(),
                )
                .build();
            let sender = sender.clone();
            capture.connect_clicked(move |_| {
                let _ = sender.input_sender().send(VideoShellInput::ClosePanel);
                let _ = sender.input_sender().send(VideoShellInput::Screenshot);
            });
            page.append(&capture);
        }
        page.append(&grid);
        if !self.adjustments.is_empty() {
            page.prepend(&Self::changes_group(&self.adjustments, sender));
        }
        if let Some(undone) = self.last_reset.clone() {
            let undo = gtk::Button::builder()
                .label(i18n("Undo"))
                .tooltip_text(i18n("Put back what was just set to normal"))
                .css_classes(["adjustment-reset"])
                .halign(gtk::Align::Center)
                .build();
            let sender = sender.clone();
            undo.connect_clicked(move |_| {
                let _ = sender
                    .input_sender()
                    .send(VideoShellInput::RestoreAdjustments(undone.clone()));
            });
            page.append(&undo);
        }

        // The player's own settings: one compact row of links, so the
        // video's blocks stay the first thing seen.
        let app = gtk::Grid::builder()
            .column_spacing(6)
            .row_spacing(6)
            .column_homogeneous(true)
            .build();
        let per_row = 3;
        for (index, (icon, label, action)) in [
            (
                "preferences-system-symbolic",
                i18n("Settings"),
                "win.preferences",
            ),
            (
                "input-keyboard-symbolic",
                i18n("Shortcuts"),
                "win.keyboard-shortcuts",
            ),
            ("help-about-symbolic", i18n("About"), "app.about"),
        ]
        .into_iter()
        .enumerate()
        {
            let content = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(4)
                .build();
            content.append(&gtk::Image::from_icon_name(icon));
            content.append(
                &gtk::Label::builder()
                    .label(&label)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .build(),
            );
            let link = gtk::Button::builder()
                .child(&content)
                .css_classes(["flat", "settings-link"])
                .build();
            big_gtk_kit::tooltip::name_control(&link, &label);
            let sender = sender.clone();
            link.connect_clicked(move |link| close_for(link, action, &sender));
            let column = i32::try_from(index % per_row).unwrap_or(0);
            let row = i32::try_from(index / per_row).unwrap_or(0);
            app.attach(&link, column, row, 1, 1);
        }
        page.append(&app);
        page.upcast()
    }

    /// The home page's blocks: each part of the video or its playback, and how
    /// it is set.
    fn video_blocks(&self, mpv: &MpvBackend) -> Vec<Block> {
        // What the chip counts, read by `show_panel` just before.
        let adjustments = &self.adjustments;
        let block = |icon, name: String, page| {
            let changes: Vec<&Adjustment> = adjustments
                .iter()
                .filter(|a| page_of(a) == Some(page))
                .collect();
            let (state, changed) = changes_summary(&changes)
                .map_or_else(|| (i18n("Normal"), false), |text| (text, true));
            Block {
                icon,
                name,
                state,
                changed,
                target: BlockTarget::Page(page),
            }
        };
        let hdr = block("weather-clear-symbolic", i18n("HDR"), PanelPage::Hdr);
        let hdr = Block {
            // Say which reading is in use even when it is the automatic one.
            state: if hdr.changed {
                hdr.state
            } else {
                media_adjust::source_color_names()[0].clone()
            },
            ..hdr
        };
        let mut blocks = vec![
            hdr,
            block(
                "image-x-generic-symbolic",
                i18n("Picture"),
                PanelPage::Picture,
            ),
            block(
                "zoom-in-symbolic",
                i18n("Zoom and Position"),
                PanelPage::Framing,
            ),
            block(
                "applications-graphics-symbolic",
                i18n("Effects and Filters"),
                PanelPage::Effects,
            ),
        ];
        let chapters = mpv.get_chapter_count();
        if chapters > 0 {
            blocks.push(Block {
                icon: "view-list-bullet-symbolic",
                name: i18n("Chapters"),
                state: i18n("{current} of {total}")
                    .replace("{current}", &(mpv.get_current_chapter() + 1).to_string())
                    .replace("{total}", &chapters.to_string()),
                changed: false,
                target: BlockTarget::Page(PanelPage::Chapters),
            });
        }
        let timer = self
            .sleep_timer
            .is_armed()
            .then(|| Adjustment::SleepTimer(self.sleep_timer.remaining_secs()));
        blocks.push(Block {
            icon: "alarm-symbolic",
            name: i18n("Stop After…"),
            state: timer
                .as_ref()
                .map_or_else(|| i18n("Off"), Adjustment::label),
            changed: timer.is_some(),
            target: BlockTarget::Page(PanelPage::SleepTimer),
        });
        if self
            .win_actions
            .lookup_action("ytdl-quality")
            .is_some_and(|action| action.is_enabled())
        {
            blocks.push(Block {
                icon: "network-wireless-symbolic",
                name: i18n("Online Quality"),
                state: i18n("Choose"),
                changed: false,
                target: BlockTarget::Action("win.ytdl-quality"),
            });
        }

        blocks.push(Block {
            icon: "dialog-information-symbolic",
            name: i18n("About This Video"),
            state: mpv
                .video_source_size()
                .map_or_else(String::new, |(width, height)| format!("{width} × {height}")),
            changed: false,
            target: BlockTarget::Action("win.media-info"),
        });
        blocks
    }

    /// "Changed": every adjustment by name; a row opens its section, its
    /// undo arrow undoes it, and "Back to Normal" in the heading undoes them
    /// all.
    fn changes_group(adjustments: &[Adjustment], sender: &ComponentSender<Self>) -> gtk::Widget {
        let changes = group(&i18n("Changed"), None);
        for adjustment in adjustments {
            let label = adjustment.label();
            let row = adw::ActionRow::builder().title(&label).build();
            if adjustment.is_kept() {
                row.set_subtitle(&i18n("Kept for every video"));
            }
            if let Some(action) = adjustment.section_action() {
                row.set_activatable(true);
                big_gtk_kit::list::offer_activation(&row);
                row.connect_activated(move |row| {
                    let _ = row.activate_action(action, None);
                });
            }
            let undo = tooltip::icon_button(
                "edit-undo-symbolic",
                &i18n("Back to Normal"),
                &["flat", "circular"],
            );
            undo.set_valign(gtk::Align::Center);
            undo.update_property(&[gtk::accessible::Property::Label(
                &i18n("Undo: {setting}").replace("{setting}", &label),
            )]);
            let sender = sender.clone();
            let adjustment = adjustment.clone();
            undo.connect_clicked(move |_| {
                let _ = sender.input_sender().send(match &adjustment {
                    Adjustment::SleepTimer(_) => VideoShellInput::SleepTimerCancel,
                    other => VideoShellInput::ResetAdjustments(vec![other.clone()]),
                });
            });
            row.add_suffix(&undo);
            changes.add(&row);
        }
        if adjustments
            .iter()
            .any(|a| !matches!(a, Adjustment::SleepTimer(_)))
        {
            let reset = gtk::Button::builder()
                .label(i18n("Back to Normal"))
                .tooltip_text(i18n("Undo every change to the picture and sound"))
                .css_classes(["flat"])
                .valign(gtk::Align::Center)
                .build();
            let sender = sender.clone();
            reset.connect_clicked(move |_| {
                let _ = sender
                    .input_sender()
                    .send(VideoShellInput::ResetAllAdjustments);
            });
            changes.set_header_suffix(Some(&reset));
        }
        changes.upcast()
    }

    fn effects_page(&self, mpv: &Arc<MpvBackend>) -> gtk::Widget {
        let controller = VideoFiltersDialog::builder()
            .launch(VideoFiltersDialogInit {
                mpv: Arc::clone(mpv),
                settings: self.settings.clone(),
            })
            .detach();
        let widget: gtk::Widget = controller.widget().clone().upcast();
        self.panel.effects.replace(Some(controller));
        widget
    }

    fn sleep_timer_page(&self, sender: &ComponentSender<Self>) -> gtk::Widget {
        let cancel = sender.clone();
        let start = sender.clone();
        let close = sender.clone();
        big_media_runtime::sleep_timer::sleep_timer_page(
            &self.sleep_timer,
            &self.settings,
            big_media_runtime::sleep_timer::SleepTimerArt {
                active: Some(gtk::Image::from_icon_name("alarm-symbolic").upcast()),
                setup: [None, None, None],
                icon_sizes: (64, 64),
            },
            &self.panel.card,
            move || {
                let _ = cancel
                    .input_sender()
                    .send(VideoShellInput::SleepTimerCancel);
            },
            move |minutes, action| {
                let _ = start
                    .input_sender()
                    .send(VideoShellInput::SleepTimerStart { minutes, action });
            },
            move || {
                let _ = close.input_sender().send(VideoShellInput::ClosePanel);
            },
        )
        .upcast()
    }
}

fn block_button(block: Block, sender: &ComponentSender<VideoShell>) -> gtk::Button {
    let content = gtk::Box::builder().spacing(10).build();
    content.append(
        &gtk::Image::builder()
            .icon_name(block.icon)
            .pixel_size(22)
            .valign(gtk::Align::Center)
            .build(),
    );
    let texts = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .valign(gtk::Align::Center)
        .build();
    content.append(&texts);
    texts.append(
        &gtk::Label::builder()
            .label(&block.name)
            .xalign(0.0)
            .css_classes(["heading"])
            .build(),
    );
    let state = if block.changed {
        format!("● {}", block.state)
    } else {
        block.state.clone()
    };
    let state_label = gtk::Label::builder()
        .label(&state)
        .xalign(0.0)
        .wrap(true)
        .lines(2)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["block-state"])
        .build();
    if block.changed {
        state_label.add_css_class("block-changed");
    }
    texts.append(&state_label);
    let button = gtk::Button::builder()
        .child(&content)
        .css_classes(["settings-block"])
        .build();
    button.update_property(&[gtk::accessible::Property::Label(&format!(
        "{}: {}",
        block.name, block.state
    ))]);
    let sender = sender.clone();
    match block.target {
        BlockTarget::Page(page) => {
            button.connect_clicked(move |_| {
                let _ = sender
                    .input_sender()
                    .send(VideoShellInput::PanelNavigate(page));
            });
        }
        BlockTarget::Action(action) => {
            button.connect_clicked(move |button| close_for(button, action, &sender));
        }
    }
    button
}

/// Close the panel that holds `button`, and then activate `action`: the dialog it
/// opens gives the focus back to what has it by then.
fn close_for(button: &gtk::Button, action: &'static str, sender: &ComponentSender<VideoShell>) {
    let _ = sender.input_sender().send(VideoShellInput::ClosePanel);
    if let Some(card) = panel_holding(button.upcast_ref()) {
        glib::idle_add_local_once(move || {
            let _ = card.activate_action(action, None);
        });
    }
}

/// The style class of the row of the chapter that plays.
const CURRENT_CHAPTER: &str = "current-chapter";
const CHAPTER_ICON: &str = "chapter-icon";

fn chapters_page(mpv: &MpvBackend, sender: &ComponentSender<VideoShell>) -> gtk::Widget {
    let chapters = group(&i18n("Jump to a Chapter"), None);
    let current = mpv.get_current_chapter();
    let marked = Rc::new(glib::WeakRef::<adw::ActionRow>::new());
    for (index, (time, title)) in (0_i64..).zip(mpv.chapters()) {
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&title))
            .subtitle(big_media_components::time::playback_time(time))
            .activatable(true)
            .build();
        row.add_prefix(
            &gtk::Image::builder()
                .icon_name("media-playback-start-symbolic")
                .css_classes([CHAPTER_ICON])
                .opacity(0.0)
                .accessible_role(gtk::AccessibleRole::Presentation)
                .build(),
        );
        let sender = sender.clone();
        big_gtk_kit::list::offer_activation(&row);
        if index == current {
            mark_chapter(&row, true);
            marked.set(Some(&row));
        }
        // Marked in place: a page built again would lose the row's focus.
        let marked = marked.clone();
        row.connect_activated(move |row| {
            let _ = sender
                .input_sender()
                .send(VideoShellInput::SetChapter(index));
            if let Some(previous) = marked.upgrade() {
                mark_chapter(&previous, false);
            }
            mark_chapter(row, true);
            marked.set(Some(row));
        });
        chapters.add(&row);
    }
    chapters.upcast()
}

/// Say on a chapter's `row`, to the eye and in its name, whether it plays.
fn mark_chapter(row: &adw::ActionRow, playing: bool) {
    let icon = big_gtk_kit::widget_tree::descendants(row.upcast_ref::<gtk::Widget>())
        .find(|widget| widget.has_css_class(CHAPTER_ICON));
    if let Some(icon) = icon {
        icon.set_opacity(if playing { 1.0 } else { 0.0 });
    }
    let title = gtk::pango::parse_markup(&row.title(), '\0')
        .map_or_else(|_| row.title(), |(_, title, _)| title);
    row.reset_relation(gtk::AccessibleRelation::LabelledBy);
    if playing {
        row.add_css_class(CURRENT_CHAPTER);
        row.update_property(&[gtk::accessible::Property::Label(&format!(
            "{title}, {}",
            i18n("Playing")
        ))]);
    } else {
        row.remove_css_class(CURRENT_CHAPTER);
        row.update_property(&[gtk::accessible::Property::Label(&title)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_window_keeps_card_narrow() {
        let layout = panel_layout(1920, 1080, 46, 110);
        assert_eq!((layout.columns, layout.width, layout.top), (2, 440, 50));
        assert_eq!(layout.bottom, 116);
        assert!(!layout.compact);
    }

    #[test]
    fn short_window_keeps_the_controls_clear() {
        let layout = panel_layout(640, 400, 46, 110);
        assert_eq!((layout.top, layout.bottom), (50, 116));
        assert!(layout.compact);
    }

    #[test]
    fn narrow_windows_drop_columns() {
        assert_eq!(panel_layout(800, 600, 46, 110).columns, 2);
        assert_eq!(panel_layout(520, 600, 46, 110).width, 504);
        assert_eq!(panel_layout(360, 600, 46, 110).columns, 1);
    }
}
