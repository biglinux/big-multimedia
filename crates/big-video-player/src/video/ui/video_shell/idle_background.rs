//! What is behind the window while no video shows: the blurred wallpaper, a color,
//! or the picture of what a TV plays.

use std::path::{Path, PathBuf};

use big_media_widgets::theme::CssSlot;
use big_relm4_components::task::spawn_blocking_result;

use super::*;

/// Static idle background behind the welcome screen (no video loaded). The
/// video surfaces are hidden (opacity 0) so the `.idle-bg` box shows through. The base
/// `.idle-bg` gradient (style.css) is the immediate look; once the desktop
/// wallpaper has been detected + blurred ([`super::idle_wallpaper`]) a
/// user-priority provider overrides it with the cached blurred image. No
/// animation, which costs CPU every frame under software rendering.
pub(super) struct IdleBackground {
    /// The black bg box carrying the `.idle-bg` class (background target).
    pub(super) video_bg: gtk::Box,
    /// The video surfaces, hidden while idle since the one in use holds the
    /// last frame: the GLArea, the software picture, and the offload widget
    /// most hardware draws with instead.
    pub(super) gl_area: gtk::GLArea,
    pub(super) sw_picture: gtk::Picture,
    pub(super) video_backend: Rc<RefCell<Option<VideoBackend>>>,
    /// User-priority blurred-wallpaper CSS; empty leaves the base `.idle-bg`
    /// gradient.
    pub(super) background: CssSlot,
    /// Cached blurred-wallpaper path; `None` until detection succeeds (or never,
    /// if no desktop wallpaper resolves).
    pub(super) blurred_path: RefCell<Option<PathBuf>>,
    /// True while the idle background is shown (welcome up).
    pub(super) is_shown: Cell<bool>,
    /// What the TV plays while only the TV shows it: the surface is covered
    /// then too, by that video's own picture.
    pub(super) tv_source: RefCell<Option<String>>,
    /// `tv_source`'s frame, blurred; `None` until it is made.
    pub(super) tv_picture: RefCell<Option<PathBuf>>,
}

impl IdleBackground {
    /// Show the idle background: hide the video surfaces, add the `.idle-bg` class,
    /// and apply the current background (blurred wallpaper if known, else the
    /// base gradient).
    pub(super) fn show(&self) {
        self.is_shown.set(true);
        self.refresh();
    }

    /// Hide the idle background: show the video surfaces again, drop the class,
    /// and clear the wallpaper CSS.
    pub(super) fn hide(&self) {
        self.is_shown.set(false);
        self.refresh();
    }

    /// While only the TV plays `source`: cover the frozen frame with that
    /// video's picture at `seconds`, blurred and darkened. `None` gives the
    /// video back.
    pub(super) fn show_tv(self: &Rc<Self>, source: Option<String>, seconds: f64) {
        if *self.tv_source.borrow() == source {
            return;
        }
        self.tv_picture.take();
        self.tv_source.replace(source.clone());
        self.refresh();
        let Some(source) = source.filter(|source| !super::opened_list::is_remote_uri(source))
        else {
            return;
        };
        // An ffmpeg run: off the main loop.
        let wanted = source.clone();
        let this = Rc::downgrade(self);
        spawn_blocking_result(
            move || super::idle_wallpaper::tv_backdrop(&wanted, seconds),
            move |picture| {
                let (Some(picture), Some(this)) = (picture, this.upgrade()) else {
                    return;
                };
                if this.tv_source.borrow().as_deref() == Some(source.as_str()) {
                    this.tv_picture.replace(Some(picture));
                    this.refresh();
                }
            },
        );
    }

    /// Record the detected blurred wallpaper and apply it if idle is shown now.
    /// Called from the wallpaper worker once the blurred image is cached.
    pub(super) fn set_blurred_wallpaper(&self, path: &Path) {
        self.blurred_path.replace(Some(path.to_path_buf()));
        if self.is_shown.get() {
            self.refresh();
        }
    }

    /// Cover the video surfaces while the welcome screen is up or only the TV
    /// plays; otherwise show them, or the video stays invisible.
    pub(super) fn refresh(&self) {
        let covered = self.is_shown.get() || self.tv_source.borrow().is_some();
        let opacity = if covered { 0.0 } else { 1.0 };
        self.gl_area.set_opacity(opacity);
        self.sw_picture.set_opacity(opacity);
        if let Some(VideoBackend::Offload(renderer)) = self.video_backend.borrow().as_ref() {
            renderer.widget().set_opacity(opacity);
        }
        if covered {
            self.video_bg.add_css_class("idle-bg");
            self.apply_background();
        } else {
            self.video_bg.remove_css_class("idle-bg");
            self.background.set("");
        }
    }

    /// (Re)apply the background: the TV's video picture while only the TV
    /// plays, else the blurred wallpaper when known,
    /// else nothing, so the base `.idle-bg` gradient shows through.
    fn apply_background(&self) {
        let tv = self.tv_source.borrow().is_some();
        let path = if tv {
            self.tv_picture.borrow().clone()
        } else {
            self.blurred_path.borrow().clone()
        };
        let css = path.map_or_else(String::new, |path| idle_bg_image_css(&path, tv));
        self.background.set(&css);
    }
}

/// Static `.idle-bg` CSS that paints a cached blurred image, scaled to cover
/// the surface; `dim` darkens it further, for the TV's card to read over it.
/// `#0e0e18` stays as the letterbox/transparency backdrop.
fn idle_bg_image_css(path: &Path, dim: bool) -> String {
    let shade = if dim { 0.72 } else { 0.0 };
    format!(
        ".idle-bg {{
            background-color: #0e0e18;
            background-image: linear-gradient(rgba(0, 0, 0, {shade}), rgba(0, 0, 0, {shade})),
                url(\"{}\");
            background-size: cover;
            background-position: center;
            background-repeat: no-repeat;
        }}",
        // GLib escapes `"` and `\`, so the URI cannot end the CSS string.
        gtk::gio::File::for_path(path).uri()
    )
}
