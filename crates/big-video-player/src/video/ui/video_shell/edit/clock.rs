//! The times edit mode shows and reads: tenths of a second for a mark, and a
//! frame step for its buttons.

use big_media_components::time::{parse_playback_time, playback_time};

/// mpv reports no frame rate until frames decode (paused right after a file
/// loads); a step then moves by one frame of 25 fps video.
const UNKNOWN_FPS: f64 = 25.0;

/// `secs` as `M:SS.t` or `H:MM:SS.t`, rounded to the tenth.
pub(super) fn clock_text(secs: f64) -> String {
    let tenths = if secs.is_finite() {
        (secs.max(0.0) * 10.0).round() as u64
    } else {
        0
    };
    format!("{}.{}", playback_time((tenths / 10) as f64), tenths % 10)
}

/// A typed time in seconds: plain seconds, `M:SS` or `H:MM:SS`, with a
/// decimal point or comma.
pub(super) fn parse_clock(text: &str) -> Option<f64> {
    parse_playback_time(&text.replace(',', "."))
}

/// `time` moved by `frames` whole frames of `fps` video, on the frame grid
/// and inside `0..=duration`.
pub(super) fn step_frames(time: f64, frames: i64, fps: f64, duration: f64) -> f64 {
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
    fn clock_text_shows_tenths() {
        assert_eq!(clock_text(11.0), "0:11.0");
        assert_eq!(clock_text(16.04), "0:16.0");
        assert_eq!(clock_text(59.96), "1:00.0");
        assert_eq!(clock_text(3723.46), "1:02:03.5");
        assert_eq!(clock_text(-1.0), "0:00.0");
        assert_eq!(clock_text(f64::NAN), "0:00.0");
    }

    #[test]
    fn parse_clock_takes_point_or_comma() {
        assert_eq!(parse_clock("0:11,5"), Some(11.5));
        assert_eq!(parse_clock("1:02:03.5"), Some(3723.5));
        assert_eq!(parse_clock(" 75 "), Some(75.0));
        assert_eq!(parse_clock("2:3x"), None);
        assert_eq!(parse_clock(""), None);
    }

    /// Oracle: every text [`clock_text`] writes reads back to its tenth.
    #[test]
    fn parse_clock_reads_clock_text() {
        for tenths in (0..400_000_u32).step_by(7) {
            let secs = f64::from(tenths) / 10.0;
            let parsed = parse_clock(&clock_text(secs)).unwrap();
            assert!((parsed - secs).abs() < 1e-9, "{secs} -> {parsed}");
        }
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
