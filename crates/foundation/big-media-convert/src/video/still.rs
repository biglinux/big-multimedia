//! One picture of a video, to show before it is converted.

use std::ffi::OsStr;

use super::VideoSource;
use crate::error::Result;
use crate::process::{Cancel, captured};
use crate::render::ffmpeg;

/// Most videos show what they are about by then, of their length.
const PLACE: f64 = 0.3;
/// Bytes of a picture for each of its pixels, and of what is around them.
const MOST_BYTES: (usize, usize) = (4, 1 << 16);

impl VideoSource {
    /// A picture of the video as it is shown, as PNG, with no side over
    /// `longest` pixels. Blocks while FFmpeg reads it.
    ///
    /// # Errors
    ///
    /// FFmpeg cannot read the picture or is not installed, or `cancel` was
    /// asked for.
    pub fn still(&self, longest: u16, cancel: &Cancel) -> Result<Vec<u8>> {
        let mut command = ffmpeg()?;
        let start = format!("{:.3}", self.seconds().unwrap_or(0.0) * PLACE);
        // The key frame before is quick to find and to decode; FFmpeg would drop
        // it for its time without a new one.
        command.args(["-skip_frame", "nokey", "-noaccurate_seek", "-ss", &start]);
        command.args([OsStr::new("-i"), self.path.as_os_str()]);
        command.args(["-map", &format!("0:{}", self.picture.index)]);
        command.args([
            "-frames:v",
            "1",
            "-vf",
            &format!("setpts=N,scale={longest}:{longest}:force_original_aspect_ratio=decrease:reset_sar=1"),
        ]);
        command.args(["-pix_fmt", "rgb24", "-c:v", "png", "-f", "image2pipe", "-"]);
        let side = usize::from(longest);
        captured(cancel, command, side * side * MOST_BYTES.0 + MOST_BYTES.1)
    }
}
