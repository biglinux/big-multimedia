//! The picture of a cut video that is to stay as it is: it is copied from key
//! frame to key frame, or encoded where it cannot be cut so.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, absolute};

use super::command::{MadeSound, Making, Pictures};
use super::parts::placed;
use super::source::VideoSource;
use super::{
    Loss, Picture, PictureCodec, PictureEncoding, Quality, Sound, Speed, Subtitles, VideoEntry,
    VideoFormat,
};
use crate::error::Result;
use crate::news::Step;
use crate::process::Cancel;
use crate::video_cut::{VideoCut, is_copied_sound, plan_picture_cut};

impl VideoFormat {
    /// How a picture that has to change is encoded in it, close to its source.
    fn own_picture(self) -> Picture {
        Picture::Encoded(PictureEncoding {
            codec: match self {
                Self::Webm => PictureCodec::Vp9,
                Self::Mp4 | Self::Mov | Self::Mkv => PictureCodec::H264,
            },
            is_large_in_hevc: false,
            is_forced: false,
            quality: Quality::High,
            speed: Speed::Fast,
            fit: None,
            rate: None,
        })
    }
}

impl VideoEntry {
    pub(super) fn cuts_kept_picture(&self) -> bool {
        self.output.picture == Picture::Kept
            && self.output.subtitles != Subtitles::Alone
            && self.film.is_none()
            && !self.clip.cuts.is_empty()
    }

    /// Whether sound in `codec` is copied in parts along with the picture. What
    /// loses nothing when it is encoded is cut to the sample instead.
    pub(super) fn cuts_kept_sound(&self, codec: &str) -> bool {
        let is_lossless = matches!(codec, "flac" | "alac") || codec.starts_with("pcm_");
        self.cuts_kept_picture()
            && self.output.sound == Sound::Kept
            && self.output.format.keeps_sound(codec)
            && is_copied_sound(codec)
            && !is_lossless
            && !self.changes_sound()
            && !self.output.options.changes_sound()
            && self.clip.sound_delay == 0.0
    }

    /// With a new picture instead of the one that was to stay.
    pub(super) fn encoded_again(mut self) -> Self {
        self.output.picture = self.output.format.own_picture();
        self
    }

    /// `losses` of a video made of it, whose picture `is_encoded`, with that
    /// itself where it was to stay.
    pub(super) fn all_lost(&self, is_encoded: bool, mut losses: BTreeSet<Loss>) -> BTreeSet<Loss> {
        if is_encoded && self.output.picture == Picture::Kept {
            losses.insert(Loss::PictureAsItWas);
        }
        losses
    }
}

impl VideoSource {
    /// `entry` as this source can become it: changed by its additional options,
    /// and with a new picture where the source's cannot be cut.
    pub(super) fn settled<'a>(&self, entry: &'a VideoEntry) -> Result<Cow<'a, VideoEntry>> {
        let entry = self.with_options(entry)?;
        let picture = &self.picture;
        let can_be_cut = matches!(picture.codec.as_str(), "h264" | "hevc")
            && !picture.is_interlaced
            && !picture.is_dolby_vision;
        Ok(if entry.cuts_kept_picture() && !can_be_cut {
            Cow::Owned(entry.into_owned().encoded_again())
        } else {
            entry
        })
    }

    /// How the picture of `entry`, which is [`Self::settled`], is cut where it
    /// stays. Without key frames to do it at, it gets a new one.
    pub(super) fn cut_kept<'a>(
        &self,
        entry: Cow<'a, VideoEntry>,
        cancel: &Cancel,
    ) -> Result<(Cow<'a, VideoEntry>, Option<VideoCut>)> {
        if !entry.cuts_kept_picture() {
            return Ok((entry, None));
        }
        let parts = placed(self, &entry.clip.cuts, entry.output.marked)?;
        let sounds = self.sounds().into_iter();
        let sounds = sounds.filter(|track| {
            !entry.clip.left_out.contains(&track.stream) && entry.cuts_kept_sound(&track.codec)
        });
        let sounds: Vec<_> = sounds.map(|track| track.stream).collect();
        Ok(
            match plan_picture_cut(&absolute(&self.path)?, &parts, &sounds, cancel)? {
                Ok(cut) => (entry, Some(cut)),
                Err(obstacle) => {
                    log::warn!("the picture is encoded, for it cannot be cut: {obstacle:?}");
                    (Cow::Owned(entry.into_owned().encoded_again()), None)
                }
            },
        )
    }
}

impl Making<'_> {
    /// Write the picture of `cut` to files in `folder`, and the sounds copied
    /// with it, by their streams in the source.
    pub(super) fn copied(
        &self,
        cut: &VideoCut,
        folder: &Path,
    ) -> Result<(Pictures, BTreeMap<u32, MadeSound>)> {
        let report = |fraction| (self.tell)(Step::at(fraction));
        let pieces = cut.write_pieces(folder, self.cancel, &report)?;
        let pictures = Pictures {
            path: pieces.picture,
            list: Some(pieces.pictures),
            sizes: Vec::new(),
            begins: 0.0,
            is_complete: true,
        };
        let sounds = pieces.sounds.into_iter().map(|sound| {
            let made = MadeSound {
                path: sound.list,
                begins: sound.begins,
            };
            (sound.stream, made)
        });
        Ok((pictures, sounds.collect()))
    }
}
