//! The sound tracks of a video: how each is encoded, and those that change
//! before they go into the file.

use std::path::{Path, PathBuf};

use big_media_data::i18n::i18n;

use super::film::Silence;
use super::parts::Shown;
use super::streams::{SoundAs, Streams};
use super::{FfmpegOptions, Music, SoundCodec, SoundEncoding};
use crate::added::{Added, Insert, Song};
use crate::encoding::{Encoding, FLAC_BLOCK, OPUS_LAYOUTS};
use crate::error::{Error, Result};
use crate::filters::Chain;
use crate::media::{AudioTrack, Cut, Media};
use crate::process::{Cancel, Tell};
use crate::render::{Own, Piece, Render, State};

/// Seconds no video lasts.
const LONGEST: f64 = 1e6;

fn whole(seconds: f64) -> Cut {
    Cut {
        start: 0.0,
        stop: seconds,
    }
}

impl SoundCodec {
    /// As ffprobe calls it.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Aac => "aac",
            Self::Opus => "opus",
            Self::Ac3 => "ac3",
        }
    }

    fn encoder(self) -> &'static str {
        match self {
            Self::Opus => "libopus",
            Self::Aac | Self::Ac3 => self.name(),
        }
    }
}

impl SoundEncoding {
    /// In kbit/s, for a track that has `channels`.
    fn bitrate_of(self, channels: u32) -> u32 {
        let channels = self.channels.map_or(channels, |chosen| chosen as u32);
        self.bitrate.unwrap_or(match (self.codec, channels) {
            (SoundCodec::Aac, _) => 64 * channels,
            (SoundCodec::Opus, _) => 48 * channels,
            (SoundCodec::Ac3, 0..=2) => 96 * channels,
            (SoundCodec::Ac3, _) => 448,
        })
    }
}

impl SoundAs {
    /// About how many bits each second of `track` takes in it. `bitrate` is its
    /// own, where the file tells.
    pub(super) fn bits(self, track: &AudioTrack, bitrate: Option<f64>) -> f64 {
        let channels = f64::from(track.channels);
        match self {
            Self::Copy => bitrate.unwrap_or(64_000.0 * channels),
            Self::Lossless(_) => 10.0 * f64::from(track.sample_rate) * channels,
            Self::Encoded(encoding) => 1000.0 * f64::from(encoding.bitrate_of(track.channels)),
        }
    }

    fn codec(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Lossless(codec) => codec,
            Self::Encoded(encoding) => encoding.codec.encoder(),
        }
    }

    /// The channel layouts the encoder takes, where it is particular.
    fn layouts(self, channels: u32) -> Option<&'static str> {
        let Self::Encoded(encoding) = self else {
            return None;
        };
        let is_kept = encoding.channels.is_none() && channels > 2;
        (is_kept && encoding.codec == SoundCodec::Opus).then_some(OPUS_LAYOUTS)
    }

    /// FFmpeg's options for the sound track `number` of a file, which had
    /// `channels`.
    pub(super) fn options(self, number: usize, channels: u32) -> Vec<String> {
        let mut options = vec![format!("-c:a:{number}"), self.codec().to_owned()];
        if let Self::Encoded(encoding) = self {
            options.push(format!("-b:a:{number}"));
            options.push(format!("{}k", encoding.bitrate_of(channels)));
            if let Some(chosen) = encoding.channels {
                options.push(format!("-ac:a:{number}"));
                options.push((chosen as u32).to_string());
            }
        }
        options
    }

    /// [`Self::options`] where no other filter runs before the encoder. With
    /// `is_early`, what comes before the video is left out.
    pub(super) fn options_alone(self, number: usize, channels: u32, is_early: bool) -> Vec<String> {
        let mut options = self.options(number, channels);
        if self.is_copy() {
            if is_early {
                options.push(format!("-bsf:a:{number}"));
                options.push("noise=drop='lt(pts,0)'".to_owned());
            }
            return options;
        }
        let layouts = self.layouts(channels);
        let layouts = layouts.map(|layouts| format!("aformat=channel_layouts={layouts}"));
        let trim = is_early.then(|| "atrim=start=0".to_owned());
        let filters: Vec<_> = trim.into_iter().chain(layouts).collect();
        if !filters.is_empty() {
            options.push(format!("-filter:a:{number}"));
            options.push(filters.join(","));
        }
        options
    }

    /// A file with the sound alone, for a track that has `channels`.
    fn alone(self, channels: u32) -> Encoding {
        let muxer = if self.codec().starts_with("pcm_") {
            "mov"
        } else {
            "mp4"
        };
        let mut arguments = vec!["-f".to_owned(), muxer.to_owned()];
        arguments.extend(self.options(0, channels));
        if self == Self::Lossless("flac") {
            arguments.extend(FLAC_BLOCK.map(str::to_owned));
        }
        let chosen = match self {
            Self::Encoded(encoding) => encoding.channels,
            Self::Copy | Self::Lossless(_) => None,
        };
        Encoding {
            extension: muxer,
            arguments,
            is_copy: false,
            rate: None,
            channels: chosen.map(|channels| channels as u32),
            bits: None,
            layouts: self.layouts(channels),
        }
    }
}

/// The sounds of a video with their effects, and only the parts wanted.
pub(super) struct Changed<'a> {
    /// One of them, unless it is a film.
    pub(super) clips: &'a [Shown<'a>],
    pub(super) streams: &'a Streams<'a>,
    pub(super) chain: &'a Chain,
    pub(super) options: &'a FfmpegOptions,
    pub(super) standard_volume: bool,
    /// Goes along with the first of the sounds.
    pub(super) music: Option<&'a Music>,
    pub(super) cancel: &'a Cancel,
    /// Told the fraction done.
    pub(super) tell: Tell<'a>,
}

impl Changed<'_> {
    /// Write each sound that is not copied to a file of its own in `folder`, as
    /// long as the picture and in time with it. Also tells whether all of it
    /// was read.
    pub(super) fn write(
        &self,
        folder: &Path,
        is_film: bool,
    ) -> Result<(Vec<Option<PathBuf>>, bool)> {
        if is_film || self.streams.is_only_added {
            return self.write_joined(folder);
        }
        let Shown {
            clip,
            source,
            parts,
            ..
        } = &self.clips[0];
        // Without parts the sound may still begin after the picture.
        let whole = [whole(source.seconds().unwrap_or(LONGEST))];
        let cuts = if parts.is_empty() { &whole } else { &**parts };
        let added = self.added(cuts)?;
        let sounds = &self.streams.sounds;
        let mut paths = Vec::with_capacity(sounds.len());
        let mut is_complete = true;
        for (number, (track, sound)) in sounds.iter().enumerate() {
            if sound.is_copy() {
                paths.push(None);
                continue;
            }
            let mut encoding = sound.alone(track.channels);
            encoding.arguments.extend(self.options.sound(number, 0));
            let path = folder.join(format!("sound-{number}.{}", encoding.extension));
            let added = added.as_ref().filter(|_| number == 0);
            let mut own = Own::new(&clip.effects)?;
            let mut whole = Own {
                chain: self.chain.clone(),
                standard_volume: self.standard_volume,
                last: Vec::new(),
            };
            if whole == Own::default() && own.last.is_empty() {
                // With nothing to join, one pass does for both.
                std::mem::swap(&mut whole, &mut own);
            }
            let piece = Piece {
                path: &source.path,
                media: &source.media,
                stream: source.media.audio(Some(track.stream))?,
                cuts,
                // What is added goes on where the sound ends before the picture.
                is_filled: !parts.is_empty() || added.is_some_and(|added| added.seconds > 0.0),
                delay: clip.sound_delay,
                own,
            };
            is_complete &= self.render(&[piece], &whole, added, &encoding, &path, &|step| {
                let share = 1.0 / sounds.len() as f64;
                let begin = number as f64 * share;
                (self.tell)(step.within(&(begin..begin + share)));
            })?;
            paths.push(Some(path));
        }
        Ok((paths, is_complete))
    }

    /// What goes along with a sound that is made of `cuts`, if anything does.
    fn added<'c>(&'c self, cuts: impl IntoIterator<Item = &'c Cut>) -> Result<Option<Added<'c>>> {
        let Some((track, _)) = self.streams.sounds.first() else {
            return Ok(None);
        };
        let inserts = self.inserts();
        let has_voices = !self.streams.is_only_added || !inserts.is_empty();
        let seconds: f64 = cuts.into_iter().map(|cut| cut.seconds()).sum();
        let music = self.music.map(|music| (music, music.heard(seconds)));
        let music = music.filter(|(_, heard)| heard.is_valid());
        let song = music.map(|(music, heard)| -> Result<_> {
            let song = Media::probe(&music.path, self.cancel)?;
            Ok(Song {
                path: &music.path,
                stream: song.audio(None)?.index,
                volume: music.volume,
                is_lower_under_voices: music.is_lower_under_voices && has_voices,
                repeats: music.repeats,
                at: heard.start,
                lasts: (heard.stop < LONGEST).then_some(heard.seconds()),
            })
        });
        let added = Added {
            inserts,
            song: song.transpose()?,
            seconds: if seconds < LONGEST { seconds } else { 0.0 },
            rate: track.sample_rate,
            channels: track.channels.max(2),
        };
        Ok(Some(added).filter(|added| !added.is_empty()))
    }

    /// What is heard of the videos over the picture.
    fn inserts(&self) -> Vec<Insert<'_>> {
        let mut before = 0.0;
        let mut inserts = Vec::new();
        for shown in self.clips {
            for (overlay, video) in shown.clip.overlays.iter().zip(shown.over) {
                let volume = overlay.volume();
                let Some(video) = video.as_ref().filter(|_| volume > 0.0) else {
                    continue;
                };
                let Some(track) = video.sounds().into_iter().next() else {
                    continue;
                };
                let played = overlay.played(video, &shown.parts);
                inserts.extend(played.into_iter().map(|moment| Insert {
                    path: &video.path,
                    stream: track.stream,
                    from: moment.from,
                    lasts: moment.made.seconds(),
                    at: before + moment.made.start,
                    volume,
                }));
            }
            before += shown.seconds();
        }
        inserts
    }

    /// Write the one sound of a film to a file in `folder`: the first sound kept
    /// of each clip, and silence for those without. What is only added has
    /// silence for all.
    fn write_joined(&self, folder: &Path) -> Result<(Vec<Option<PathBuf>>, bool)> {
        let Some((track, sound)) = self.streams.sounds.first() else {
            return Ok((Vec::new(), true));
        };
        let silence = Silence::new(folder, self.cancel)?;
        let is_only_added = self.streams.is_only_added;
        let first = &self.clips[0];
        let whole = match first.source.seconds() {
            _ if !first.parts.is_empty() => Vec::new(),
            Some(seconds) => vec![whole(seconds)],
            None => {
                return Err(Error::new(i18n(
                    "This video does not tell how long it is, so a song cannot be its only sound.",
                )));
            }
        };
        let cuts = self.clips.iter().flat_map(|shown| &shown.parts);
        let added = self.added(cuts.chain(&whole))?;
        let pieces = self.clips.iter().map(|shown| {
            let Shown {
                clip,
                source,
                parts,
                ..
            } = shown;
            let Some(track) = shown.sound().filter(|_| !is_only_added) else {
                return silence.piece(if parts.is_empty() { &whole } else { parts });
            };
            Ok(Piece {
                path: &source.path,
                media: &source.media,
                stream: source.media.audio(Some(track.stream))?,
                cuts: parts,
                is_filled: true,
                delay: clip.sound_delay,
                own: Own::new(&clip.effects)?,
            })
        });
        let pieces = pieces.collect::<Result<Vec<_>>>()?;
        let mut encoding = sound.alone(track.channels);
        let options = self.options.sound(0, 0);
        if !options.iter().any(|option| option.starts_with("-ar:")) {
            encoding.rate = Some(track.sample_rate);
            encoding
                .arguments
                .extend(["-ar".to_owned(), track.sample_rate.to_string()]);
        }
        encoding.arguments.extend(options);
        let path = folder.join(format!("sound-0.{}", encoding.extension));
        let mut whole = Own::default();
        if !is_only_added {
            // No effect is heard in silence.
            whole.chain.clone_from(self.chain);
            whole.standard_volume = self.standard_volume;
        }
        let added = added.as_ref();
        let is_complete = self.render(&pieces, &whole, added, &encoding, &path, self.tell)?;
        Ok((vec![Some(path)], is_complete))
    }

    /// Whether all of `pieces` was read on the way to the file at `path`, with
    /// what changes in the `whole` of them.
    fn render(
        &self,
        pieces: &[Piece<'_>],
        whole: &Own,
        added: Option<&Added<'_>>,
        encoding: &Encoding,
        path: &Path,
        tell: Tell<'_>,
    ) -> Result<bool> {
        let rendered = Render {
            cancel: self.cancel,
            pieces,
            chain: &whole.chain,
            speed: 1.0,
            standard_volume: whole.standard_volume,
            added,
            encoding,
            is_joined: pieces.len() > 1,
            denoiser_threads: None,
            output: path,
            tell,
            state: State::default(),
        }
        .run()?;
        Ok(!rendered.has_errors)
    }
}
