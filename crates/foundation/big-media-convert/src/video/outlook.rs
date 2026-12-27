//! What a video would become, told before anything is made of it.

use std::collections::BTreeSet;

use big_media_engines::media_files::extension;

use super::limit::Way;
use super::parts::{placed, seconds};
use super::picture::new_size;
use super::source::VideoSource;
use super::streams::Streams;
use super::{
    Loss, Picture, PictureCodec, PictureEncoding, Sound, Subtitles, Turn, VideoEntry, VideoFormat,
};
use crate::error::Result;

/// What a video would become, or the files of its subtitles alone.
#[derive(Debug, Clone, PartialEq)]
pub struct Outlook {
    /// The new picture; `None` where it is copied.
    pub picture: Option<NewPicture>,
    /// What the source has and the new file would not.
    pub losses: BTreeSet<Loss>,
    /// The source already is all that was asked for, except for its folder.
    pub is_same: bool,
    /// The size limit makes several files of it.
    pub is_split: bool,
    /// How long it lasts; `None` when the source does not say.
    pub seconds: Option<f64>,
    /// About how many bytes it takes. An encoder tells that of a picture only
    /// by encoding it.
    pub bytes: Option<u64>,
    /// How many subtitles become text files.
    pub subtitle_files: usize,
}

/// A picture that is encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewPicture {
    /// Its codec.
    pub codec: PictureCodec,
    /// Width and height as it is shown.
    pub size: (u32, u32),
}

impl VideoSource {
    /// What becomes of this video as `entry` asks.
    ///
    /// # Errors
    ///
    /// The format cannot hold the picture, or the picture cannot be encoded or
    /// cut as `entry` asks.
    pub fn outlook(&self, entry: &VideoEntry) -> Result<Outlook> {
        let entry = &*self.with_options(entry)?;
        let parts = placed(self, &entry.cuts, entry.output.marked)?;
        let lasts = if parts.is_empty() {
            self.seconds()
        } else {
            Some(seconds(&parts))
        };
        if entry.output.subtitles == Subtitles::Alone {
            let mut losses = BTreeSet::new();
            return Ok(Outlook {
                picture: None,
                is_same: false,
                is_split: false,
                seconds: lasts,
                bytes: None,
                subtitle_files: self.subtitles_kept(entry, &parts, &mut losses).len(),
                losses,
            });
        }
        let way = self.ways(entry).first().copied().unwrap_or(Way::One);
        let streams = self.streams(entry, &parts, way)?;
        let picture = match streams.picture {
            Picture::Encoded(encoding) => Some(self.new_picture(entry, &encoding)?),
            Picture::Kept => None,
        };
        Ok(Outlook {
            is_same: way == Way::One && self.is_already(entry, &streams),
            is_split: way != Way::One,
            seconds: lasts,
            subtitle_files: streams.beside.len(),
            bytes: match picture {
                Some(_) => None,
                None => self.copied_bytes(&streams),
            },
            losses: streams.losses,
            picture,
        })
    }

    pub(super) fn new_picture(
        &self,
        entry: &VideoEntry,
        encoding: &PictureEncoding,
    ) -> Result<NewPicture> {
        let (width, height) = new_size(&self.picture, entry, encoding)?;
        Ok(NewPicture {
            codec: encoding.codec,
            size: match entry.turn {
                Turn::None | Turn::Half => (width, height),
                Turn::Right | Turn::Left => (height, width),
            },
        })
    }

    /// Whether nothing is left to do for `entry`, whose tracks are `streams`.
    fn is_already(&self, entry: &VideoEntry, streams: &Streams<'_>) -> bool {
        let output = &entry.output;
        let keeps_subtitles = self.subtitles.is_empty()
            || output.subtitles == Subtitles::Inside
                && self
                    .subtitles
                    .iter()
                    .all(|track| !entry.left_out.contains(&track.stream));
        self.is_in(output.format)
            && output.options.is_empty()
            && streams.picture == Picture::Kept
            && entry.turn == Turn::None
            && output.sound == Sound::Kept
            && streams.sounds.len() == self.sounds().len()
            && streams.sounds.iter().all(|(_, sound)| sound.is_copy())
            && entry.sound_delay == 0.0
            && keeps_subtitles
    }

    /// Whether its file is of the kind `format`, by its content and its name.
    #[must_use]
    pub fn is_in(&self, format: VideoFormat) -> bool {
        let family = match format {
            VideoFormat::Mp4 | VideoFormat::Mov => "mp4",
            VideoFormat::Mkv | VideoFormat::Webm => "matroska",
        };
        self.media.format.split(',').any(|name| name == family)
            && extension(&self.path).as_deref() == Some(format.extension())
    }

    /// About the size of a file with the picture as it is and `streams`.
    pub(super) fn copied_bytes(&self, streams: &Streams<'_>) -> Option<u64> {
        let own: f64 = self
            .sounds()
            .iter()
            .filter_map(|track| self.media.audio(Some(track.stream)).ok())
            .map(|stream| super::streams::SoundAs::Copy.bits(stream))
            .sum();
        let new = self.sound_bits(&streams.sounds).ok()?;
        let more = (new - own) * self.seconds()? / 8.0;
        Some((self.bytes() as f64 + more).max(0.0) as u64)
    }
}
