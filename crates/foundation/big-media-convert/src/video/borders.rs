//! The black borders of a picture.

use std::iter;

use big_media_data::media_probe::LOCAL_INPUT_PROTOCOLS;

use super::{Crop, VideoSource};
use crate::error::Result;
use crate::process::{Cancel, captured};
use crate::render::ffmpeg;

/// Places looked at, spread over the video. What any of them shows is kept.
const PLACES: u32 = 8;
/// Fewer frames that differ than this are too few to tell a border from a dark
/// scene.
const ENOUGH: usize = 4;
/// Seconds looked at whole, from the start, when the places show too few.
const START: &str = "60";
/// How bright a border may be, of 1: black is written as 0.063.
const DARKEST: &str = "0.094";
/// Two sides with fewer pixels than this between them are no borders: a codec
/// adds as many to make up its blocks.
const LEAST: u32 = 16;
/// Bytes FFmpeg writes of the frames.
const MOST_TOLD: usize = 4 << 20;

impl VideoSource {
    /// The picture without its black borders, or `None` when it has none.
    /// Blocks while FFmpeg looks at a few frames.
    ///
    /// # Errors
    ///
    /// FFmpeg cannot read the picture or is not installed, or `cancel` was
    /// asked for.
    pub fn without_borders(&self, cancel: &Cancel) -> Result<Option<Crop>> {
        let every = self.seconds().unwrap_or(0.0) / f64::from(PLACES);
        if every > 0.0 {
            let middles = (0..PLACES).map(|place| every * (f64::from(place) + 0.5));
            // The key frame before each place is quick to find and to decode.
            let quick = ["-skip_frame", "nokey", "-noaccurate_seek", "-t", "0.2"];
            let told = self.look(cancel, middles, &quick)?;
            let frames = told.lines().filter(|line| line.starts_with("frame:"));
            if frames.count() >= ENOUGH {
                return Ok(self.inside(&told));
            }
        }
        let told = self.look(cancel, iter::once(0.0), &["-t", START])?;
        Ok(self.inside(&told))
    }

    /// What FFmpeg says of the frames that differ, read with `options` from
    /// each of `starts`.
    fn look(
        &self,
        cancel: &Cancel,
        starts: impl Iterator<Item = f64>,
        options: &[&str],
    ) -> Result<String> {
        let mut command = ffmpeg()?;
        let mut graph = String::new();
        let mut count = 0;
        for start in starts {
            command.args(options).args(LOCAL_INPUT_PROTOCOLS);
            command.args(["-ss", &format!("{start:.3}"), "-an", "-sn", "-dn"]);
            command.arg("-i").arg(&self.path);
            graph += &format!("[{count}:{}]", self.picture.index);
            count += 1;
        }
        graph += &format!(
            "concat=n={count},mpdecimate,cropdetect=limit={DARKEST}:round=2:skip=0:reset=0,metadata=print:file=-,setpts=N"
        );
        command.args(["-filter_complex", &graph, "-f", "null", "-"]);
        let told = captured(cancel, command, MOST_TOLD)?;
        Ok(String::from_utf8_lossy_owned(told))
    }

    /// What the last frame in `told` says of itself and all before it.
    fn inside(&self, told: &str) -> Option<Crop> {
        let last = |name: &str| {
            let mut lines = told.lines().rev();
            let found = lines.find_map(|line| line.strip_prefix(name))?;
            // Below 0 where every frame was black.
            found.parse::<u32>().ok()
        };
        let (width, height) = self.size();
        let side = |from: Option<u32>, long: Option<u32>, whole: u32| {
            let (from, long) = (from?, long.filter(|long| *long > 0)?);
            let is_inside = from.checked_add(long)? <= whole;
            let has_border = is_inside && whole - long >= LEAST;
            Some(if has_border { (from, long) } else { (0, whole) })
        };
        let (left, kept_width) = side(
            last("lavfi.cropdetect.x="),
            last("lavfi.cropdetect.w="),
            width,
        )?;
        let (top, kept_height) = side(
            last("lavfi.cropdetect.y="),
            last("lavfi.cropdetect.h="),
            height,
        )?;
        let crop = Crop {
            left,
            top,
            width: kept_width,
            height: kept_height,
        };
        ((kept_width, kept_height) != (width, height)).then_some(crop)
    }
}
