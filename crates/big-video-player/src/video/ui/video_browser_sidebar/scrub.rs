//! Hover-scrub previews for grid cards (creator triage): moving the pointer
//! across a card's thumbnail scrubs through frames sampled along the clip, so a
//! reviewer can judge content without opening the file.
//!
//! Frames are generated lazily on first hover (a handful of evenly-spaced ffmpeg
//! grabs, cached to disk), decoded into in-memory textures once, then swapped on
//! pointer motion with no per-event I/O. Leaving the card brings the thumbnail
//! back. All generation runs off the main thread.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use big_image::{pixbuf_to_rgba, rgba_to_texture};
use gtk::{gdk, gdk_pixbuf, gio, glib};

use super::BrowserState;
use big_media_runtime::media::{playlist, thumbnail};

/// Number of frames sampled across a clip.
const SCRUB_FRAME_COUNT: usize = 8;

/// Per-card scrub state, persisted across factory rebinds.
#[derive(Default)]
struct ScrubPreviewState {
    /// Path the cached textures belong to (`""` until first hover).
    path: String,
    /// Decoded frame textures (filled once generation completes).
    textures: Vec<gdk::Texture>,
    /// What the picture shows without a frame over it, put back on
    /// pointer-leave.
    thumbnail: Option<gdk::Paintable>,
}

impl ScrubPreviewState {
    /// The frame under `pointer_x`, to put in place of `shown`.
    fn frame_over(
        &mut self,
        shown: Option<gdk::Paintable>,
        pointer_x: f64,
        width: f64,
    ) -> Option<gdk::Texture> {
        let index = frame_index_for_x(pointer_x, width, self.textures.len())?;
        // The thumbnail may load after the first frame was shown.
        if !self.is_frame(shown.as_ref()) {
            self.thumbnail = shown;
        }
        Some(self.textures[index].clone())
    }

    /// What the picture showing `shown` goes back to.
    fn without_frame(&self, shown: Option<gdk::Paintable>) -> Option<gdk::Paintable> {
        if self.is_frame(shown.as_ref()) {
            self.thumbnail.clone()
        } else {
            shown
        }
    }

    fn is_frame(&self, shown: Option<&gdk::Paintable>) -> bool {
        shown.is_some_and(|shown| self.textures.iter().any(|frame| frame == shown))
    }
}

/// Wire hover-scrub onto a grid card's picture. Resolves the bound video path
/// from the card's `widget_name` at motion time (so it follows rebinds).
pub(super) fn wire_card_hover(state: &Rc<BrowserState>, card: &gtk::Box, picture: &gtk::Picture) {
    let scrub_state: Rc<RefCell<ScrubPreviewState>> =
        Rc::new(RefCell::new(ScrubPreviewState::default()));
    let motion = gtk::EventControllerMotion::new();

    motion.connect_motion({
        let state = state.clone();
        let card = card.downgrade();
        let picture = picture.downgrade();
        let scrub_state = scrub_state.clone();
        move |_, pointer_x, _| {
            let (Some(card), Some(picture)) = (card.upgrade(), picture.upgrade()) else {
                return;
            };
            let Some(path) = video_path_of(&state, &card) else {
                return;
            };
            ensure_started(&scrub_state, &path);
            let frame = scrub_state.borrow_mut().frame_over(
                picture.paintable(),
                pointer_x,
                f64::from(picture.width()),
            );
            if frame.is_some() {
                picture.set_paintable(frame.as_ref());
            }
        }
    });

    motion.connect_leave({
        let picture = picture.downgrade();
        move |_| {
            if let Some(picture) = picture.upgrade() {
                let thumbnail = scrub_state.borrow().without_frame(picture.paintable());
                picture.set_paintable(thumbnail.as_ref());
            }
        }
    });

    card.add_controller(motion);
}

/// The bound video path for a card, via its `video:{index}` widget name.
fn video_path_of(state: &Rc<BrowserState>, card: &gtk::Box) -> Option<String> {
    let card_index = super::views::rows::row_index(&card.widget_name())?;
    state.item_at(card_index)
}

/// On first hover for a path, start the off-thread frame generation + decode.
fn ensure_started(scrub_state: &Rc<RefCell<ScrubPreviewState>>, path: &str) {
    {
        let mut scrub_state_borrow = scrub_state.borrow_mut();
        if scrub_state_borrow.path == path {
            return;
        }
        // New card binding → reset for this path.
        scrub_state_borrow.path = path.to_string();
        scrub_state_borrow.textures.clear();
        scrub_state_borrow.thumbnail = None;
    }

    let path_owned = path.to_string();
    let scrub_state = scrub_state.clone();
    glib::spawn_future_local(async move {
        let generation_path = path_owned.clone();
        // Decoded on the worker too: eight JPEGs are too many for the main loop.
        let frames = gio::spawn_blocking(move || {
            ensure_frames(&generation_path)
                .iter()
                .filter_map(|frame_file| gdk_pixbuf::Pixbuf::from_file(frame_file).ok())
                .filter_map(|pixbuf| pixbuf_to_rgba(&pixbuf))
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
        // Card may have been recycled to another path while generating.
        let mut scrub_state = scrub_state.borrow_mut();
        if scrub_state.path == path_owned {
            scrub_state.textures = frames.iter().filter_map(rgba_to_texture).collect();
        }
    });
}

/// Map pointer `x` within a `width`-wide picture to a frame index over
/// `frame_count` frames. `None` when the picture has no width or no frames yet.
/// `x` outside `[0, width]` clamps to the first/last frame.
fn frame_index_for_x(pointer_x: f64, width: f64, frame_count: usize) -> Option<usize> {
    if width <= 0.0 || frame_count == 0 {
        return None;
    }
    let pointer_fraction = (pointer_x / width).clamp(0.0, 1.0);
    Some(((pointer_fraction * frame_count as f64) as usize).min(frame_count - 1))
}

/// Cache directory for scrub frames (`~/.cache/big-video-player/scrub`).
fn cache_root() -> Option<PathBuf> {
    let cache_directory =
        big_os_kit::settings::cache_home_checked()?.join("big-video-player/scrub");
    std::fs::create_dir_all(&cache_directory).ok()?;
    Some(cache_directory)
}

/// Per-clip frame directory key, salted with the file's mtime so edits
/// invalidate stale frames.
fn clip_key(path: &str) -> u64 {
    let modified =
        big_os_kit::file_io::modified_secs(&big_media_engines::url::media_path(path)).unwrap_or(0);
    big_os_kit::stable_hash::hash(&[
        thumbnail::CARD_FRAME_REVISION,
        path.as_bytes(),
        &modified.to_le_bytes(),
    ])
}

/// Generate (or reuse cached) scrub frames for `path`, returning the existing
/// frame files in order. Blocking: call off the main thread.
fn ensure_frames(path: &str) -> Vec<PathBuf> {
    let Some(root) = cache_root() else {
        return Vec::new();
    };
    let clip_directory = root.join(format!("{:016x}", clip_key(path)));
    let _ = std::fs::create_dir_all(&clip_directory);

    let duration = playlist::probe_metadata_cached(path)
        .and_then(|m| m.duration_secs)
        .unwrap_or(0.0);

    let mut frames = Vec::with_capacity(SCRUB_FRAME_COUNT);
    for frame_index in 0..SCRUB_FRAME_COUNT {
        let frame = clip_directory.join(format!("{frame_index}.jpg"));
        // A cut-off write leaves an empty frame: render it again.
        let rendered = std::fs::metadata(&frame).is_ok_and(|meta| meta.is_file() && meta.len() > 0);
        if rendered
            || thumbnail::render_card_frame(path, sample_time_secs(frame_index, duration), &frame)
        {
            frames.push(frame);
        }
    }
    frames
}

/// Sample time (seconds) for frame `i` of [`SCRUB_FRAME_COUNT`]: the center of each equal
/// segment when `duration` is known, else one frame per second as a fallback.
fn sample_time_secs(frame_index: usize, duration: f64) -> f64 {
    if duration > 0.0 {
        duration * (frame_index as f64 + 0.5) / SCRUB_FRAME_COUNT as f64
    } else {
        f64::from(frame_index as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The thumbnail loads after the first frame was put on the card.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn late_thumbnail_comes_back() {
        gtk::init().unwrap();
        let texture = || {
            let pixel = glib::Bytes::from_static(&[0; 4]);
            gdk::MemoryTexture::new(1, 1, gdk::MemoryFormat::R8g8b8a8, &pixel, 4)
        };
        let mut scrub = ScrubPreviewState {
            textures: vec![texture().upcast(), texture().upcast()],
            ..ScrubPreviewState::default()
        };
        let first = scrub.frame_over(None, 10.0, 80.0).map(Cast::upcast);
        assert_eq!(scrub.without_frame(first), None);

        let thumbnail = Some(texture().upcast::<gdk::Paintable>());
        let last = scrub.frame_over(thumbnail.clone(), 70.0, 80.0);
        assert_eq!(scrub.without_frame(last.map(Cast::upcast)), thumbnail);
        assert_eq!(scrub.without_frame(thumbnail.clone()), thumbnail);
    }

    #[test]
    fn frame_index_none_without_width_or_frames() {
        assert_eq!(frame_index_for_x(10.0, 0.0, 8), None);
        assert_eq!(frame_index_for_x(10.0, -5.0, 8), None);
        assert_eq!(frame_index_for_x(10.0, 100.0, 0), None);
    }

    #[test]
    fn frame_index_maps_across_width() {
        // 8 frames over a 80px card: each frame spans 10px.
        assert_eq!(frame_index_for_x(0.0, 80.0, 8), Some(0));
        assert_eq!(frame_index_for_x(5.0, 80.0, 8), Some(0));
        assert_eq!(frame_index_for_x(10.0, 80.0, 8), Some(1));
        assert_eq!(frame_index_for_x(79.0, 80.0, 8), Some(7));
    }

    #[test]
    fn frame_index_clamps_out_of_range_x() {
        // Negative and past-end x clamp to first/last frame, never panic.
        assert_eq!(frame_index_for_x(-50.0, 80.0, 8), Some(0));
        assert_eq!(frame_index_for_x(80.0, 80.0, 8), Some(7));
        assert_eq!(frame_index_for_x(1000.0, 80.0, 8), Some(7));
        assert_eq!(frame_index_for_x(40.0, 80.0, 1), Some(0));
    }

    #[test]
    fn sample_time_centers_segments_when_duration_known() {
        // 8 frames over 80s → segment centers at 5, 15, …, 75.
        assert!((sample_time_secs(0, 80.0) - 5.0).abs() < 1e-9);
        assert!((sample_time_secs(1, 80.0) - 15.0).abs() < 1e-9);
        assert!((sample_time_secs(7, 80.0) - 75.0).abs() < 1e-9);
    }

    #[test]
    fn sample_time_without_duration_uses_index() {
        assert!((sample_time_secs(0, 0.0) - 0.0).abs() < 1e-9);
        assert!((sample_time_secs(3, 0.0) - 3.0).abs() < 1e-9);
        // Negative/garbage duration uses the same fallback.
        assert!((sample_time_secs(5, -1.0) - 5.0).abs() < 1e-9);
    }
}
