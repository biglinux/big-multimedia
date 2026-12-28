//! What becomes of a video, in words, before anything is made of it.

use std::path::Path;

use big_media_components::ffmpeg::labels::media_codec_display_name;
use big_media_convert::{
    Error, Estimate, Fitting, Loss, Outlook, Picture, PictureCodec, Sound, Subtitles, VideoEntry,
    VideoSource,
};
use big_media_data::i18n::{i18n, ni18n};
use big_media_widgets::time::duration_hms;
use big_relm4_components::text::file_size;

use crate::choices::Choices;
use crate::names;
use crate::queue::EntryState;

/// A picture with a longer side is one many televisions refuse in H.264.
const MOST_IN_H264: u32 = 1920;

/// Whether Convert does something with a video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    /// It becomes another one.
    Converts,
    /// It already is as wanted, and goes to another folder.
    IsCopied,
    /// It already is as wanted, where it is wanted.
    Stays,
    /// Only subtitles are wanted, and it has none that become text.
    HasNone,
    /// It cannot become what was asked.
    Refused,
}

/// What becomes of a video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Whether anything does.
    pub fate: Fate,
    /// In a line.
    pub text: String,
    /// What a person would miss.
    pub warnings: Vec<String>,
    /// What the button says that lets it become several files, where these keep
    /// what it loses in one.
    pub split: Option<String>,
}

impl Plan {
    /// What `outlook` says of `source`, asked for as `video`, and `estimate`
    /// once there is one. `is_changed` tells of changes a person made in it
    /// before.
    pub fn new(
        source: &VideoSource,
        video: &VideoEntry,
        is_changed: bool,
        outlook: &Result<Outlook, Error>,
        estimate: Option<&Result<Estimate, Error>>,
    ) -> Self {
        let outlook = match outlook {
            Ok(outlook) => outlook,
            Err(error) => {
                return Self {
                    fate: Fate::Refused,
                    text: error.to_string(),
                    warnings: Vec::new(),
                    split: None,
                };
            }
        };
        if video.output.subtitles == Subtitles::Alone {
            return Self::of_subtitles(video, outlook);
        }
        let folder = video.output.folder.as_deref();
        let is_elsewhere = folder.is_some_and(|folder| video.clip.path.parent() != Some(folder));
        let fate = match (outlook.is_same, is_elsewhere) {
            (false, _) => Fate::Converts,
            (true, true) => Fate::IsCopied,
            (true, false) => Fate::Stays,
        };
        let known = estimate.and_then(|estimate| estimate.as_ref().ok());
        let text = match fate {
            Fate::Converts => becomes(source, video, is_changed, outlook, known),
            Fate::IsCopied => i18n("Already {what}: it will be copied to “{folder}”")
                .replace("{what}", &what_it_is(source, video))
                .replace("{folder}", &folder_name(folder)),
            Fate::Stays | Fate::HasNone | Fate::Refused => {
                i18n("Already {what}").replace("{what}", &what_it_is(source, video))
            }
        };
        let mut warnings = warnings(source, video, outlook);
        let (too_large, split) = estimate.map_or_default(|estimate| too_large(video, estimate));
        warnings.extend(too_large);
        Self {
            fate,
            text,
            warnings,
            split,
        }
    }

    fn of_subtitles(video: &VideoEntry, outlook: &Outlook) -> Self {
        let pictures = subtitles_left(outlook);
        let mut warnings = Vec::new();
        if pictures > 0 {
            let told = ni18n(
                "{count} subtitle is a picture and cannot become text",
                "{count} subtitles are pictures and cannot become text",
                pictures as u64,
            );
            warnings.push(told.replace("{count}", &pictures.to_string()));
        }
        let files = outlook.subtitle_files;
        let (fate, text) = match (files, pictures) {
            (0, 0) => (Fate::HasNone, i18n("No subtitles")),
            (0, _) => (Fate::HasNone, i18n("No subtitles as text")),
            _ => {
                let mut parts = vec![names::subtitle_files(files)];
                parts.extend(only(video, outlook));
                (Fate::Converts, joined(&parts))
            }
        };
        Self {
            fate,
            text,
            warnings,
            split: None,
        }
    }
}

/// What the largest file wanted costs `video`, or why it is not made, and the
/// words that offer several files.
fn too_large(
    video: &VideoEntry,
    estimate: &Result<Estimate, Error>,
) -> (Option<String>, Option<String>) {
    let Some(limit) = video.output.limit else {
        return (None, None);
    };
    match estimate {
        Ok(estimate) => {
            let files = estimate.files_with_detail;
            let told = files.map(|_| {
                i18n("Loses much of its quality to fit in {size}")
                    .replace("{size}", &names::whole_size(limit.bytes))
            });
            (told, files.map(split_in))
        }
        // What FFmpeg says of a few parts is not what it will say of all.
        Err(Error::Failed {
            message, details, ..
        }) if details.is_empty() => {
            let is_offered = limit.fitting == Fitting::Detail;
            let split = is_offered.then(|| i18n("Split into Parts"));
            (Some(message.clone()), split)
        }
        Err(Error::Failed { .. } | Error::Cancelled) => (None, None),
    }
}

fn split_in(parts: u64) -> String {
    let told = ni18n("Split into {count} Part", "Split into {count} Parts", parts);
    told.replace("{count}", &parts.to_string())
}

/// `parts` in a line, which wraps after a dot.
fn joined(parts: &[String]) -> String {
    parts.join("\u{a0}· ")
}

/// "only 0:30", where not all of the video is wanted.
fn only(video: &VideoEntry, outlook: &Outlook) -> Option<String> {
    let is_cut = !video.clip.cuts.is_empty() || video.output.options.has_stretch();
    let seconds = outlook.seconds.filter(|_| is_cut)?;
    Some(i18n("only {length}").replace("{length}", &duration_hms(seconds)))
}

/// How many subtitles do not go along.
fn subtitles_left(outlook: &Outlook) -> usize {
    let is_one = |loss: &&Loss| matches!(loss, Loss::Subtitles(_));
    outlook.losses.iter().filter(is_one).count()
}

/// "0:42 · 4K · H.265 · 380 MB"; what several files have in common is their
/// length and size.
pub fn about(state: &EntryState) -> String {
    let Some(source) = state.source() else {
        return String::new();
    };
    let mut parts = vec![state.seconds().map_or_default(duration_hms)];
    if state.joined.is_none() {
        parts.push(names::size(source.size()));
        parts.push(media_codec_display_name(source.codec()));
    }
    parts.push(file_size(state.bytes()));
    parts.retain(|part| !part.is_empty());
    parts.join(" · ")
}

fn folder_name(folder: Option<&Path>) -> String {
    let folder = folder.unwrap_or(Path::new("/"));
    let name = folder.file_name().unwrap_or(folder.as_os_str());
    name.to_string_lossy().into_owned()
}

/// "MP4 in H.264"; the format alone when any codec will do.
fn what_it_is(source: &VideoSource, video: &VideoEntry) -> String {
    let format = names::format(video.output.format);
    if matches!(video.output.picture, Picture::Kept) {
        return format.to_owned();
    }
    in_codec(format, &media_codec_display_name(source.codec()))
}

fn in_codec(format: &str, codec: &str) -> String {
    i18n("{format} in {codec}")
        .replace("{format}", format)
        .replace("{codec}", codec)
}

fn becomes(
    source: &VideoSource,
    video: &VideoEntry,
    is_changed: bool,
    outlook: &Outlook,
    estimate: Option<&Estimate>,
) -> String {
    let smaller = estimate.and_then(|estimate| estimate.smaller);
    let format = names::format(video.output.format);
    let has_new_format = !source.is_in(video.output.format);
    let is_joined = video.film.is_some();
    let mut parts = vec![match outlook.picture {
        None => {
            // The ends of a part are encoded.
            let is_all_copied = video.output.sound == Sound::Kept
                && video.clip.cuts.is_empty()
                && !video.output.options.has_stretch()
                && video.music.is_none()
                && !(outlook.losses.iter()).any(|loss| matches!(loss, Loss::SoundAsItWas(_)));
            let told = match (has_new_format, is_all_copied) {
                (true, true) => i18n("Becomes {format}, without loss"),
                (true, false) => i18n("Becomes {format}, with the same picture"),
                (false, true) => i18n("Without loss"),
                (false, false) => i18n("With the same picture"),
            };
            told.replace("{format}", format)
        }
        Some(new) => {
            let codec = names::codec(new.codec);
            if is_joined {
                i18n("One video in {size}, {what}")
                    .replace("{size}", &names::size(smaller.unwrap_or(new.size)))
                    .replace("{what}", &in_codec(format, codec))
            } else if let Some(told) = smaller_picture(source, smaller.unwrap_or(new.size)) {
                told
            } else if has_new_format {
                i18n("Becomes {what}").replace("{what}", &in_codec(format, codec))
            } else if media_codec_display_name(source.codec()) != codec {
                i18n("Becomes {what}").replace("{what}", codec)
            } else {
                i18n("Encoded again in {codec}").replace("{codec}", codec)
            }
        }
    }];
    parts.extend(only(video, outlook).filter(|_| !is_joined));
    if is_changed && !is_joined {
        parts.push(i18n("with your changes"));
    }
    let files = files_told(video, outlook, estimate);
    let bytes = outlook.bytes.or(estimate.map(|estimate| estimate.bytes));
    let size = || Some(i18n("about {size}").replace("{size}", &file_size(bytes?)));
    parts.extend(files.or_else(size));
    joined(&parts)
}

/// "about 3 files of up to 16 MB", where one does not hold it.
fn files_told(
    video: &VideoEntry,
    outlook: &Outlook,
    estimate: Option<&Estimate>,
) -> Option<String> {
    let is_split = estimate.map_or(outlook.is_split, |estimate| estimate.files > 1);
    let limit = video.output.limit.filter(|_| is_split)?;
    let files = match estimate {
        Some(estimate) => Some(estimate.files),
        None => outlook.bytes.map(|bytes| bytes.div_ceil(limit.bytes)),
    };
    let told = match files {
        Some(files) => {
            i18n("about {count} files of up to {size}").replace("{count}", &files.to_string())
        }
        None => i18n("several files of up to {size}"),
    };
    Some(told.replace("{size}", &names::whole_size(limit.bytes)))
}

/// "1920×1080 · H.264 · MP4 · 3:06", of the new video.
pub fn about_new(state: &EntryState, choices: &Choices) -> String {
    let (Some(source), Some(outlook)) = (state.source(), state.outlook()) else {
        return String::new();
    };
    let video = state.asked(choices);
    let estimate = state.estimate().and_then(|estimate| estimate.as_ref().ok());
    let (size, codec) = match outlook.picture {
        Some(new) => {
            let smaller = estimate.and_then(|estimate| estimate.smaller);
            (
                smaller.unwrap_or(new.size),
                names::codec(new.codec).to_owned(),
            )
        }
        None => (source.size(), media_codec_display_name(source.codec())),
    };
    let format = names::format(video.output.format).to_owned();
    let mut parts = vec![names::in_pixels(size), codec, format];
    parts.extend(state.lasts().map(duration_hms));
    parts.extend(files_told(&video, outlook, estimate));
    joined(&parts)
}

/// "Smaller picture: from 4K to Full HD", when one of the size `new` is.
pub fn smaller_picture(source: &VideoSource, new: (u32, u32)) -> Option<String> {
    let (before, after) = names::two_sizes(source.size(), new);
    // A codec takes a line or a column off an odd size.
    let is_smaller = area(new) * 10 < area(source.size()) * 9;
    is_smaller.then(|| {
        i18n("Smaller picture: from {before} to {after}")
            .replace("{before}", &before)
            .replace("{after}", &after)
    })
}

fn area((width, height): (u32, u32)) -> u64 {
    u64::from(width) * u64::from(height)
}

/// What a person would miss while watching. The rest is told in the details.
fn warnings(source: &VideoSource, video: &VideoEntry, outlook: &Outlook) -> Vec<String> {
    let losses = &outlook.losses;
    let mut warnings = Vec::new();
    if losses.contains(&Loss::HighDynamicRange) {
        warnings.push(i18n("Loses its high brightness (HDR)"));
    }
    if losses.contains(&Loss::Transparency) {
        warnings.push(i18n("Loses its transparency"));
    }
    if losses.contains(&Loss::Sound) {
        warnings.push(i18n("Without sound"));
    }
    if losses.contains(&Loss::PictureAsItWas) {
        warnings.push(i18n(
            "Fast Copy cannot do this: the picture is encoded again",
        ));
    }
    if losses.contains(&Loss::FilmSubtitles) {
        warnings.push(i18n("Without the subtitles of its videos"));
    }
    if losses.contains(&Loss::FilmSounds) {
        warnings.push(i18n("With only one sound track of each video"));
    }
    let count = |is_it: fn(&Loss) -> bool| losses.iter().filter(|loss| is_it(loss)).count();
    let sounds = count(|loss| matches!(loss, Loss::SoundTrack(_)));
    if sounds > 0 {
        let told = ni18n(
            "{count} sound track stays behind",
            "{count} sound tracks stay behind",
            sounds as u64,
        );
        warnings.push(told.replace("{count}", &sounds.to_string()));
    }
    let subtitles = subtitles_left(outlook);
    if subtitles > 0 {
        let told = if subtitles == source.subtitles().len() {
            ni18n(
                "Without its subtitles",
                "Without its {count} subtitles",
                subtitles as u64,
            )
        } else {
            ni18n(
                "{count} subtitle stays behind",
                "{count} subtitles stay behind",
                subtitles as u64,
            )
        };
        warnings.push(told.replace("{count}", &subtitles.to_string()));
    }
    if let Some(new) = outlook.picture
        && new.codec == PictureCodec::H264
        && new.size.0.max(new.size.1) > MOST_IN_H264
    {
        let told = i18n("Many TVs do not play {size} in H.264");
        warnings.push(told.replace("{size}", &names::size(new.size)));
    }
    if outlook.picture.is_none() && video.output.options.changes_picture() {
        warnings.push(i18n(
            "The picture is copied, so the additional options for it do nothing",
        ));
    }
    warnings
}

/// That the original of `video` stays though others leave, and what the other
/// [`warnings`] do not say of why.
pub fn original_stays(video: &VideoEntry, outlook: &Outlook, source: &VideoSource) -> String {
    if video.film.is_some() {
        return i18n("The originals will stay, as the new video is made of several");
    }
    let is_untold = |loss: &&Loss| {
        matches!(
            loss,
            Loss::UnderEffects
                | Loss::OtherTracks
                | Loss::SubtitleStyle(_)
                | Loss::Attachments
                | Loss::Covers
        )
    };
    let untold = Loss::all_told(outlook.losses.iter().filter(is_untold), source.subtitles());
    if untold.is_empty() {
        i18n("The original will stay, as the new video lacks something of it")
    } else {
        i18n("{losses} The original will stay.").replace("{losses}", &untold.join(" "))
    }
}

/// Whether the window agrees to `loss` for the person: a row told of it, or no
/// player shows it. The others keep the original.
pub fn is_accepted(loss: Loss) -> bool {
    !matches!(
        loss,
        Loss::Transparency
            | Loss::UnderEffects
            | Loss::OtherTracks
            | Loss::Sound
            | Loss::SoundTrack(_)
            | Loss::Subtitles(_)
            | Loss::SubtitleStyle(_)
            | Loss::Attachments
            | Loss::Covers
    )
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use big_media_convert::{FfmpegOptions, VideoFormat};

    use std::slice::from_ref;

    use super::*;
    use crate::choices::Choices;

    /// The plan `choices` give a video of two seconds, 640 by 360, made as
    /// `name` in `codec`.
    fn plan(name: &str, codec: &str, change: impl FnOnce(&mut Choices, &Path)) -> Plan {
        let folder = tempfile::tempdir().expect("a folder");
        let path = folder.path().join(name);
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-f", "lavfi"])
            .args(["-i", "testsrc2=size=640x360:rate=25:duration=2"])
            .args(["-pix_fmt", "yuv420p", "-c:v", codec])
            .arg(&path)
            .status()
            .expect("ffmpeg");
        assert!(made.success());
        let source = VideoSource::open(&path, &big_media_convert::Cancel::default()).expect(name);
        let mut choices = Choices::default();
        change(&mut choices, folder.path());
        let asked = VideoEntry::new(path, choices.output(false));
        Plan::new(
            &source,
            &asked,
            false,
            &asked.outlook(from_ref(&source)),
            None,
        )
    }

    #[test]
    fn a_video_as_wanted_stays() {
        let here = plan("ready.mp4", "libx264", |choices, folder| {
            choices.folder = Some(folder.to_owned());
        });
        assert_eq!(here.fate, Fate::Stays);
        assert_eq!(here.text, "Already MP4 in H.264");
        let elsewhere = plan("ready.mp4", "libx264", |choices, _| {
            choices.folder = Some("/media/KINGSTON".into());
        });
        assert_eq!(elsewhere.fate, Fate::IsCopied);
        assert!(elsewhere.text.ends_with("“KINGSTON”"), "{elsewhere:?}");
    }

    #[test]
    fn a_new_video_says_what_changes() {
        let to_mkv = |choices: &mut Choices, _: &Path| choices.format = VideoFormat::Mkv;
        let smaller = |choices: &mut Choices, _: &Path| choices.size = Some((320, 180));
        let same = |_: &mut Choices, _: &Path| {};
        let told: [(Plan, &str); 5] = [
            (
                plan("film.mkv", "libx264", same),
                "Becomes MP4, without loss",
            ),
            (
                plan("film.mp4", "libx264", to_mkv),
                "Becomes MKV, without loss",
            ),
            (plan("film.avi", "mpeg4", same), "Becomes MP4 in H.264"),
            (plan("film.mp4", "mpeg4", same), "Becomes H.264"),
            (
                plan("film.mp4", "libx264", smaller),
                "Smaller picture: from 640×360 to 320×180",
            ),
        ];
        for (plan, text) in told {
            assert_eq!(plan.fate, Fate::Converts);
            assert!(plan.text.starts_with(text), "{plan:?}");
            assert!(plan.warnings.is_empty(), "{plan:?}");
        }
    }

    #[test]
    fn additional_options_show_in_the_plan() {
        let with = |text: &str, is_copied: bool| {
            plan("film.mp4", "libx264", |choices, _| {
                choices.options = FfmpegOptions::parse(text).expect("options");
                if is_copied {
                    choices.set_codec(None);
                }
            })
        };
        let part = with("-ss 0.5 -t 1 -crf 30", false);
        assert_eq!(part.text, "Encoded again in H.264\u{a0}· only 0:01");
        assert!(part.warnings.is_empty());
        let copied = with("-ss 0.5 -t 1", true);
        let told = "With the same picture\u{a0}· only 0:01\u{a0}· about ";
        assert!(copied.text.starts_with(told), "{copied:?}");
        assert_eq!(with("-crf 30", true).warnings.len(), 1);
        assert_eq!(with("-metadata title=x", true).warnings, [""; 0]);
    }

    #[test]
    fn a_video_without_subtitles_has_none_to_give() {
        let none = plan("film.mp4", "libx264", |choices, _| {
            choices.only_subtitles = true;
        });
        assert_eq!((none.fate, &*none.text), (Fate::HasNone, "No subtitles"));
    }
}
