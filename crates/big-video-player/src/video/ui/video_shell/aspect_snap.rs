//! Giving the window the shape of the video once it was resized.

use super::*;

/// Window aspect-ratio snap state: resizes the window so the video fills it
/// without letterbox bars. Snaps 200 ms
/// after a file loads and (debounced 300 ms) on every default-size change,
/// bailing when disabled, fullscreen, maximized, or the sidebar is open.
pub(super) struct AspectSnap {
    /// The content widget; the window to resize is resolved lazily from it.
    /// Weak → no cycle with its own size-notify signals.
    pub(super) content: glib::WeakRef<gtk::Box>,
    /// Read for `AUTO_WINDOW_RESIZE` and the snap toggle.
    pub(super) settings: Settings,
    /// Live mpv handle (read for the open video's pixel dimensions).
    pub(super) mpv: Rc<RefCell<Option<Arc<MpvBackend>>>>,
    /// Video surface, re-rendered after a resize so a paused frame redraws.
    pub(super) gl_area: gtk::GLArea,
    /// The playlist panel: no snapping while it is open, as the window the
    /// person arranged around it would jump under the pointer.
    pub(super) playlist_panel: glib::WeakRef<gtk::Revealer>,
    /// True during a programmatic resize so the size-notify does not re-enter.
    pub(super) resizing: Cell<bool>,
    /// The window size the person last chose, which every fit starts from: from
    /// the last fit instead, each video would leave the window smaller.
    pub(super) chosen: Cell<(i32, i32)>,
    /// The size the last fit gave the window.
    pub(super) fitted: Cell<(i32, i32)>,
    /// Debounce token: a scheduled snap runs only if it is still the latest.
    pub(super) resize_gen: Cell<u64>,
}

impl AspectSnap {
    /// Snap 200 ms after a file loads, once mpv knows its dimensions.
    pub(super) fn snap_on_load(self: &Rc<Self>) {
        let this = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(200), move || this.snap());
    }

    /// Debounced (300 ms) snap after a default-size change.
    pub(super) fn schedule(self: &Rc<Self>) {
        if self.window_to_fit().is_none() {
            return;
        }
        let r#gen = self.resize_gen.get().wrapping_add(1);
        self.resize_gen.set(r#gen);
        let this = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(300), move || {
            if this.resize_gen.get() == r#gen {
                this.snap();
            }
        });
    }

    /// Width over height of the video open now; `None` on the welcome screen and
    /// for a sound without a picture, which leave the window as it is.
    fn video_aspect(&self) -> Option<f64> {
        let mpv = self.mpv.borrow();
        let (width, height) = mpv.as_ref()?.get_video_dimensions()?;
        Some(width as f64 / height as f64)
    }

    /// The window, while a snap is allowed (setting on, windowed, no playlist
    /// panel open).
    fn window_to_fit(&self) -> Option<adw::ApplicationWindow> {
        let window = self
            .content
            .upgrade()?
            .root()
            .and_downcast::<adw::ApplicationWindow>()?;
        let is_allowed = self.settings.get_bool(keys::AUTO_WINDOW_RESIZE)
            && !self.resizing.get()
            && !window.is_fullscreen()
            && !window.is_maximized()
            && !self
                .playlist_panel
                .upgrade()
                .is_some_and(|panel| panel.reveals_child());
        is_allowed.then_some(window)
    }

    /// Resize the window's default size to match the video aspect (480×270
    /// floor), keeping the larger dimension, then force a re-render.
    pub(super) fn snap(&self) {
        let (Some(window), Some(aspect)) = (self.window_to_fit(), self.video_aspect()) else {
            return;
        };
        let size = window.default_size();
        if size != self.fitted.get() {
            self.chosen.set(size);
        }
        let (w, h) = self.chosen.get();
        let (target_w, target_h) = aspect_snap_target(w, h, aspect).unwrap_or((w, h));
        // The window never gets smaller than its content: asked to, it would
        // answer with another size, which reads as one the person chose.
        let target_w = target_w.max(window.measure(gtk::Orientation::Horizontal, -1).0);
        let target_h = target_h.max(window.measure(gtk::Orientation::Vertical, target_w).0);
        self.fitted.set((target_w, target_h));
        if size == (target_w, target_h) {
            return;
        }

        self.resizing.set(true);
        window.set_default_size(target_w, target_h);
        self.resizing.set(false);
        self.gl_area.queue_render();
    }
}

/// Target window size that matches `aspect` (video width/height) while keeping
/// the larger current dimension and enforcing the 480×270 floor. `(w, h)` is the
/// current default size. Returns `None` when inputs are invalid or the window is
/// already within tolerance of the aspect (no resize needed).
pub(super) fn aspect_snap_target(w: i32, h: i32, aspect: f64) -> Option<(i32, i32)> {
    if aspect <= 0.0 || w <= 0 || h <= 0 {
        return None;
    }
    let current = f64::from(w) / f64::from(h);
    if (current - aspect).abs() < 0.01 {
        return None;
    }
    Some(if current > aspect {
        // Too wide: shrink width to match, keep height.
        (((f64::from(h) * aspect) as i32).max(480), h)
    } else {
        // Too tall: shrink height to match, keep width.
        (w, ((f64::from(w) / aspect) as i32).max(270))
    })
}

#[cfg(test)]
mod tests {
    use super::aspect_snap_target;

    #[test]
    fn no_target_for_invalid_inputs() {
        assert_eq!(aspect_snap_target(800, 600, 0.0), None);
        assert_eq!(aspect_snap_target(800, 600, -1.5), None);
        assert_eq!(aspect_snap_target(0, 600, 1.5), None);
        assert_eq!(aspect_snap_target(800, 0, 1.5), None);
    }

    #[test]
    fn no_target_when_already_within_tolerance() {
        // 800/450 = 1.777… ≈ 16:9; within 0.01 → no resize.
        assert_eq!(aspect_snap_target(800, 450, 16.0 / 9.0), None);
        // Clearly outside tolerance still resizes (sanity for the guard).
        assert!(aspect_snap_target(800, 450, 1.20).is_some());
    }

    #[test]
    fn too_wide_shrinks_width_keeps_height() {
        // current 1000/500 = 2.0 > aspect 1.5 → width = 500*1.5 = 750, height kept.
        assert_eq!(aspect_snap_target(1000, 500, 1.5), Some((750, 500)));
    }

    #[test]
    fn too_tall_shrinks_height_keeps_width() {
        // current 600/600 = 1.0 < aspect 1.5 → height = 600/1.5 = 400, width kept.
        assert_eq!(aspect_snap_target(600, 600, 1.5), Some((600, 400)));
    }

    #[test]
    fn enforces_minimum_dimensions() {
        // Width floor: very wide window, tiny aspect → width clamps to 480.
        assert_eq!(aspect_snap_target(2000, 100, 0.5), Some((480, 100)));
        // Height floor: tall window, large aspect → height clamps to 270.
        assert_eq!(aspect_snap_target(100, 2000, 5.0), Some((100, 270)));
    }
}
