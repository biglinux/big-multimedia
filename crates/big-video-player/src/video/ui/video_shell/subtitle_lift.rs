//! Keeping the subtitles above the controls bar while it shows.

use big_gtk_kit::immersion::BIG_MEDIA_CHROME_IDLE_CSS_CLASS;

use super::osd::{controls_bar_height, header_bar_height};
use super::*;

/// mpv scales the subtitle margin to the shown video's height: one unit is
/// 1/720 of it.
const SUBTITLE_MARGIN_UNITS: f64 = 720.0;

/// Keeps text subtitles above the controls bar while it shows, on top of the
/// person's own distance from the bottom, and the second subtitle, drawn at
/// the top, below the header. The cutting screen insets the video clear of the bars,
/// so there they need no lift.
pub(super) struct SubtitleLift {
    overlay: glib::WeakRef<gtk::Overlay>,
    is_pinned: Rc<Cell<bool>>,
    header_revealer: glib::WeakRef<gtk::Revealer>,
    controls_revealer: glib::WeakRef<gtk::Revealer>,
    mpv: Rc<RefCell<Option<Arc<MpvBackend>>>>,
    settings: Settings,
}

impl SubtitleLift {
    /// Follow the bars showing and hiding and the video area's size.
    pub(super) fn wire(
        main_overlay: &gtk::Overlay,
        header_revealer: &gtk::Revealer,
        controls_revealer: &gtk::Revealer,
        mpv: &Rc<RefCell<Option<Arc<MpvBackend>>>>,
        settings: &Settings,
        is_pinned: &Rc<Cell<bool>>,
    ) -> Rc<Self> {
        let lift = Rc::new(Self {
            overlay: main_overlay.downgrade(),
            is_pinned: Rc::clone(is_pinned),
            header_revealer: header_revealer.downgrade(),
            controls_revealer: controls_revealer.downgrade(),
            mpv: mpv.clone(),
            settings: settings.clone(),
        });
        controls_revealer.connect_css_classes_notify({
            let lift = Rc::downgrade(&lift);
            move |_| {
                if let Some(lift) = lift.upgrade() {
                    lift.apply();
                }
            }
        });
        // An overlay has no resize signal; this empty area fills it and has one.
        let probe = gtk::DrawingArea::builder()
            .can_target(false)
            .hexpand(true)
            .vexpand(true)
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        probe.connect_resize({
            let lift = Rc::downgrade(&lift);
            move |_, _, _| {
                if let Some(lift) = lift.upgrade() {
                    lift.apply();
                }
            }
        });
        main_overlay.add_overlay(&probe);
        lift
    }

    pub(super) fn apply(&self) {
        let Some(mpv) = self.mpv.borrow().clone() else {
            return;
        };
        let (Some(overlay), Some(header_revealer), Some(controls_revealer)) = (
            self.overlay.upgrade(),
            self.header_revealer.upgrade(),
            self.controls_revealer.upgrade(),
        ) else {
            return;
        };
        // The header and the controls show and hide together.
        if self.is_pinned.get() || controls_revealer.has_css_class(BIG_MEDIA_CHROME_IDLE_CSS_CLASS)
        {
            mpv.set_chrome_clearance(0, 0);
            return;
        }
        let (width, height) = (overlay.width(), overlay.height());
        let video = mpv.get_video_dimensions();
        let header = header_bar_height(&header_revealer);
        mpv.set_chrome_clearance(
            edge_clearance(
                controls_bar_height(&controls_revealer, &self.settings),
                width,
                height,
                video,
            ),
            edge_clearance(header, width, height, video),
        );
    }
}

/// The scaled pixels, mpv's units, that clear `pixels` at the top or bottom
/// of a `width` × `height` area showing a `video` (width, height) letterboxed
/// in it; without known video dimensions it fills the area.
pub(super) fn edge_clearance(
    pixels: i32,
    width: i32,
    height: i32,
    video: Option<(i64, i64)>,
) -> i64 {
    if pixels <= 0 || width <= 0 || height <= 0 {
        return 0;
    }
    let shown_height = video.map_or(f64::from(height), |(video_width, video_height)| {
        f64::from(height).min(f64::from(width) * video_height as f64 / video_width as f64)
    });
    (f64::from(pixels) * SUBTITLE_MARGIN_UNITS / shown_height).ceil() as i64
}

#[cfg(test)]
mod tests {
    use super::edge_clearance;

    #[test]
    fn clearance_scales_to_the_shown_video() {
        // Video filling a 720 px tall area: one unit per pixel.
        assert_eq!(edge_clearance(100, 1280, 720, Some((1280, 720))), 100);
        // The same 16:9 video letterboxed in a square area is 360 px tall.
        assert_eq!(edge_clearance(100, 640, 640, Some((1280, 720))), 200);
        // A square video pillarboxed in a wide area keeps the full height.
        assert_eq!(edge_clearance(90, 1600, 900, Some((720, 720))), 72);
        assert_eq!(edge_clearance(101, 1280, 720, None), 101);
    }

    #[test]
    fn no_clearance_without_bar_or_area() {
        assert_eq!(edge_clearance(0, 1280, 720, None), 0);
        assert_eq!(edge_clearance(-80, 1280, 720, None), 0);
        assert_eq!(edge_clearance(100, 0, 0, None), 0);
    }
}
