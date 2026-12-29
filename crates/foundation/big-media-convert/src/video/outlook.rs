//! What a conversion would do to a video and what it would lose, known before
//! it runs.

use std::borrow::Borrow;
use std::collections::BTreeSet;

use big_media_data::i18n::i18n;
use big_media_engines::media_files::extension;

use super::limit::Way;
use super::parts::Shown;
use super::picture::new_size;
use super::queue::{only_part, shown};
use super::source::VideoSource;
use super::streams::{SoundAs, Streams};
use super::{
    Loss, Picture, PictureCodec, PictureEncoding, Sound, Subtitles, Turn, VideoEntry, VideoFormat,
};
use crate::error::Result;
use crate::filters::invalid;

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

impl VideoEntry {
    /// Why removing originals leaves `source`, that of a new file with `losses`;
    /// `None` when the file is all there is to keep of it.
    #[must_use]
    pub fn reason_to_stay(&self, losses: &BTreeSet<Loss>, source: &VideoSource) -> Option<String> {
        let clip = &self.clip;
        if self.film.is_some() {
            return Some(i18n(
                "The new video is made of several, so their originals were kept.",
            ));
        }
        let is_part = !clip.cuts.is_empty() || self.output.options.has_stretch();
        if is_part || self.output.subtitles == Subtitles::Alone {
            return Some(only_part());
        }
        if !losses.is_subset(&self.accepted) {
            let told = Loss::all_told(losses.difference(&self.accepted), source.subtitles());
            let told = told.join(" ");
            return Some(i18n("{losses} The original was kept.").replace("{losses}", &told));
        }
        if clip.crop.is_some() && !clip.is_borderless {
            return Some(i18n(
                "The new video has only a part of the picture, so the original was kept.",
            ));
        }
        if clip.sound_delay != 0.0 {
            return Some(i18n(
                "The sound of the new video was moved, which cuts one of its ends, so the original was kept.",
            ));
        }
        if self.output.may_leave_out() {
            return Some(i18n(
                "The additional options may leave something out, so the original was kept.",
            ));
        }
        if self.music.is_some() {
            return Some(i18n(
                "The new video has a song over the sound, so the original was kept.",
            ));
        }
        if !clip.covers.is_empty() {
            return Some(i18n(
                "The new video hides a part of the picture, so the original was kept.",
            ));
        }
        (!clip.overlays.is_empty()).then(|| {
            i18n("The new video has something over the picture, so the original was kept.")
        })
    }

    /// What becomes of `sources`, its clips in order.
    ///
    /// # Errors
    ///
    /// There are not as many as it has clips, the format cannot hold the picture,
    /// or the picture cannot be encoded or cut as asked.
    pub fn outlook<Source: Borrow<VideoSource>>(&self, sources: &[Source]) -> Result<Outlook> {
        if sources.len() != self.clips().count() {
            return Err(invalid());
        }
        let source = sources[0].borrow();
        let entry = &*source.settled(self)?;
        let clips = &shown(entry, sources, &[])?;
        let parts = &clips[0].parts;
        let is_known = |shown: &Shown<'_>| {
            let Shown { clip, source, .. } = shown;
            source.is_photo() || source.seconds().is_some() || !clip.cuts.is_empty()
        };
        let lasts = clips.iter().all(is_known);
        let lasts = lasts.then(|| clips.iter().map(Shown::seconds).sum());
        if entry.output.subtitles == Subtitles::Alone {
            let mut losses = BTreeSet::new();
            return Ok(Outlook {
                picture: None,
                is_same: false,
                is_split: false,
                seconds: lasts,
                bytes: None,
                subtitle_files: source.subtitles_kept(entry, parts, &mut losses).len(),
                losses,
            });
        }
        let way = source.ways(entry).first().copied().unwrap_or(Way::One);
        let streams = Streams::of(entry, clips, way)?;
        let picture = match streams.picture {
            Picture::Encoded(encoding) => Some(source.new_picture(entry, &encoding)?),
            Picture::Kept => None,
        };
        Ok(Outlook {
            is_same: way == Way::One && source.is_already(entry, &streams),
            is_split: way != Way::One,
            seconds: lasts,
            subtitle_files: streams.beside.len(),
            bytes: match picture {
                Some(_) => None,
                None => source.copied_bytes(&streams, clips[0].seconds()),
            },
            losses: self.all_lost(picture.is_some(), streams.losses),
            picture,
        })
    }
}

impl VideoSource {
    pub(super) fn new_picture(
        &self,
        entry: &VideoEntry,
        encoding: &PictureEncoding,
    ) -> Result<NewPicture> {
        let (width, height) = new_size(&self.picture, entry, encoding)?;
        Ok(NewPicture {
            codec: encoding.codec,
            // A film has its own shape, however its clips are turned.
            size: match entry.clip.turn {
                Turn::Right | Turn::Left if entry.film.is_none() => (height, width),
                _ => (width, height),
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
                    .all(|track| !entry.clip.left_out.contains(&track.stream));
        self.is_in(output.format)
            && output.options.is_empty()
            && streams.picture == Picture::Kept
            && entry.clip.cuts.is_empty()
            && entry.clip.turn == Turn::None
            && output.sound == Sound::Kept
            && streams.sounds.len() == self.sounds().len()
            && streams.sounds.iter().all(|(_, sound)| sound.is_copy())
            && entry.clip.sound_delay == 0.0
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

    /// About the size of a file that has `streams`, the picture as it is, for
    /// `kept` seconds.
    pub(super) fn copied_bytes(&self, streams: &Streams<'_>, kept: f64) -> Option<u64> {
        let own = self
            .sounds()
            .into_iter()
            .map(|track| (track, SoundAs::Copy));
        let own: Vec<_> = own.collect();
        let bits = self.sound_bits(&streams.sounds) - self.sound_bits(&own);
        let own_bits = self.bytes() as f64 * 8.0 / self.seconds()?;
        Some(((own_bits + bits) * kept / 8.0).max(0.0) as u64)
    }
}
