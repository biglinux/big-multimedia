//! Which tracks of a source go into the new file, how, and what is lost.

use std::collections::BTreeSet;

use big_media_data::i18n::i18n;

use super::picture::is_tone_mapped;
use super::source::{Cover, SubtitleTrack, VideoSource};
use super::{
    Loss, Picture, PictureCodec, Quality, Sound, SoundCodec, SoundEncoding, Subtitles, VideoEntry,
    VideoFormat, VideoOutput,
};
use crate::error::{Error, Result};
use crate::media::AudioTrack;

/// The tracks of a new file besides its picture.
#[derive(Debug)]
pub(super) struct Streams<'a> {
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
    /// The same samples: they are PCM the format has no form of.
    Flac,
    Encoded(SoundEncoding),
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
    /// What the source has and the file made of it would not.
    ///
    /// # Errors
    ///
    /// The format cannot hold the picture, or the picture cannot be encoded
    /// as `entry` and `output` ask.
    pub fn losses(&self, entry: &VideoEntry, output: &VideoOutput) -> Result<BTreeSet<Loss>> {
        Ok(self.streams(entry, output)?.losses)
    }

    pub(super) fn streams(&self, entry: &VideoEntry, output: &VideoOutput) -> Result<Streams<'_>> {
        let format = output.format;
        let mut losses = self.picture_losses(entry, output)?;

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
                Sound::Kept if format.keeps_sound(&track.codec) => SoundAs::Copy,
                Sound::Kept if format == VideoFormat::Mkv && track.codec.starts_with("pcm_") => {
                    SoundAs::Flac
                }
                Sound::Kept => {
                    losses.insert(Loss::SoundAsItWas(track.stream));
                    SoundAs::Encoded(SoundEncoding {
                        codec: format.own_sound(),
                        bitrate: None,
                        channels: None,
                    })
                }
            };
            sounds.push((track, sound));
        }

        let (mut subtitles, mut beside) = (Vec::new(), Vec::new());
        for track in &self.subtitles {
            let codec = match output.subtitles {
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
                format == VideoFormat::Mp4 && self.has_timecode,
            ),
            (Loss::CameraData, self.has_camera_data),
        ];
        losses.extend(left_out.iter().filter(|(_, is)| *is).map(|(loss, _)| *loss));
        Ok(Streams {
            sounds,
            subtitles,
            beside,
            covers,
            attachments: if takes_files { &self.attachments } else { &[] },
            losses,
        })
    }

    fn picture_losses(&self, entry: &VideoEntry, output: &VideoOutput) -> Result<BTreeSet<Loss>> {
        let mut losses = BTreeSet::new();
        let Picture::Encoded(encoding) = output.picture else {
            if entry.crop.is_some() || entry.is_mirrored {
                return Err(Error::new(i18n(
                    "A picture that stays as it is can only be turned. Choose a picture format to change it.",
                )));
            }
            if !output.format.keeps_picture(&self.picture.codec) {
                return Err(Error::new(i18n(
                    "This format cannot hold the picture as it is. Choose MKV, or a picture format.",
                )));
            }
            return Ok(losses);
        };
        if !output.format.takes(encoding.codec) {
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
        if self.picture.has_transparency() && !is_kept_transparent {
            losses.insert(Loss::Transparency);
        }
        Ok(losses)
    }
}
