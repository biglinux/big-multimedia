//! Which tracks of a source go into the new file, how, and what is lost.

use std::collections::BTreeSet;

use big_media_data::i18n::i18n;

use super::limit::Way;
use super::parts::{is_in_order, placed, seconds};
use super::picture::{is_deep, is_tone_mapped};
use super::source::{Cover, SubtitleTrack, VideoSource};
use super::{
    Look, Loss, Picture, PictureCodec, Quality, Sound, SoundCodec, SoundEncoding, Subtitles,
    VideoEntry, VideoFormat, VideoJob,
};
use crate::error::{Error, Result};
use crate::job::Channels;
use crate::media::{AudioTrack, Cut};

/// Under a size limit, sound that would take more than this part of a file gets
/// this many kbit/s for each track, which a picture needs more.
const MOST_FOR_SOUND: f64 = 0.25;
const LEAST_FOR_SOUND: u32 = 64;

/// The tracks of a new file.
#[derive(Debug)]
pub(super) struct Streams<'a> {
    pub(super) picture: Picture,
    pub(super) sounds: Vec<(AudioTrack, SoundAs)>,
    /// Each with FFmpeg's name of the codec it goes in, `copy` for its own.
    pub(super) subtitles: Vec<(&'a SubtitleTrack, &'static str)>,
    /// Subtitles for files beside the video.
    pub(super) beside: Vec<&'a SubtitleTrack>,
    pub(super) covers: Vec<&'a Cover>,
    pub(super) attachments: &'a [u32],
    pub(super) losses: BTreeSet<Loss>,
}

/// What becomes of a sound track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SoundAs {
    Copy,
    /// The same samples, by this encoder of FFmpeg.
    Lossless(&'static str),
    Encoded(SoundEncoding),
}

impl SoundAs {
    pub(super) fn is_copy(self) -> bool {
        self == Self::Copy
    }
}

impl VideoFormat {
    /// The end of the names of its files.
    #[must_use]
    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mov => "mov",
            Self::Mkv => "mkv",
            Self::Webm => "webm",
        }
    }

    /// Whether it holds a picture encoded with `codec`.
    #[must_use]
    pub fn takes(self, codec: PictureCodec) -> bool {
        match codec {
            PictureCodec::H264 | PictureCodec::Hevc => self != Self::Webm,
            PictureCodec::Av1 | PictureCodec::Vp9 => self != Self::Mov,
            PictureCodec::ProRes => matches!(self, Self::Mov | Self::Mkv),
        }
    }

    /// Whether it holds sound encoded with `codec`.
    #[must_use]
    pub fn takes_sound(self, codec: SoundCodec) -> bool {
        self.keeps_sound(codec.name())
    }

    /// Whether players find a picture of the codec FFmpeg calls `codec` in it.
    pub(super) fn keeps_picture(self, codec: &str) -> bool {
        let known: &[&str] = match self {
            Self::Mkv => return !codec.is_empty(),
            Self::Mp4 => &[
                "h264",
                "hevc",
                "av1",
                "vp9",
                "mpeg4",
                "mpeg2video",
                "mpeg1video",
                "mjpeg",
            ],
            Self::Mov => &[
                "h264",
                "hevc",
                "prores",
                "dnxhd",
                "mjpeg",
                "mpeg4",
                "mpeg2video",
                "mpeg1video",
                "rawvideo",
            ],
            Self::Webm => &["vp8", "vp9", "av1"],
        };
        known.contains(&codec)
    }

    fn keeps_sound(self, codec: &str) -> bool {
        // The byte order of a disc, which only its own files have.
        let is_disc_pcm = matches!(codec, "pcm_bluray" | "pcm_dvd");
        match self {
            Self::Mkv => !is_disc_pcm && codec != "nellymoser",
            Self::Mp4 => matches!(
                codec,
                "aac" | "ac3" | "eac3" | "alac" | "mp3" | "mp2" | "opus" | "flac" | "dts"
            ),
            Self::Mov => {
                matches!(codec, "aac" | "ac3" | "eac3" | "alac" | "mp3" | "mp2")
                    || codec.starts_with("pcm_") && !is_disc_pcm
            }
            Self::Webm => matches!(codec, "opus" | "vorbis"),
        }
    }

    /// The codec for sound it cannot hold as it is.
    fn own_sound(self) -> SoundCodec {
        match self {
            Self::Webm => SoundCodec::Opus,
            Self::Mp4 | Self::Mov | Self::Mkv => SoundCodec::Aac,
        }
    }

    /// The closest to sound in `codec` that can be written once it changed.
    fn changed_sound(self, codec: &str) -> SoundAs {
        let is_pcm = codec.starts_with("pcm_");
        let is_lossless = is_pcm || ["flac", "alac", "truehd", "mlp", "wavpack"].contains(&codec);
        match self {
            Self::Mkv if is_lossless => SoundAs::Lossless("flac"),
            Self::Mov if is_pcm && (codec.contains("16") || codec.contains('8')) => {
                SoundAs::Lossless("pcm_s16le")
            }
            Self::Mov if is_pcm => SoundAs::Lossless("pcm_s24le"),
            Self::Mp4 if codec == "flac" => SoundAs::Lossless("flac"),
            Self::Mp4 | Self::Mov if codec == "alac" => SoundAs::Lossless("alac"),
            _ => {
                let own = [SoundCodec::Aac, SoundCodec::Opus, SoundCodec::Ac3];
                let same = own.into_iter().find(|own| own.name() == codec);
                SoundAs::Encoded(SoundEncoding {
                    codec: same
                        .filter(|same| self.takes_sound(*same))
                        .unwrap_or(self.own_sound()),
                    bitrate: None,
                    channels: None,
                })
            }
        }
    }

    /// The codec `track` goes in, if it has a place for it.
    fn subtitles(self, track: &SubtitleTrack) -> Option<&'static str> {
        let drawn = [
            "hdmv_pgs_subtitle",
            "hdmv_text_subtitle",
            "dvd_subtitle",
            "dvb_subtitle",
            "arib_caption",
        ];
        match (self, track.codec.as_str()) {
            (Self::Mkv, "mov_text" | "text") => Some("subrip"),
            (Self::Mkv, codec) => (track.is_text() || drawn.contains(&codec)).then_some("copy"),
            (Self::Mp4 | Self::Mov, _) => track.is_text().then_some("mov_text"),
            (Self::Webm, _) => track.is_text().then_some("webvtt"),
        }
    }

    fn takes_cover(self, cover: &Cover) -> bool {
        matches!(self, Self::Mp4 | Self::Mkv) && matches!(cover.codec.as_str(), "mjpeg" | "png")
    }
}

impl VideoSource {
    /// What the source has and the file `job` makes of it would not.
    ///
    /// # Errors
    ///
    /// The format cannot hold the picture, or the picture cannot be encoded or
    /// cut as `entry` and `job` ask.
    pub fn losses(&self, entry: &VideoEntry, job: &VideoJob) -> Result<BTreeSet<Loss>> {
        let parts = placed(self, &entry.cuts, job.cuts)?;
        let way = self.ways(entry, job).first().copied();
        let streams = self.streams(entry, job, &parts, way.unwrap_or(Way::One))?;
        Ok(streams.losses)
    }

    /// `parts` are those of `entry` to keep, in the order of the new file.
    pub(super) fn streams(
        &self,
        entry: &VideoEntry,
        job: &VideoJob,
        parts: &[Cut],
        way: Way,
    ) -> Result<Streams<'_>> {
        let output = &job.output;
        let format = output.format;
        let is_cut = !parts.is_empty();
        let is_changed = is_cut || job.changes_sound();
        let picture = self.picture_on(way, entry, job);
        let mut losses = self.picture_losses(entry, picture, format)?;
        if is_cut && picture == Picture::Kept {
            return Err(Error::new(i18n(
                "A picture that stays as it is cannot be cut here. Choose a picture format.",
            )));
        }

        let mut sounds = Vec::new();
        for track in self.sounds() {
            let sound = match output.sound {
                Sound::None => {
                    losses.insert(Loss::Sound);
                    continue;
                }
                Sound::Encoded(encoding) if format.takes_sound(encoding.codec) => {
                    SoundAs::Encoded(encoding)
                }
                Sound::Encoded(_) => {
                    return Err(Error::new(i18n(
                        "This format cannot hold the sound chosen. Choose another format or sound.",
                    )));
                }
                Sound::Kept if !is_changed && format.keeps_sound(&track.codec) => SoundAs::Copy,
                Sound::Kept => {
                    let sound = format.changed_sound(&track.codec);
                    if !is_changed && matches!(sound, SoundAs::Encoded(_)) {
                        losses.insert(Loss::SoundAsItWas(track.stream));
                    }
                    sound
                }
            };
            sounds.push((track, sound));
        }
        if let Some(limit) = output.limit.filter(|_| way == Way::One) {
            let seconds = if is_cut {
                seconds(parts)
            } else {
                self.seconds().unwrap_or(0.0)
            };
            let room = limit.bytes as f64 * 8.0 / seconds.max(1.0);
            if self.sound_bits(&sounds)? > room * MOST_FOR_SOUND {
                for (track, sound) in &mut sounds {
                    if !is_changed && output.sound == Sound::Kept {
                        losses.insert(Loss::SoundAsItWas(track.stream));
                    }
                    *sound = SoundAs::Encoded(SoundEncoding {
                        codec: format.own_sound(),
                        bitrate: Some(LEAST_FOR_SOUND),
                        channels: (track.channels > 2).then_some(Channels::Stereo),
                    });
                }
            }
        }

        let (mut subtitles, mut beside) = (Vec::new(), Vec::new());
        let can_follow = is_in_order(parts);
        for track in &self.subtitles {
            let codec = match output.subtitles {
                // Pictures do not say how long they are shown.
                _ if is_cut && !(can_follow && track.is_text()) => None,
                Subtitles::Inside => format.subtitles(track),
                Subtitles::Beside => track.is_text().then_some("subrip"),
                Subtitles::None => None,
            };
            let Some(codec) = codec else {
                losses.insert(Loss::Subtitles(track.index));
                continue;
            };
            if track.has_style() && codec != "copy" {
                losses.insert(Loss::SubtitleStyle(track.index));
            }
            if output.subtitles == Subtitles::Beside {
                beside.push(track);
            } else {
                subtitles.push((track, codec));
            }
        }

        let covers: Vec<_> = self
            .covers
            .iter()
            .filter(|cover| format.takes_cover(cover))
            .collect();
        let takes_files = format == VideoFormat::Mkv;
        let left_out = [
            (Loss::OtherTracks, self.has_other_tracks),
            (Loss::Covers, covers.len() < self.covers.len()),
            (
                Loss::Attachments,
                !takes_files && !self.attachments.is_empty(),
            ),
            (
                Loss::Timecode,
                (is_cut || way != Way::One || format == VideoFormat::Mp4) && self.has_timecode,
            ),
            (Loss::CameraData, self.has_camera_data),
        ];
        losses.extend(left_out.iter().filter(|(_, is)| *is).map(|(loss, _)| *loss));
        Ok(Streams {
            picture,
            sounds,
            subtitles,
            beside,
            covers,
            attachments: if takes_files { &self.attachments } else { &[] },
            losses,
        })
    }

    /// About how many bits each second of `sounds` takes.
    fn sound_bits(&self, sounds: &[(AudioTrack, SoundAs)]) -> Result<f64> {
        let mut bits = 0.0;
        for (track, sound) in sounds {
            bits += sound.bits(self.media.audio(Some(track.stream))?);
        }
        Ok(bits)
    }

    fn picture_losses(
        &self,
        entry: &VideoEntry,
        picture: Picture,
        format: VideoFormat,
    ) -> Result<BTreeSet<Loss>> {
        let mut losses = BTreeSet::new();
        let Picture::Encoded(encoding) = picture else {
            if entry.crop.is_some() || entry.is_mirrored || entry.look != Look::NONE {
                return Err(Error::new(i18n(
                    "A picture that stays as it is can only be turned. Choose a picture format to change it.",
                )));
            }
            if !format.keeps_picture(&self.picture.codec) {
                return Err(Error::new(i18n(
                    "This format cannot hold the picture as it is. Choose MKV, or a picture format.",
                )));
            }
            return Ok(losses);
        };
        if !format.takes(encoding.codec) {
            return Err(Error::new(i18n(
                "This format cannot hold the picture chosen. Choose another format or picture.",
            )));
        }
        if self.picture.is_only_dolby_vision {
            return Err(Error::new(i18n(
                "The colors of this picture exist only in Dolby Vision, which cannot be encoded again. Keep the picture as it is.",
            )));
        }
        if is_tone_mapped(self.picture.range(entry.brightness), encoding.codec) {
            losses.insert(Loss::HighDynamicRange);
        } else if self.picture.has_scene_brightness {
            losses.insert(Loss::SceneBrightness);
        }
        let is_kept_transparent =
            encoding.codec == PictureCodec::ProRes && encoding.quality == Quality::Highest;
        let is_changed = entry.look != Look::NONE;
        if self.picture.has_transparency() && (is_changed || !is_kept_transparent) {
            losses.insert(Loss::Transparency);
        }
        if self.picture.is_deep() && entry.look.is_coarse() && is_deep(encoding.codec) {
            losses.insert(Loss::FineShades);
        }
        Ok(losses)
    }
}
