//! The bars over the video: when they show, and what keeps them there.

use big_gtk_kit::immersion::BigMediaImmersionController;

use super::*;

pub(super) struct OsdState {
    /// Top OSD revealer (header bar). Revealed/hidden together with `controls`.
    pub(super) header_revealer: gtk::Revealer,
    /// Bottom OSD revealer (transport/controls bar).
    pub(super) controls_revealer: gtk::Revealer,
    /// Shared media chrome immersion controller: owns timer, cursor hiding,
    /// revealer updates, and popover guards for media shells.
    immersion: Rc<BigMediaImmersionController>,
    /// True while playback is paused: keep the OSD shown.
    pub(super) is_paused: Cell<bool>,
    /// True while the welcome screen is up (nothing loaded): never auto-hide.
    pub(super) is_welcome_visible: Cell<bool>,
    /// True on the cutting screen, whose controls the OSD holds.
    is_pinned: Rc<Cell<bool>>,
    /// A pointer button or touch is down over the video or the OSD: a press,
    /// a seek-bar drag.
    pub(super) button_held: Cell<bool>,
    /// Header/controls menus: one open keeps the OSD up, and lets
    /// [`Self::hide_on_focus_out`] tell a real alt-tab from the pseudo
    /// focus-out a menu's own grab triggers.
    menu_popovers: Vec<gtk::Popover>,
    /// The volume, speed and voice popovers: the pointer or the keyboard
    /// keeps one open, and the OSD it hangs from stays with it.
    hover_popovers: Vec<gtk::Popover>,
}

impl OsdState {
    pub(super) fn new(
        main_overlay: &gtk::Overlay,
        header_revealer: &gtk::Revealer,
        controls_revealer: &gtk::Revealer,
        header_popovers: Vec<gtk::Popover>,
        controls_menu_popovers: Vec<gtk::Popover>,
        hover_popovers: Vec<gtk::Popover>,
        is_welcome_visible: bool,
        is_pinned: Rc<Cell<bool>>,
    ) -> Rc<Self> {
        let immersion = BigMediaImmersionController::new(main_overlay);
        immersion.set_idle_timeout(Duration::from_millis(OSD_HIDE_DELAY_MS));
        immersion.set_hide_cursor_when_idle(true);
        immersion.register_revealer(header_revealer);
        immersion.register_revealer(controls_revealer);
        let menu_popovers: Vec<gtk::Popover> = header_popovers
            .into_iter()
            .chain(controls_menu_popovers)
            .collect();
        for popover in &menu_popovers {
            immersion.register_popover_hide_guard(popover);
        }

        let state = Rc::new(Self {
            header_revealer: header_revealer.clone(),
            controls_revealer: controls_revealer.clone(),
            immersion,
            is_paused: Cell::new(false),
            is_welcome_visible: Cell::new(is_welcome_visible),
            is_pinned,
            button_held: Cell::new(false),
            menu_popovers,
            hover_popovers,
        });
        let state_weak = Rc::downgrade(&state);
        state.immersion.register_hide_guard(move || {
            state_weak
                .upgrade()
                .is_some_and(|state| state.should_keep_visible())
        });
        for popover in &state.hover_popovers {
            // The fade starts when the popover closes, unless the window lost
            // focus, which collapses the OSD itself.
            popover.connect_closed({
                let state = Rc::downgrade(&state);
                move |popover| {
                    let window_active = popover
                        .root()
                        .and_downcast::<gtk::Window>()
                        .is_some_and(|window| window.is_active());
                    if window_active && let Some(state) = state.upgrade() {
                        state.show_and_schedule_hide();
                    }
                }
            });
            let popover = popover.downgrade();
            state
                .immersion
                .register_hide_guard(move || popover.upgrade().is_some_and(|p| p.is_visible()));
        }
        state
    }

    /// Keep the header and controls shown while `pinned` says so.
    pub(super) fn keep_shown_while(&self, pinned: impl Fn() -> bool + 'static) {
        self.immersion.register_hide_guard(pinned);
    }

    /// Collapse the OSD when the window loses focus (alt-tab away). Bypasses the
    /// paused guard (a paused video still loses its overlay on focus-out, like
    /// other players) but keeps the welcome and the cutting screen up.
    pub(super) fn hide_on_focus_out(&self) {
        // Opening a header menu (hamburger / open) grabs input, which the window
        // reports as a focus-out. Don't tear down the OSD then: that would also
        // hide the menu itself (a child of the header revealer). A real alt-tab
        // happens with every menu closed, so this only skips the false positive.
        if self.is_welcome_visible.get() || self.is_pinned.get() || self.any_menu_open() {
            return;
        }
        // Left open, a hover popover would pin the OSD again on return.
        for popover in &self.hover_popovers {
            popover.popdown();
        }
        self.immersion.hide_now();
    }

    /// Reveal the OSD now and (re)arm the auto-hide timer. Never arms the timer
    /// while the welcome screen is up.
    pub(super) fn show_and_schedule_hide(self: &Rc<Self>) {
        self.immersion.show_and_schedule_hide();
    }

    fn any_menu_open(&self) -> bool {
        self.menu_popovers
            .iter()
            .any(gtk::prelude::WidgetExt::is_visible)
    }

    /// While true the idle-hide timer is never armed; the immersion controller
    /// keeps the OSD for an open menu.
    fn should_keep_visible(&self) -> bool {
        self.is_welcome_visible.get()
            || self.is_paused.get()
            || self.is_pinned.get()
            || self.button_held.get()
    }
}

/// The controls bar's height without the gradient look's fade above it.
pub(super) fn controls_bar_height(controls_revealer: &gtk::Revealer, settings: &Settings) -> i32 {
    let natural = controls_revealer
        .child()
        .map_or(0, |child| child.measure(gtk::Orientation::Vertical, -1).1);
    natural - crate::video::ui::appearance::fade_height(settings)
}

/// The header bar's height: in the gradient look its box also holds the fade.
pub(super) fn header_bar_height(header_revealer: &gtk::Revealer) -> i32 {
    header_revealer
        .child()
        .and_then(|header| header.first_child())
        .map_or(0, |bar| bar.measure(gtk::Orientation::Vertical, -1).1)
}
