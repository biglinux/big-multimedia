//! The picture of a cut video that is to stay as it is: it is copied from key
//! frame to key frame, or encoded where it cannot be cut so.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, absolute};

use super::command::{MadeSound, Making, Pictures};
use super::parts::placed;
use super::source::VideoSource;
use super::{
    Loss, Picture, PictureCodec, PictureEncoding, Quality, Sound, Speed, Subtitles, Turn,
    VideoEntry, VideoFormat,
};
use crate::error::Result;
use crate::media::AudioTrack;
use crate::process::Cancel;
use crate::video_cut::{VideoCut, is_copied_sound, is_whole_frames, plan_picture_cut};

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
    /// Whether the picture that is to stay would have to be another one.
    fn changes_kept_picture(&self) -> bool {
        self.output.picture == Picture::Kept
            && self.output.subtitles != Subtitles::Alone
            && (self.film.is_some() || self.clip.changes_picture())
    }

    pub(super) fn cuts_kept_picture(&self) -> bool {
        self.output.picture == Picture::Kept
            && self.output.subtitles != Subtitles::Alone
            && self.film.is_none()
            && !self.clip.cuts.is_empty()
    }

    /// Whether `track` is copied in parts along with the picture. What
    /// loses nothing when it is encoded is cut to the sample instead.
    pub(super) fn cuts_kept_sound(&self, track: &AudioTrack) -> bool {
        let codec = track.codec.as_str();
        let is_lossless = matches!(codec, "flac" | "alac") || codec.starts_with("pcm_");
        self.cuts_kept_picture()
            && self.output.sound == Sound::Kept
            && self.output.format.keeps(track)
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

    /// With its sound encoded instead of copied.
    pub(super) fn with_new_sound(mut self) -> Self {
        self.output.sound = Sound::Encoded(self.output.format.own_encoding());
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
    /// and with a new picture where a copy of the source's cannot be as asked.
    pub(super) fn settled<'a>(&self, entry: &'a VideoEntry) -> Result<Cow<'a, VideoEntry>> {
        let entry = self.with_options(entry)?;
        let is_encoded = entry.changes_kept_picture()
            || self.loses_its_mirror(&entry)
            || (entry.cuts_kept_picture() && !self.can_be_cut(&entry)?);
        Ok(if is_encoded {
            Cow::Owned(entry.into_owned().encoded_again())
        } else {
            entry
        })
    }

    /// Whether the picture could only be turned as `entry` asks with a mark that
    /// players do not follow: mpv knows no mirrored picture in Matroska.
    fn loses_its_mirror(&self, entry: &VideoEntry) -> bool {
        entry.output.picture == Picture::Kept
            && entry.output.subtitles != Subtitles::Alone
            && entry.clip.turn != Turn::None
            && self.picture.is_mirrored
            && matches!(entry.output.format, VideoFormat::Mkv | VideoFormat::Webm)
    }

    /// Whether the picture can be copied in the parts of `entry`, as far as is
    /// known without reading its packets.
    fn can_be_cut(&self, entry: &VideoEntry) -> Result<bool> {
        let picture = &self.picture;
        Ok(match picture.codec.as_str() {
            "h264" | "hevc" => !picture.is_interlaced && !picture.is_dolby_vision,
            codec if is_whole_frames(codec) => true,
            // Only the first frame is sure to be a key frame.
            "av1" | "vp9" | "mpeg2video" | "mpeg4" if !picture.is_reordered => {
                let parts = placed(self, &entry.clip.cuts, entry.output.marked)?;
                matches!(parts[..], [only] if only.start <= 0.0)
            }
            _ => false,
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
            !entry.clip.left_out.contains(&track.stream) && entry.cuts_kept_sound(track)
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
        let pieces = cut.write_pieces(folder, self.cancel, self.tell)?;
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
