//! Steps of a frame, how lengths read, and rows that run as time does.

use adw::prelude::*;
use big_gtk_kit::widget_tree::descendants;
use big_media_components::text::precise_time;
use big_media_components::time::playback_time;

/// mpv reports no frame rate until frames decode (paused right after a file
/// loads); a step then moves by one frame of 25 fps video.
const UNKNOWN_FPS: f64 = 25.0;

/// Time runs to the right in every language, so what stands along it, as the
/// ends of a timeline and the steps back and ahead, is never mirrored.
pub(in crate::video::ui) fn keep_left_to_right(row: &impl IsA<gtk::Widget>) {
    let row = row.upcast_ref::<gtk::Widget>();
    for widget in descendants(row).chain([row.clone()]) {
        widget.set_direction(gtk::TextDirection::Ltr);
    }
}

/// `seconds` of video in whole ones, those that a sum of parts misses by a hair
/// included, or in hundredths where that would be none.
pub(in crate::video::ui) fn length_text(seconds: f64) -> String {
    if seconds > 0.0 && seconds < 1.0 {
        precise_time(seconds)
    } else {
        playback_time(seconds + 0.05)
    }
}

/// `time` moved by `frames` whole frames of `fps` video, on the frame grid
/// and inside `0..=duration`.
pub(in super::super) fn step_frames(time: f64, frames: i64, fps: f64, duration: f64) -> f64 {
    let fps = if fps.is_finite() && fps > 0.0 {
        fps
    } else {
        UNKNOWN_FPS
    };
    let frame = (time * fps).round() + frames as f64;
    (frame / fps).clamp(0.0, duration.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_length_reads_as_it_is_felt() {
        let texts = [0.0, 0.4, 7.97, 59.999, 90.0].map(length_text);
        assert_eq!(texts, ["0:00", "0:00.40", "0:08", "1:00", "1:30"]);
    }

    #[test]
    fn frames_step_on_the_grid() {
        // 25 fps: a frame is 0.04 s; 10.01 lies on frame 250.
        assert!((step_frames(10.01, 1, 25.0, 60.0) - 10.04).abs() < 1e-9);
        assert!((step_frames(10.01, -1, 25.0, 60.0) - 9.96).abs() < 1e-9);
        assert!((step_frames(1.0, -2, 0.0, 60.0) - 0.92).abs() < 1e-9);
        assert_eq!(step_frames(0.02, -5, 30.0, 60.0), 0.0);
        assert_eq!(step_frames(59.99, 5, 30.0, 60.0), 60.0);
    }
}
