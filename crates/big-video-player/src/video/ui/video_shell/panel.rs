//! The settings panel: one translucent card at the button that opens it,
//! between the header and the controls, in place of a menu of separate dialogs. Its first page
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

mod chapters;
mod home;

use big_gtk_kit::tooltip;
use big_relm4_components::feedback::announce::announce_from_window;

use super::*;

mod recent;
use self::chapters::CURRENT_CHAPTER;
use self::chapters::chapters_page;
use recent::recent_page;
pub(super) use recent::{CardDetail, offer_removal, recent_card};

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
            Self::Tv => i18n("Watch on TV"),
            Self::Recent => i18n("Recent Files"),
        }
    }

    /// The button that opens the page, by its id in the Buttons preferences.
    /// Recent opens from the start screen.
    fn button(self) -> Option<&'static str> {
        match self {
            Self::Tv => Some("tv"),
            Self::Recent => None,
            _ => Some("menu"),
        }
    }

    /// The card's (horizontal, vertical) corner while its button is not shown.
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
/// Between the card and the window's edge.
const EDGE_GAP: i32 = 8;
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
    let room = width - 2 * EDGE_GAP;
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

/// The part of a window `width` pixels wide, as (left, width), at whose end a
/// card stands centered on `button`, as far as the edges let it.
fn span_to_button(width: i32, card: i32, button: i32, rtl: bool) -> (i32, i32) {
    let widest = card + 2 * EDGE_GAP;
    let past = button - widest / 2;
    if rtl {
        let left = past.clamp(0, (width - widest).max(0));
        (left, width - left)
    } else {
        (0, (past + widest).clamp(widest.min(width), width))
    }
}

pub(super) struct SettingsPanel {
    pub(super) revealer: gtk::Revealer,
    card: gtk::Box,
    title: gtk::Label,
    back: gtk::Button,
    scroller: gtk::ScrolledWindow,
    page: Cell<PanelPage>,
    /// Block columns on the home page: one in a narrow window, else two.
    columns: Cell<usize>,
    /// Opened straight at a section: Esc closes instead of going back.
    direct: Cell<bool>,
    /// The home page's blocks by the page each opens, to come back to.
    blocks: RefCell<Vec<(PanelPage, glib::WeakRef<gtk::Button>)>>,
    /// The page Back is leaving, whose block takes the keyboard at home.
    back_from: Cell<Option<PanelPage>>,
    /// What had the keyboard when the panel opened.
    opener: glib::WeakRef<gtk::Widget>,
    /// The button the card stands at, while that is shown.
    button: glib::WeakRef<gtk::Widget>,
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
        revealer.set_margin_end(EDGE_GAP);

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
                blocks: RefCell::default(),
                back_from: Cell::new(None),
                opener: glib::WeakRef::new(),
                button: glib::WeakRef::new(),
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
    panel_layout(
        overlay.width(),
        overlay.height(),
        super::osd::header_bar_height(header_revealer),
        super::osd::controls_bar_height(controls_revealer, settings),
    )
}

/// Keep the settings `panel` and the `playlist`, children of `overlay`, in the
/// room between the header and the controls while they are open too: the
/// controls grow a seek bar with the first video, and a notice over the content
/// makes the window shorter. The settings panel follows its button.
pub(super) fn keep_between_bars(
    overlay: &gtk::Overlay,
    panel: &Rc<SettingsPanel>,
    playlist: &gtk::Revealer,
    osd: &super::osd::OsdState,
    settings: &Settings,
) {
    let (panel, playlist) = (Rc::downgrade(panel), playlist.downgrade());
    let (header, controls) = (
        osd.header_revealer.downgrade(),
        osd.controls_revealer.downgrade(),
    );
    let settings = settings.clone();
    overlay.connect_get_child_position(move |overlay, child| {
        let panel = panel.upgrade().filter(|panel| *child == panel.revealer);
        if panel.is_none() && playlist.upgrade().is_none_or(|list| *child != list) {
            return None;
        }
        let layout =
            layout_between_bars(overlay, &header.upgrade()?, &controls.upgrade()?, &settings);
        // The panel aligns itself inside, and gets at least what it asks for.
        let least = child.measure(gtk::Orientation::Vertical, -1).0;
        let button = panel
            .and_then(|panel| panel.button.upgrade())
            .and_then(|button| button.compute_bounds(overlay))
            .map(|bounds| bounds.center().x() as i32);
        let rtl = overlay.direction() == gtk::TextDirection::Rtl;
        let (left, width) = button.map_or((0, overlay.width()), |button| {
            span_to_button(overlay.width(), layout.width, button, rtl)
        });
        Some(gtk::gdk::Rectangle::new(
            left,
            layout.top,
            width,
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
            self.close_panel();
            return;
        }
        // The chip says what the home page's "Changed" lists.
        self.refresh_adjustments();
        let layout = self.panel_layout_now();
        let (halign, corner) = page.corner();
        let button = page
            .button()
            .and_then(|id| self.osd_buttons.shown(id))
            .inspect(|button| panel.button.set(Some(button)));
        if button.is_none() {
            panel.button.set(None);
        }
        let valign = match button {
            Some(button) if button.is_ancestor(&self.osd.controls_revealer) => gtk::Align::End,
            Some(_) => gtk::Align::Start,
            None => corner,
        };
        if !panel.is_open() || (panel.revealer.halign(), panel.card.valign()) != (halign, valign) {
            panel.columns.set(layout.columns);
            // The card hangs at the top of the room between header and controls
            // or rests on its bottom, never past it.
            panel.revealer.set_halign(halign);
            let on_left = halign == gtk::Align::Start;
            panel
                .revealer
                .set_margin_start(if on_left { EDGE_GAP } else { 0 });
            panel
                .revealer
                .set_margin_end(if on_left { 0 } else { EDGE_GAP });
            panel.card.set_valign(valign);
            panel.revealer.set_transition_type(if on_left {
                gtk::RevealerTransitionType::SlideRight
            } else if valign == gtk::Align::End {
                gtk::RevealerTransitionType::SlideUp
            } else {
                gtk::RevealerTransitionType::SlideLeft
            });
            if layout.compact {
                panel.card.add_css_class("compact");
            } else {
                panel.card.remove_css_class("compact");
            }
        }
        // One width for every page, so the card does not jump at Back.
        panel.card.set_width_request(layout.width);
        let content = match (page, mpv.as_ref()) {
            (PanelPage::Home, mpv) => self.home_page(mpv.map(AsRef::as_ref), sender),
            (PanelPage::SleepTimer, _) => self.sleep_timer_page(sender),
            (PanelPage::Tv, _) => self.tv_page(),
            (PanelPage::Recent, _) => recent_page(&self.settings, sender),
            (PanelPage::Hdr, Some(mpv)) => {
                media_adjust::build_hdr_section(mpv, &self.video_transform)
            }
            (PanelPage::Picture, Some(mpv)) => media_adjust::build_picture_section(
                mpv,
                super::dialogs::video_still(&self.main_overlay, super::dialogs::TILE_STILL),
            ),
            (PanelPage::Framing, Some(mpv)) => {
                let changed: Rc<dyn Fn()> =
                    Rc::new(|| super::send_to_shell(VideoShellInput::RefreshAdjustments));
                media_adjust::build_framing_section(mpv, &self.video_transform, &changed)
            }
            (PanelPage::Effects, Some(mpv)) => {
                crate::video::ui::filters::effects_page(mpv, &self.settings).upcast()
            }
            (PanelPage::Chapters, Some(mpv)) => chapters_page(mpv, sender),
            (_, None) => return,
        };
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

    pub(super) fn close_panel(&mut self) {
        if !self.panel.is_open() {
            return;
        }
        self.panel.revealer.set_reveal_child(false);
        self.show_menu_expanded();
        self.panel.scroller.set_child(None::<&gtk::Widget>);
        self.last_reset = None;
        self.refresh_adjustments();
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
    /// when what it shows belongs to one file.
    pub(super) fn refresh_panel_of_file(&self) {
        let page = match self.panel.page.get() {
            page @ (PanelPage::Hdr | PanelPage::Framing) => Some(page),
            PanelPage::Chapters => {
                let mpv = self.mpv.borrow();
                let chapters = mpv.as_ref().map_or(0, |mpv| mpv.get_chapter_count());
                Some(if chapters > 0 {
                    PanelPage::Chapters
                } else {
                    PanelPage::Home
                })
            }
            _ => None,
        };
        super::send_to_shell(match page.filter(|_| self.panel.is_open()) {
            Some(page) => VideoShellInput::PanelNavigate(page),
            None => VideoShellInput::RefreshAdjustments,
        });
    }

    pub(super) fn panel_back(&mut self, escape: bool, sender: &ComponentSender<Self>) {
        let parent = self.panel.page.get().parent();
        match parent {
            Some(page) if !(escape && self.panel.direct.get()) => {
                self.panel.back_from.set(Some(self.panel.page.get()));
                self.show_panel(page, false, sender);
            }
            _ => self.close_panel(),
        }
    }

    pub(super) fn toggle_panel(&mut self, sender: &ComponentSender<Self>) {
        if self.panel.is_open() {
            self.close_panel();
        } else {
            self.show_panel(PanelPage::Home, false, sender);
        }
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
    fn card_stands_at_its_button() {
        // 440 wide with 8 around it, centered on 1492 of 2560.
        assert_eq!(span_to_button(2560, 440, 1492, false), (0, 1720));
        assert_eq!(span_to_button(2560, 440, 1068, true), (840, 1720));
        // Near an edge it stops there.
        assert_eq!(span_to_button(1100, 440, 1045, false), (0, 1100));
        assert_eq!(span_to_button(1100, 440, 40, false), (0, 456));
        assert_eq!(span_to_button(1100, 440, 55, true), (0, 1100));
        assert_eq!(span_to_button(1100, 440, 1060, true), (644, 456));
        assert_eq!(span_to_button(300, 284, 150, false), (0, 300));
    }

    #[test]
    fn short_window_keeps_controls_clear() {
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
