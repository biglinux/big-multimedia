//! One picture of a video, to show before it is converted.

use big_media_data::media_probe::LOCAL_INPUT_PROTOCOLS;

use super::{VideoSource, parts};
use crate::error::Result;
use crate::media::Cut;
use crate::process::{Cancel, captured};
use crate::render::ffmpeg;

/// Most videos show what they are about by then, of their length.
const PLACE: f64 = 0.3;
/// Bytes of a picture for each of its pixels, and of what is around them.
const MOST_BYTES: (usize, usize) = (4, 1 << 16);

impl VideoSource {
    /// A picture of the video as it is shown, as PNG, with no side over
    /// `longest` pixels, from the parts in `kept`, or from anywhere where it
    /// is empty. Blocks while FFmpeg reads it.
    ///
    /// # Errors
    ///
    /// FFmpeg cannot read the picture or is not installed, or `cancel` was
    /// asked for.
    pub fn still(&self, longest: u16, kept: &[Cut], cancel: &Cancel) -> Result<Vec<u8>> {
        let mut command = ffmpeg()?;
        if !self.is_photo() {
            let place = if kept.is_empty() {
                // The key frame before is quick to find and to decode; FFmpeg
                // would drop it for its time without a new one.
                command.args(["-skip_frame", "nokey", "-noaccurate_seek"]);
                self.seconds().unwrap_or(0.0) * PLACE
            } else {
                parts::place(kept, PLACE)
            };
            command.args(["-ss", &format!("{place:.3}")]);
        } else if self.picture.codec == "mjpeg" {
            // JPEG decodes to a half, a quarter or an eighth in less time.
            let (width, height) = self.picture.stored;
            let times = width.max(height) / u32::from(longest).max(1);
            let halved = times.checked_ilog2().unwrap_or(0).min(3);
            command.args(["-lowres", &halved.to_string()]);
        }
        command
            .args(LOCAL_INPUT_PROTOCOLS)
            .arg("-i")
            .arg(&self.path);
        let filters = format!(
            "setpts=N,scale={longest}:{longest}:force_original_aspect_ratio=decrease:reset_sar=1"
        );
        match self.picture.tiles {
            None => {
                command.args(["-map", &format!("0:{}", self.picture.index)]);
                command.args(["-vf", &filters]);
            }
            Some(group) => {
                let filters = format!("[0:g:{group}]loop=1:1,{filters}[picture]");
                command.args(["-filter_complex", &filters, "-map", "[picture]"]);
            }
        }
        command.args(["-frames:v", "1"]);
        let pixels = if self.picture.has_transparency() {
            "rgba"
        } else {
            "rgb24"
        };
        command.args(["-pix_fmt", pixels, "-c:v", "png", "-f", "image2pipe", "-"]);
        let side = usize::from(longest);
        captured(cancel, command, side * side * MOST_BYTES.0 + MOST_BYTES.1)
    }
}
