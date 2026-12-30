// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! What the windows of the two players share: a floating `AdwHeaderBar` with its
//! own window controls, a bottom bar, and the banner that tells the person
//! something.
//!
//! The player owns the `gtk::Overlay` and its media surface: an
//! `AdwToolbarView` around the video player's `GtkGraphicsOffload` subsurface
//! would present it at about 1 fps. Auto-hide is driven by
//! `big_gtk_kit::immersion::BigMediaImmersionController`.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use big_gtk_kit::timer::OnceTimer;
use relm4::gtk;

/// Add `layer` over what `overlay` holds, out of its size request. A media
/// surface is clipped to the overlay (`clip`); floating UI is not.
pub fn add_media_layer(overlay: &gtk::Overlay, layer: &impl IsA<gtk::Widget>, clip: bool) {
    overlay.add_overlay(layer);
    overlay.set_clip_overlay(layer, clip);
    overlay.set_measure_overlay(layer, false);
}

/// Create the shared media root: a vertical box the shell mounts its content
/// (and its [`MediaNotice`]) into.
#[must_use]
pub fn create_media_root() -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.set_hexpand(true);
    root.set_vexpand(true);
    root
}

/// A message for the person in a banner that takes its own row in the layout:
/// it moves the content aside instead of covering it. One at a time; asking
/// again for the one already up changes nothing. It stays until closed,
/// replaced or withdrawn by its owner: a row that went away by itself would move
/// the controls under the pointer.
#[derive(Clone)]
pub struct MediaNotice {
    banner: adw::Banner,
    action: Rc<RefCell<Option<Box<dyn FnOnce()>>>>,
    leaving: OnceTimer,
}

/// Long enough to read a notice that need not stay.
const READING_SECONDS: u32 = 10;

impl Default for MediaNotice {
    fn default() -> Self {
        Self::new()
    }
}

impl MediaNotice {
    /// A hidden notice; nothing shows until [`Self::show`] or [`Self::show_action`].
    #[must_use]
    pub fn new() -> Self {
        let notice = Self {
            banner: plain_banner(),
            action: Rc::default(),
            leaving: OnceTimer::new(),
        };
        let action = notice.action.clone();
        notice.banner.connect_button_clicked(move |banner| {
            banner.set_revealed(false);
            if let Some(action) = action.borrow_mut().take() {
                action();
            }
        });
        notice
    }

    /// The banner, to place where the shell wants its messages.
    #[must_use]
    pub fn widget(&self) -> &adw::Banner {
        &self.banner
    }

    /// Show `message` with a button that closes it.
    pub fn show(&self, message: &str) {
        self.present(message, &crate::i18n::t("Close"), None);
    }

    /// Show `message` with a button that does `action`, closing it.
    pub fn show_action(&self, message: &str, label: &str, action: impl FnOnce() + 'static) {
        self.present(message, label, Some(Box::new(action)));
    }

    /// Hide the notice if it still shows `message`: what it announced ended.
    pub fn withdraw(&self, message: &str) {
        if self.banner.title() == message {
            self.banner.set_revealed(false);
        }
    }

    /// Hide the notice in some seconds if it still shows `message`: it matters
    /// no more, but may have appeared just now.
    pub fn withdraw_soon(&self, message: &str) {
        if !self.banner.is_revealed() || self.banner.title() != message {
            return;
        }
        let banner = self.banner.downgrade();
        self.leaving.arm_seconds(READING_SECONDS, move || {
            if let Some(banner) = banner.upgrade() {
                banner.set_revealed(false);
            }
        });
    }

    fn present(&self, message: &str, label: &str, action: Option<Box<dyn FnOnce()>>) {
        self.leaving.cancel();
        *self.action.borrow_mut() = action;
        if !(self.banner.is_revealed() && self.banner.title() == message) {
            self.banner.set_title(message);
            self.banner.set_revealed(true);
        }
        self.banner.set_button_label(Some(label));
    }
}

/// A hidden banner whose title is plain text the person can select and copy.
/// `AdwBanner` reads its title as Pango markup, so an error or a file name
/// with `&` or `<` in it would show nothing; it has no property for a
/// selectable title, which is the one label outside its button.
#[must_use]
pub fn plain_banner() -> adw::Banner {
    #[expect(clippy::disallowed_methods, reason = "the owner of plain-text banners")]
    let banner = adw::Banner::builder()
        .use_markup(false)
        .revealed(false)
        .build();
    if let Some(title) = label_outside_buttons(banner.upcast_ref()) {
        title.set_selectable(true);
    }
    banner
}

fn label_outside_buttons(widget: &gtk::Widget) -> Option<gtk::Label> {
    for current in big_gtk_kit::widget_tree::children(widget) {
        if let Some(label) = current.downcast_ref::<gtk::Label>() {
            return Some(label.clone());
        }
        if !current.is::<gtk::Button>()
            && let Some(label) = label_outside_buttons(&current)
        {
            return Some(label);
        }
    }
    None
}

const WINDOW_MAXIMIZE_ICON: &str = "window-maximize-symbolic";
const WINDOW_RESTORE_ICON: &str = "window-restore-symbolic";
const WINDOW_CONTROL_CLASS: &str = "big-media-window-control";

/// Flat, frameless icon button for a floating-header window control.
fn media_window_control_button(icon_name: &str) -> gtk::Button {
    gtk::Button::builder()
        .child(&gtk::Image::from_icon_name(icon_name))
        .css_classes([WINDOW_CONTROL_CLASS])
        .has_frame(false)
        .valign(gtk::Align::Center)
        .build()
}

/// The top-level `gtk::Window` hosting a control button, if realized.
fn window_for_control(control: &gtk::Button) -> Option<gtk::Window> {
    control.root()?.downcast::<gtk::Window>().ok()
}

/// The maximize and the restore names of the maximize/restore button, once the
/// app has given them.
type MaximizeRestoreLabels = Rc<RefCell<Option<(String, String)>>>;

/// Maximized or fullscreen: the maximize button then offers to restore.
fn is_enlarged(window: &gtk::Window) -> bool {
    window.is_maximized() || window.is_fullscreen()
}

/// Match the maximize/restore glyph, tooltip and accessible name to whether
/// the window is enlarged.
fn update_maximize_restore_button(
    button: &gtk::Button,
    enlarged: bool,
    labels: &MaximizeRestoreLabels,
) {
    if let Some(image) = button.child().and_downcast::<gtk::Image>() {
        image.set_icon_name(Some(if enlarged {
            WINDOW_RESTORE_ICON
        } else {
            WINDOW_MAXIMIZE_ICON
        }));
    }
    if let Some((maximize, restore)) = &*labels.borrow() {
        let label = if enlarged { restore } else { maximize };
        big_gtk_kit::tooltip::name_control(button, label);
    }
}

/// Shared floating chrome (top `AdwHeaderBar` + bottom bar, each in a `Revealer`)
/// for media-viewer apps. Build it, fill the header slots and the bottom child,
/// then install each bar into the app's `gtk::Overlay` after the media
/// surfaces, so that it stacks on top.
#[derive(Debug, Clone)]
pub struct BigMediaChrome {
    header: adw::HeaderBar,
    header_revealer: gtk::Revealer,
    bottom_revealer: gtk::Revealer,
    window_controls: gtk::Box,
    minimize_button: gtk::Button,
    maximize_restore_button: gtk::Button,
    maximize_restore_labels: MaximizeRestoreLabels,
    close_button: gtk::Button,
}

impl BigMediaChrome {
    /// Build the chrome. `reveal_initially` controls whether the bars start
    /// shown (e.g. `false` for a welcome/background state with no media yet).
    #[must_use]
    pub fn new(menu_button: &impl IsA<gtk::Widget>, reveal_initially: bool) -> Self {
        let header =
            big_relm4_components::layout::window_handle::header_bar(adw::HeaderBar::builder());
        header.set_show_start_title_buttons(false);
        header.set_show_end_title_buttons(false);
        // Custom window controls: the OSD header floats over edge-to-edge video,
        // so it can't use the compositor's native title buttons (disabled above).
        // Draw our own min/maximize-restore/close wired to the window, hidden
        // until an app opts in via `show_end_window_controls`.
        let minimize_button = media_window_control_button("window-minimize-symbolic");
        minimize_button.connect_clicked(|button| {
            if let Some(window) = window_for_control(button) {
                window.minimize();
            }
        });
        let close_button = media_window_control_button("window-close-symbolic");
        close_button.connect_clicked(|button| {
            if let Some(window) = window_for_control(button) {
                window.close();
            }
        });
        let maximize_restore_button = media_window_control_button(WINDOW_MAXIMIZE_ICON);
        let maximize_restore_labels = MaximizeRestoreLabels::default();
        maximize_restore_button.connect_root_notify({
            let labels = maximize_restore_labels.clone();
            let others = [&minimize_button, &close_button].map(ObjectExt::downgrade);
            move |button| {
                let Some(window) = window_for_control(button) else {
                    return;
                };
                update_maximize_restore_button(button, is_enlarged(&window), &labels);
                // Over a whole screen the way back is enough.
                for other in &others {
                    if let Some(other) = other.upgrade() {
                        window
                            .bind_property("fullscreened", &other, "visible")
                            .invert_boolean()
                            .sync_create()
                            .build();
                    }
                }
                for property in ["maximized", "fullscreened"] {
                    let button = button.downgrade();
                    let labels = labels.clone();
                    window.connect_notify_local(Some(property), move |window, _| {
                        if let Some(button) = button.upgrade() {
                            update_maximize_restore_button(&button, is_enlarged(window), &labels);
                        }
                    });
                }
            }
        });
        // In fullscreen the button restores: it leaves fullscreen first.
        maximize_restore_button.connect_clicked(|button| {
            let Some(window) = window_for_control(button) else {
                return;
            };
            if window.is_fullscreen() {
                window.unfullscreen();
            } else if window.is_maximized() {
                window.unmaximize();
            } else {
                window.maximize();
            }
        });
        let window_controls = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        window_controls.set_valign(gtk::Align::Center);
        window_controls.set_visible(false);
        window_controls.append(&minimize_button);
        window_controls.append(&maximize_restore_button);
        window_controls.append(&close_button);
        header.pack_end(&window_controls);
        header.pack_end(menu_button);

        // `.osd-header` (app-themed) wrapper: the built-in `.osd` class forces
        // light-on-dark and breaks header icons in the light theme.
        let header_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        header_box.add_css_class("osd-header");
        header_box.append(&header);
        let header_revealer = gtk::Revealer::builder()
            .valign(gtk::Align::Start)
            .transition_type(gtk::RevealerTransitionType::Crossfade)
            .reveal_child(reveal_initially)
            .child(&header_box)
            .build();

        let bottom_revealer = gtk::Revealer::builder()
            .valign(gtk::Align::End)
            .transition_type(gtk::RevealerTransitionType::SlideUp)
            .reveal_child(reveal_initially)
            .build();

        Self {
            header,
            header_revealer,
            bottom_revealer,
            window_controls,
            minimize_button,
            maximize_restore_button,
            maximize_restore_labels,
            close_button,
        }
    }

    /// Configure and reveal the end-of-header window controls (minimize,
    /// maximize/restore, close). The controls stay hidden until this is called;
    /// apps pass already-translated tooltip labels, and the maximize/restore
    /// button shows `maximize_label` or `restore_label` as the window changes.
    pub fn show_end_window_controls(
        &self,
        minimize_label: &str,
        maximize_label: &str,
        restore_label: &str,
        close_label: &str,
    ) {
        self.minimize_button.set_tooltip_text(Some(minimize_label));
        self.maximize_restore_labels
            .replace(Some((maximize_label.to_owned(), restore_label.to_owned())));
        let is_enlarged = window_for_control(&self.maximize_restore_button)
            .is_some_and(|window| is_enlarged(&window));
        update_maximize_restore_button(
            &self.maximize_restore_button,
            is_enlarged,
            &self.maximize_restore_labels,
        );
        self.close_button.set_tooltip_text(Some(close_label));
        self.window_controls.set_visible(true);
    }

    /// Add the header bar over what `overlay` holds.
    pub fn install_header_into(&self, overlay: &gtk::Overlay) {
        overlay.add_overlay(&self.header_revealer);
        overlay.set_measure_overlay(&self.header_revealer, false);
    }

    /// Add the bottom bar over what `overlay` holds.
    pub fn install_bottom_into(&self, overlay: &gtk::Overlay) {
        overlay.add_overlay(&self.bottom_revealer);
        overlay.set_measure_overlay(&self.bottom_revealer, false);
    }

    /// Set the bottom bar's content (the app's transport / capture controls).
    pub fn set_bottom_child(&self, child: &impl IsA<gtk::Widget>) {
        self.bottom_revealer.set_child(Some(child));
    }

    /// Add an app action to the header START (left of the title).
    pub fn add_header_start(&self, widget: &impl IsA<gtk::Widget>) {
        self.header.pack_start(widget);
    }

    /// The real `AdwHeaderBar` (for direct tweaks; prefer the slot helpers).
    #[must_use]
    pub fn header(&self) -> &adw::HeaderBar {
        &self.header
    }

    /// The header reveal widget (apps wire auto-hide / OSD onto it).
    #[must_use]
    pub fn header_revealer(&self) -> &gtk::Revealer {
        &self.header_revealer
    }

    /// The bottom reveal widget (apps wire auto-hide / OSD onto it).
    #[must_use]
    pub fn bottom_revealer(&self) -> &gtk::Revealer {
        &self.bottom_revealer
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn notice_title_is_selectable_plain_text() {
        use adw::prelude::*;
        gtk::init().expect("isolated GTK session");
        adw::init().expect("libadwaita");
        let notice = super::MediaNotice::new();
        let message = "The music library could not be opened: Tom & Jerry <live>.db";
        notice.show(message);
        let mut selectable = Vec::new();
        let mut pending = vec![notice.widget().clone().upcast::<gtk::Widget>()];
        while let Some(widget) = pending.pop() {
            if let Some(label) = widget.downcast_ref::<gtk::Label>()
                && label.is_selectable()
            {
                selectable.push(label.text().to_string());
            }
            pending.extend(big_gtk_kit::widget_tree::children(&widget));
        }
        assert_eq!(selectable, [message]);
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn only_timed_notices_leave() {
        gtk::init().expect("isolated GTK session");
        adw::init().expect("libadwaita");
        let notice = super::MediaNotice::new();
        let is_leaving = || notice.leaving.is_pending();
        notice.show("one");
        notice.withdraw_soon("another");
        assert!(!is_leaving());
        notice.withdraw_soon("one");
        assert!(is_leaving());
        notice.show("two");
        assert!(!is_leaving(), "a new notice stays");
    }
}
