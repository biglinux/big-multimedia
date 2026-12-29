//! Which tracks of a source go into the new file, how, and what is lost.

use std::collections::BTreeSet;

use big_media_data::i18n::i18n;

use super::limit::Way;
use super::parts::{Shown, seconds};
use super::picture::{can_be_deep, is_tone_mapped};
use super::source::{Cover, SubtitleTrack, VideoSource};
use super::{
    Clip, Look, Loss, Picture, PictureCodec, PictureEncoding, Quality, SizeLimit, Sound,
    SoundCodec, SoundEncoding, Subtitles, VideoEntry, VideoFormat, VideoOutput,
};
use crate::error::{Error, Result};
use crate::filters::invalid;
use crate::job::Channels;
use crate::media::{AudioTrack, Cut};

/// Under a size limit, sound that would take more than this part of a file gets
/// this many kbit/s for each track, which a picture needs more.
const MOST_FOR_SOUND: f64 = 0.25;
const LEAST_FOR_SOUND: u32 = 64;
/// In Hz, for MP3 and MP2 in MP4.
const LEAST_MP3_RATE: u32 = 16_000;
/// In Hz: every codec takes it, and phones record in it.
const FILM_SOUND_RATE: u32 = 48_000;

/// The tracks of a new file.
#[derive(Debug)]
pub(super) struct Streams<'a> {
    pub(super) picture: Picture,
    pub(super) sounds: Vec<(AudioTrack, SoundAs)>,
    /// The one sound is made of what is added, and nothing of the source is heard.
    pub(super) is_only_added: bool,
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
                "dvvideo",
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

    /// Whether it holds `track` as it is.
    pub(super) fn keeps(self, track: &AudioTrack) -> bool {
        // MP3 below it is an extension that the standard of MP4 does not have.
        let is_too_slow = matches!(track.codec.as_str(), "mp3" | "mp2")
            && track.sample_rate < LEAST_MP3_RATE
            && self == Self::Mp4;
        !is_too_slow && self.keeps_sound(&track.codec)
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

    pub(super) fn own_encoding(self) -> SoundEncoding {
        SoundEncoding {
            codec: self.own_sound(),
            bitrate: None,
            channels: None,
        }
    }

    /// A track that had `channels`, where the picture needs the room more.
    fn least_sound(self, channels: u32) -> SoundAs {
        SoundAs::Encoded(SoundEncoding {
            codec: self.own_sound(),
            bitrate: Some(LEAST_FOR_SOUND),
            channels: (channels > 2).then_some(Channels::Stereo),
        })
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
    pub(super) fn subtitles(self, track: &SubtitleTrack) -> Option<&'static str> {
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

impl SizeLimit {
    /// Whether sound of `bits` a second leaves too little of a file that lasts
    /// `seconds` to its picture.
    fn is_filled_by(self, bits: f64, seconds: f64) -> bool {
        bits > self.bytes as f64 * 8.0 / seconds.max(1.0) * MOST_FOR_SOUND
    }
}

impl<'a> Streams<'a> {
    /// The tracks of the file that `clips` become as `entry` asks.
    pub(super) fn of(entry: &VideoEntry, clips: &[Shown<'a>], way: Way) -> Result<Self> {
        let Shown { source, parts, .. } = &clips[0];
        if entry.film.is_none() {
            return source.streams(entry, parts, way);
        }
        let output = &entry.output;
        let Picture::Encoded(encoding) = source.picture_on(way, entry) else {
            return Err(invalid());
        };
        let mut losses = BTreeSet::new();
        for Shown { clip, source, .. } in clips {
            losses.extend(source.encoding_losses(clip, encoding, output.format, true)?);
            let stays = |stream| !clip.left_out.contains(&stream);
            if output.subtitles != Subtitles::None
                && source.subtitles().iter().any(|track| stays(track.stream))
            {
                losses.insert(Loss::FilmSubtitles);
            }
            let heard = source.sounds().into_iter();
            if output.sound != Sound::None && heard.filter(|track| stays(track.stream)).count() > 1
            {
                losses.insert(Loss::FilmSounds);
            }
        }
        let mut sounds = Vec::new();
        let tracks: Vec<_> = clips.iter().filter_map(Shown::sound).collect();
        let most = tracks.iter().map(|track| track.channels).max();
        let own = most.zip(output.film_sound()?);
        if let Some((most, chosen)) = own {
            let channels = if most == 1 && !entry.adds_sound() {
                Channels::Mono
            } else {
                Channels::Stereo
            };
            sounds.push(made_sound(chosen, channels));
        } else if entry.adds_sound() {
            sounds.push(output.only_added()?);
        }
        let seconds = clips.iter().map(Shown::seconds).sum();
        if let Some(limit) = output.limit.filter(|_| way == Way::One)
            && limit.is_filled_by(source.sound_bits(&sounds), seconds)
        {
            for (track, sound) in &mut sounds {
                *sound = output.format.least_sound(track.channels);
            }
        }
        Ok(Self {
            picture: Picture::Encoded(encoding),
            sounds,
            is_only_added: own.is_none() && entry.adds_sound(),
            subtitles: Vec::new(),
            beside: Vec::new(),
            covers: Vec::new(),
            attachments: &[],
            losses,
        })
    }
}

impl VideoOutput {
    /// How the sound of a film is encoded, if it has any.
    fn film_sound(&self) -> Result<Option<SoundEncoding>> {
        match self.sound {
            Sound::None => Ok(None),
            Sound::Encoded(encoding) if self.format.takes_sound(encoding.codec) => {
                Ok(Some(encoding))
            }
            Sound::Encoded(_) => Err(unheld_sound()),
            Sound::Kept => Ok(Some(self.format.own_encoding())),
        }
    }

    /// The sound of a video of which nothing but what is added is heard.
    fn only_added(&self) -> Result<(AudioTrack, SoundAs)> {
        let chosen = self.film_sound()?;
        let chosen = chosen.unwrap_or(self.format.own_encoding());
        Ok(made_sound(chosen, Channels::Stereo))
    }
}

/// A sound that is no track of a source, in the channels `chosen` asks for or in
/// `common`.
fn made_sound(chosen: SoundEncoding, common: Channels) -> (AudioTrack, SoundAs) {
    let channels = chosen.channels.unwrap_or(common);
    let track = AudioTrack {
        stream: 0,
        codec: String::new(),
        sample_rate: FILM_SOUND_RATE,
        channels: channels as u32,
        language: String::new(),
        title: String::new(),
        seconds: None,
        later: 0.0,
    };
    let sound = SoundEncoding {
        channels: Some(channels),
        ..chosen
    };
    (track, SoundAs::Encoded(sound))
}

fn unheld_sound() -> Error {
    Error::new(i18n(
        "This format cannot hold the audio codec chosen. Choose another format or codec.",
    ))
}

impl VideoSource {
    /// `parts` are those of `entry` to keep, in the order of the new file.
    fn streams(&self, entry: &VideoEntry, parts: &[Cut], way: Way) -> Result<Streams<'_>> {
        let output = &entry.output;
        let format = output.format;
        let is_cut = !parts.is_empty();
        let is_changed = is_cut || entry.changes_sound() || output.options.changes_sound();
        let picture = self.picture_on(way, entry);
        let mut losses = self.picture_losses(entry, picture, format)?;
        let mut sounds = Vec::new();
        let is_muted = output.effects.volume == 0.0 || entry.clip.effects.volume == 0.0;
        if is_muted && !self.sounds().is_empty() {
            losses.insert(Loss::Sound);
        }
        for track in self.sounds() {
            if entry.clip.left_out.contains(&track.stream) && output.sound != Sound::None {
                losses.insert(Loss::SoundTrack(track.stream));
                continue;
            }
            let sound = match output.sound {
                Sound::None => {
                    losses.insert(Loss::Sound);
                    continue;
                }
                Sound::Encoded(encoding) if format.takes_sound(encoding.codec) => {
                    SoundAs::Encoded(encoding)
                }
                Sound::Encoded(_) => return Err(unheld_sound()),
                Sound::Kept if !is_changed && format.keeps(&track) => SoundAs::Copy,
                Sound::Kept if entry.cuts_kept_sound(&track) => SoundAs::Copy,
                Sound::Kept => {
                    let sound = format.changed_sound(&track.codec);
                    if (!is_changed || entry.cuts_kept_picture())
                        && matches!(sound, SoundAs::Encoded(_))
                    {
                        losses.insert(Loss::SoundAsItWas(track.stream));
                    }
                    sound
                }
            };
            sounds.push((track, sound));
        }
        let is_only_added = sounds.is_empty() && entry.adds_sound();
        if is_only_added {
            sounds.push(output.only_added()?);
        } else if entry.adds_sound() {
            // What is added has two.
            let first = &mut sounds[0].0;
            first.channels = first.channels.max(2);
        }
        if let Some(limit) = output.limit.filter(|_| way == Way::One) {
            let seconds = if is_cut {
                seconds(parts)
            } else {
                self.seconds().unwrap_or(0.0)
            };
            if limit.is_filled_by(self.sound_bits(&sounds), seconds) {
                for (track, sound) in &mut sounds {
                    if !is_changed && output.sound == Sound::Kept {
                        losses.insert(Loss::SoundAsItWas(track.stream));
                    }
                    *sound = format.least_sound(track.channels);
                }
            }
        }

        let kept = self.subtitles_kept(entry, parts, &mut losses);
        let (subtitles, beside) = if output.subtitles == Subtitles::Beside {
            let tracks = kept.into_iter().map(|(track, _)| track);
            (Vec::new(), tracks.collect())
        } else {
            (kept, Vec::new())
        };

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
            is_only_added,
            subtitles,
            beside,
            covers,
            attachments: if takes_files { &self.attachments } else { &[] },
            losses,
        })
    }

    /// About how many bits each second of `sounds` takes.
    pub(super) fn sound_bits(&self, sounds: &[(AudioTrack, SoundAs)]) -> f64 {
        let bits = sounds.iter().map(|(track, sound)| {
            let own = self.media.audio(Some(track.stream)).ok();
            sound.bits(track, own.and_then(|own| own.bitrate))
        });
        bits.sum()
    }

    fn picture_losses(
        &self,
        entry: &VideoEntry,
        picture: Picture,
        format: VideoFormat,
    ) -> Result<BTreeSet<Loss>> {
        let Picture::Encoded(encoding) = picture else {
            if !format.keeps_picture(&self.picture.codec) {
                return Err(Error::new(i18n(
                    "This format cannot hold the picture as it is. Choose MKV, or a video codec.",
                )));
            }
            return Ok(BTreeSet::new());
        };
        self.encoding_losses(&entry.clip, encoding, format, false)
    }

    /// What `clip` of it loses as a new picture, alone or in a film.
    fn encoding_losses(
        &self,
        clip: &Clip,
        encoding: PictureEncoding,
        format: VideoFormat,
        is_film: bool,
    ) -> Result<BTreeSet<Loss>> {
        let mut losses = BTreeSet::new();
        if !format.takes(encoding.codec) {
            return Err(Error::new(i18n(
                "This format cannot hold the video codec chosen. Choose another format or codec.",
            )));
        }
        if self.picture.is_only_dolby_vision {
            return Err(Error::new(i18n(
                "The colors of this picture exist only in Dolby Vision, which cannot be encoded again. Keep the picture as it is.",
            )));
        }
        if is_tone_mapped(self.picture.range(clip.brightness), encoding.codec, is_film) {
            losses.insert(Loss::HighDynamicRange);
        } else if self.picture.has_scene_brightness {
            losses.insert(Loss::SceneBrightness);
        }
        let is_kept_transparent =
            encoding.codec == PictureCodec::ProRes && encoding.quality == Quality::Highest;
        let is_changed = is_film || clip.look != Look::NONE;
        if self.picture.has_transparency() && (is_changed || !is_kept_transparent) {
            losses.insert(Loss::Transparency);
        }
        if self.picture.is_deep() && clip.look.is_coarse() && can_be_deep(encoding.codec) {
            losses.insert(Loss::FineShades);
        }
        if clip.look.takes_away() {
            losses.insert(Loss::UnderEffects);
        }
        Ok(losses)
    }
}
