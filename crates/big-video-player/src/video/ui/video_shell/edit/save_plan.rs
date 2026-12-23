//! What the Save dialog offers for the marked parts and what it hands the
//! converter. No GTK: the dialog shows a [`SavePlan`] and its button sends
//! the ranges.

use big_media_components::time::playback_time;
use big_media_runtime::converter_handoff::{self, JobAdjust, JobCrop, JobEffect, JobPicture};

use super::super::adjustments::Adjustment;
use super::clock::clock_text;
use super::parts::{PartsMode, kept_ranges};
use crate::i18n::{i18n, ni18n};

/// What the person saves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SaveTarget {
    Video,
    Sound,
}

/// The choices of one Save.
#[derive(Clone, Copy, Debug)]
pub(super) struct SaveCase<'a> {
    pub(super) target: SaveTarget,
    pub(super) mode: PartsMode,
    /// The marked parts, sorted and disjoint.
    pub(super) parts: &'a [(f64, f64)],
    pub(super) duration: f64,
    /// Sound only: from the marked parts (or what is left without them),
    /// not the whole video.
    pub(super) sound_from_parts: bool,
    /// Every change from normal the player shows.
    pub(super) player_changes: &'a [Adjustment],
    /// The sound changes only the player makes, by name.
    pub(super) player_only_sound: &'a [String],
    /// Whether the Stabilize tool asks for a steadied picture.
    pub(super) stabilize: bool,
    /// The GPU effects on that the converter takes (sharpness, smooth
    /// gradients), by name.
    pub(super) shader_effects: &'a [String],
}

/// The rows the dialog shows and what Save hands over.
#[derive(Debug, PartialEq)]
pub(super) struct SavePlan {
    /// The converter that opens.
    pub(super) program: &'static str,
    /// The pieces the converter keeps; empty keeps the whole file.
    pub(super) ranges: Vec<(f64, f64)>,
    /// Sound with parts marked: from the whole video or the parts.
    pub(super) source_choice: bool,
    /// The new file in one line: its length and what of the video it holds.
    pub(super) summary: String,
    /// Sound in several pieces: that each one becomes a file.
    pub(super) separate_files: Option<String>,
    /// Removing the marked parts leaves nothing to save.
    pub(super) nothing_left: bool,
    /// The changes the new video takes into its picture and sound, by name.
    pub(super) in_picture: Vec<String>,
    pub(super) in_sound: Vec<String>,
    /// The player's changes the new file does not take, by name.
    pub(super) left_out: Vec<String>,
}

impl SavePlan {
    /// The video is made again, not copied: slower.
    pub(super) fn remade(&self) -> bool {
        !self.in_picture.is_empty() || !self.in_sound.is_empty()
    }
}

/// The names of the player's `changes`, and of the sound changes only it makes,
/// that a file saved as `target` does not take.
pub(super) fn left_out(
    changes: &[Adjustment],
    player_only_sound: &[String],
    target: SaveTarget,
) -> Vec<String> {
    changes
        .iter()
        .filter(|change| leaves_out(change, target))
        .map(Adjustment::label)
        .chain(player_only_sound.iter().cloned())
        .collect()
}

/// Whether a file saved as `target` leaves out `change`, which the player
/// shows. A video takes the picture, its effects and the sound's equalizer and
/// delay; zoom and enlargement only fit the picture to the window, and the
/// audio converter takes the parts alone. Sound alone has no picture to change.
fn leaves_out(change: &Adjustment, target: SaveTarget) -> bool {
    match change {
        Adjustment::SourceColors(_)
        | Adjustment::SleepTimer(_)
        | Adjustment::Picture(_)
        | Adjustment::Temperature(_)
        | Adjustment::Rotation(_)
        | Adjustment::Flip { .. }
        | Adjustment::Crop { .. }
        | Adjustment::AudioDelay(_)
        // `SaveCase::shader_effects` names them.
        | Adjustment::Sharpness(_)
        | Adjustment::SmoothGradients(_) => false,
        Adjustment::Speed(_) => true,
        Adjustment::Equalizer { .. } => target == SaveTarget::Sound,
        Adjustment::Zoom { .. }
        | Adjustment::ImageEnhancement(_)
        | Adjustment::SubtitleDelay(_) => target == SaveTarget::Video,
        Adjustment::VideoEffects(entries) => {
            target == SaveTarget::Video
                && entries
                    .iter()
                    .any(|entry| crate::video::ui::filters::job_effect(entry).is_none())
        }
    }
}

/// What of a saved video a change goes into.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ChangedPart {
    Picture,
    Sound,
}

/// Where a saved video takes `change`, `None` when it does not.
fn changed_part(change: &Adjustment) -> Option<ChangedPart> {
    match change {
        Adjustment::SourceColors(_)
        | Adjustment::Picture(_)
        | Adjustment::Temperature(_)
        | Adjustment::Rotation(_)
        | Adjustment::Flip { .. }
        | Adjustment::Crop { .. } => Some(ChangedPart::Picture),
        Adjustment::Equalizer { .. } | Adjustment::AudioDelay(_) => Some(ChangedPart::Sound),
        // One effect the converter takes is enough, whatever else it leaves out.
        Adjustment::VideoEffects(entries) => entries
            .iter()
            .any(|entry| crate::video::ui::filters::job_effect(entry).is_some())
            .then_some(ChangedPart::Picture),
        Adjustment::Zoom { .. }
        | Adjustment::Speed(_)
        | Adjustment::SubtitleDelay(_)
        | Adjustment::ImageEnhancement(_)
        | Adjustment::Sharpness(_)
        | Adjustment::SmoothGradients(_)
        | Adjustment::SleepTimer(_) => None,
    }
}

/// The player's `changes` and the Stabilize tool's choice as a video job
/// carries them; `shader` holds the GPU effects (smooth gradients, sharpness), which
/// mpv runs before and after its filter chain.
pub(super) fn job_adjust(
    changes: &[Adjustment],
    source_colors: Option<&str>,
    shader: (Option<JobEffect>, Option<JobEffect>),
    stabilize: bool,
) -> JobAdjust {
    let (deband, sharpness) = shader;
    let mut adjust = JobAdjust {
        source_colors: source_colors.map(str::to_owned),
        stabilize,
        ..JobAdjust::default()
    };
    adjust.effects.extend(deband);
    for change in changes {
        match change {
            Adjustment::Picture([contrast, brightness, gamma, saturation, hue]) => {
                adjust.picture = Some(JobPicture {
                    brightness: *brightness,
                    contrast: *contrast,
                    saturation: *saturation,
                    gamma: *gamma,
                    hue: *hue,
                });
            }
            Adjustment::Temperature(entry) => {
                use crate::video::ui::filters::{temperature_kelvin, temperature_position};
                adjust.temperature = Some(temperature_kelvin(temperature_position(entry)));
            }
            Adjustment::Crop { crop, .. } => adjust.crop = job_crop(crop),
            Adjustment::Rotation(degrees) => adjust.rotation = Some(degrees.rem_euclid(360)),
            Adjustment::Flip {
                horizontal,
                vertical,
            } => {
                adjust.flip_h = *horizontal;
                adjust.flip_v = *vertical;
            }
            Adjustment::VideoEffects(entries) => adjust.effects.extend(
                entries
                    .iter()
                    .filter_map(|entry| crate::video::ui::filters::job_effect(entry)),
            ),
            Adjustment::Equalizer { bands, .. } => {
                adjust.equalizer = Some(big_media_runtime::audio_effects::job_gains(bands));
            }
            Adjustment::AudioDelay(seconds) => adjust.audio_delay = Some(*seconds),
            Adjustment::SourceColors(_)
            | Adjustment::Zoom { .. }
            | Adjustment::Speed(_)
            | Adjustment::SubtitleDelay(_)
            | Adjustment::ImageEnhancement(_)
            | Adjustment::Sharpness(_)
            | Adjustment::SmoothGradients(_)
            | Adjustment::SleepTimer(_) => {}
        }
    }
    adjust.effects.extend(sharpness);
    adjust
}

/// mpv's `video-crop`, `WxH+X+Y` in source pixels, as a job's rectangle.
fn job_crop(crop: &str) -> Option<JobCrop> {
    let (size, offset) = crop.split_once('+')?;
    let (width, height) = size.split_once('x')?;
    let (x, y) = offset.split_once('+')?;
    Some(JobCrop {
        x: x.parse().ok()?,
        y: y.parse().ok()?,
        width: width.parse().ok()?,
        height: height.parse().ok()?,
    })
}

pub(super) fn offer(case: &SaveCase) -> SavePlan {
    let program = match case.target {
        SaveTarget::Video => converter_handoff::VIDEO_CONVERTER,
        SaveTarget::Sound => converter_handoff::AUDIO_CONVERTER,
    };
    let use_parts =
        !case.parts.is_empty() && (case.target == SaveTarget::Video || case.sound_from_parts);
    let ranges = if use_parts {
        kept_ranges(case.mode, case.parts, case.duration)
    } else {
        Vec::new()
    };
    let (mut in_picture, mut in_sound) = (Vec::new(), Vec::new());
    if case.target == SaveTarget::Video {
        for change in case.player_changes {
            match changed_part(change) {
                Some(ChangedPart::Picture) => in_picture.push(change.label()),
                Some(ChangedPart::Sound) => in_sound.push(change.label()),
                None => {}
            }
        }
        in_picture.extend_from_slice(case.shader_effects);
        if case.stabilize {
            in_picture.push(i18n("Picture stabilized"));
        }
    }
    SavePlan {
        program,
        nothing_left: use_parts && ranges.is_empty(),
        source_choice: case.target == SaveTarget::Sound && !case.parts.is_empty(),
        summary: summary(case, use_parts.then_some(ranges.as_slice())),
        separate_files: (case.target == SaveTarget::Sound && ranges.len() > 1)
            .then(|| separate_files(ranges.len())),
        in_picture,
        in_sound,
        left_out: left_out(case.player_changes, case.player_only_sound, case.target),
        ranges,
    }
}

/// Big Audio Converter's own setting says whether the pieces of a sound are
/// joined, and it takes no option for it.
fn separate_files(count: usize) -> String {
    ni18n(
        "Big Audio Converter saves {count} separate file, unless you choose there to join the segments.",
        "Big Audio Converter saves {count} separate files, unless you choose there to join the segments.",
        count as u64,
    )
    .replace("{count}", &count.to_string())
}

/// The length of what `kept` keeps (the whole video when `None`) and which
/// marked parts make it, as one line; a part's ends read as its time fields.
fn summary(case: &SaveCase, kept: Option<&[(f64, f64)]>) -> String {
    use PartsMode::{Keep, Remove};
    use SaveTarget::{Sound, Video};
    let length = kept.map_or(case.duration, |kept| {
        kept.iter().map(|(start, end)| end - start).sum()
    });
    let count = case.parts.len() as u64;
    let text = match (case.target, kept.is_some(), case.mode, case.parts) {
        (Video, true, Keep, [_]) => i18n("New video: {length}, from {start}–{end}"),
        (Sound, true, Keep, [_]) => i18n("Sound only: {length}, from {start}–{end}"),
        (Video, true, Remove, [_]) => i18n("New video: {length}, without {start}–{end}"),
        (Sound, true, Remove, [_]) => i18n("Sound only: {length}, without {start}–{end}"),
        (Video, true, Keep, _) => ni18n(
            "New video: {length}, {count} cut joined",
            "New video: {length}, {count} cuts joined",
            count,
        ),
        (Sound, true, Keep, _) => ni18n(
            "Sound only: {length}, {count} cut",
            "Sound only: {length}, {count} cuts",
            count,
        ),
        (Video, true, Remove, _) => ni18n(
            "New video: {length}, without {count} cut",
            "New video: {length}, without {count} cuts",
            count,
        ),
        (Sound, true, Remove, _) => ni18n(
            "Sound only: {length}, without {count} cut",
            "Sound only: {length}, without {count} cuts",
            count,
        ),
        (Video, false, ..) => i18n("New video: {length}, the whole video"),
        (Sound, false, ..) => i18n("Sound only: {length}, the whole video"),
    };
    let (start, end) = case.parts.first().copied().unwrap_or_default();
    text.replace("{length}", &whole_seconds(length))
        .replace("{start}", &clock_text(start))
        .replace("{end}", &clock_text(end))
        .replace("{count}", &count.to_string())
}

/// `secs` as `M:SS` or `H:MM:SS`, to the nearest second.
fn whole_seconds(secs: f64) -> String {
    playback_time(secs.round())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO: [(f64, f64); 2] = [(11.0, 16.0), (40.0, 47.0)];

    fn plan(
        target: SaveTarget,
        mode: PartsMode,
        parts: &[(f64, f64)],
        sound_from_parts: bool,
    ) -> SavePlan {
        offer(&SaveCase {
            target,
            mode,
            parts,
            duration: 60.0,
            sound_from_parts,
            player_changes: &[],
            player_only_sound: &[],
            stabilize: false,
            shader_effects: &[],
        })
    }

    /// What the dialog offers in each case: the converter, the pieces it
    /// keeps, the "From" row and the summary line.
    type Offered = (&'static str, Vec<(f64, f64)>, bool, String);

    fn offered(plan: SavePlan) -> Offered {
        (plan.program, plan.ranges, plan.source_choice, plan.summary)
    }

    /// The dialog's cases, from the approved mockup's save states; ranges
    /// and lengths computed by hand for a 60 s video.
    #[test]
    fn each_case_offers_its_rows() {
        use PartsMode::{Keep, Remove};
        use SaveTarget::{Sound, Video};
        let video = converter_handoff::VIDEO_CONVERTER;
        let audio = converter_handoff::AUDIO_CONVERTER;
        let line = str::to_owned;
        type Row<'a> = (SaveTarget, PartsMode, &'a [(f64, f64)], bool, Offered);
        let table: [Row; 9] = [
            // Nothing marked: the whole video.
            (
                Video,
                Keep,
                &[],
                false,
                (
                    video,
                    vec![],
                    false,
                    line("New video: 1:00, the whole video"),
                ),
            ),
            // One part kept.
            (
                Video,
                Keep,
                &TWO[..1],
                false,
                (
                    video,
                    vec![(11.0, 16.0)],
                    false,
                    line("New video: 0:05, from 0:11.0–0:16.0"),
                ),
            ),
            // One part kept, its ends to the tenth as Start and End show
            // them; 8.1 s long.
            (
                Video,
                Keep,
                &[(11.9, 20.0)],
                false,
                (
                    video,
                    vec![(11.9, 20.0)],
                    false,
                    line("New video: 0:08, from 0:11.9–0:20.0"),
                ),
            ),
            // Two parts kept, joined.
            (
                Video,
                Keep,
                &TWO,
                false,
                (
                    video,
                    TWO.to_vec(),
                    false,
                    line("New video: 0:12, 2 cuts joined"),
                ),
            ),
            // One part removed.
            (
                Video,
                Remove,
                &TWO[..1],
                false,
                (
                    video,
                    vec![(0.0, 11.0), (16.0, 60.0)],
                    false,
                    line("New video: 0:55, without 0:11.0–0:16.0"),
                ),
            ),
            // Two parts removed: the rest, joined.
            (
                Video,
                Remove,
                &TWO,
                false,
                (
                    video,
                    vec![(0.0, 11.0), (16.0, 40.0), (47.0, 60.0)],
                    false,
                    line("New video: 0:48, without 2 cuts"),
                ),
            ),
            // Sound from the parts.
            (
                Sound,
                Keep,
                &TWO[..1],
                true,
                (
                    audio,
                    vec![(11.0, 16.0)],
                    true,
                    line("Sound only: 0:05, from 0:11.0–0:16.0"),
                ),
            ),
            // Sound of the whole video, parts marked.
            (
                Sound,
                Remove,
                &TWO,
                false,
                (
                    audio,
                    vec![],
                    true,
                    line("Sound only: 1:00, the whole video"),
                ),
            ),
            // Sound, nothing marked: no choice of where from.
            (
                Sound,
                Keep,
                &[],
                true,
                (
                    audio,
                    vec![],
                    false,
                    line("Sound only: 1:00, the whole video"),
                ),
            ),
        ];
        for (target, mode, parts, from_parts, expected) in table {
            let plan = plan(target, mode, parts, from_parts);
            assert!(!plan.nothing_left && !plan.remade(), "{target:?} {mode:?}");
            assert_eq!(
                offered(plan),
                expected,
                "{target:?} {mode:?} {parts:?} {from_parts}"
            );
        }
    }

    /// Colors read another way are a picture change: the converter makes the
    /// video again (its `has_picture_edits`); sound only is never remade.
    #[test]
    fn recolored_video_is_remade() {
        let case = |target| SaveCase {
            target,
            mode: PartsMode::Keep,
            parts: &TWO,
            duration: 60.0,
            sound_from_parts: true,
            player_changes: &[Adjustment::SourceColors(1)],
            player_only_sound: &[],
            stabilize: false,
            shader_effects: &[],
        };
        assert!(offer(&case(SaveTarget::Video)).remade());
        assert!(!offer(&case(SaveTarget::Sound)).remade());
    }

    #[test]
    fn effects_the_converter_takes_remake_the_video() {
        // One known effect beside one the converter leaves out, or a GPU
        // effect alone: the picture changes either way.
        let mixed = [Adjustment::VideoEffects(vec![
            "@monochrome:lavfi=[monochrome]".into(),
            "@colorize:lavfi=[colorize=hue=120]".into(),
        ])];
        let remade = |changes: &[Adjustment], shader_effects: &[String]| {
            offer(&SaveCase {
                target: SaveTarget::Video,
                mode: PartsMode::Keep,
                parts: &TWO,
                duration: 60.0,
                sound_from_parts: true,
                player_changes: changes,
                player_only_sound: &[],
                stabilize: false,
                shader_effects,
            })
            .remade()
        };
        assert!(remade(&mixed, &[]));
        assert!(remade(&[], &["Sharpness".into()]));
        assert!(!remade(&[], &[]));
    }

    /// The names are what the job of the same changes carries, so nothing goes
    /// into the file unsaid.
    #[test]
    fn changes_taken_are_named() {
        let mirrored = Adjustment::Flip {
            horizontal: true,
            vertical: false,
        };
        let equalizer = Adjustment::Equalizer {
            bands: "3;0;0;0;0;0;0;0;0;0".into(),
            preset: String::new(),
        };
        let changes = [mirrored.clone(), equalizer.clone(), Adjustment::Speed(1.5)];
        let taken = |target| {
            let plan = offer(&SaveCase {
                target,
                mode: PartsMode::Keep,
                parts: &[],
                duration: 60.0,
                sound_from_parts: true,
                player_changes: &changes,
                player_only_sound: &[],
                stabilize: true,
                shader_effects: &["Sharpness".into()],
            });
            (plan.in_picture, plan.in_sound)
        };
        assert_eq!(
            taken(SaveTarget::Video),
            (
                vec![
                    mirrored.label(),
                    "Sharpness".into(),
                    "Picture stabilized".into()
                ],
                vec![equalizer.label()]
            )
        );
        assert_eq!(taken(SaveTarget::Sound), (vec![], vec![]));
    }

    /// Oracle: Big Video Converter's docs/player-job.md lists what a video
    /// job carries; the audio converter takes the parts alone, and sound
    /// alone has no picture.
    #[test]
    fn player_changes_left_out() {
        let effects = Adjustment::VideoEffects(vec!["@monochrome:lavfi=[monochrome]".into()]);
        let unknown = Adjustment::VideoEffects(vec!["@colorize:lavfi=[colorize=hue=120]".into()]);
        let picture = Adjustment::Picture([0, 10, 0, 0, 0]);
        let speed = Adjustment::Speed(1.5);
        let equalizer = Adjustment::Equalizer {
            bands: "3,0,0,0,0,0,0,0,0,0".into(),
            preset: String::new(),
        };
        let changes = [
            Adjustment::SourceColors(1),
            effects,
            unknown.clone(),
            picture,
            speed.clone(),
            equalizer.clone(),
            Adjustment::SleepTimer(60),
        ];
        let left_out = |target| {
            offer(&SaveCase {
                target,
                mode: PartsMode::Keep,
                parts: &TWO,
                duration: 60.0,
                sound_from_parts: true,
                player_changes: &changes,
                player_only_sound: &["Background noise reduced".into()],
                stabilize: false,
                shader_effects: &[],
            })
            .left_out
        };
        assert_eq!(
            left_out(SaveTarget::Video),
            [
                unknown.label(),
                speed.label(),
                "Background noise reduced".into()
            ]
        );
        assert_eq!(
            left_out(SaveTarget::Sound),
            [
                speed.label(),
                equalizer.label(),
                "Background noise reduced".into()
            ]
        );
    }

    /// Oracle: Big Audio Converter's `--segments` writes one file per range at
    /// its default "Separate files", and a cut taken out leaves two ranges.
    #[test]
    fn sound_pieces_are_separate_files() {
        use PartsMode::{Keep, Remove};
        use SaveTarget::{Sound, Video};
        let files = |target, mode, parts: &[_]| plan(target, mode, parts, true).separate_files;
        let two = files(Sound, Remove, &TWO[..1]).expect("two pieces");
        assert!(two.contains('2'), "{two}");
        assert!(files(Sound, Keep, &TWO).is_some());
        assert_eq!(files(Sound, Keep, &TWO[..1]), None);
        assert_eq!(files(Sound, Remove, &[(0.0, 10.0)]), None);
        assert_eq!(files(Video, Keep, &TWO), None);
        assert!(!plan(Sound, Keep, &TWO, true).summary.contains("joined"));
    }

    #[test]
    fn removing_everything_leaves_nothing() {
        let whole = [(0.0, 60.0)];
        let video = plan(SaveTarget::Video, PartsMode::Remove, &whole, false);
        assert!(video.nothing_left && video.ranges.is_empty());
        let sound = plan(SaveTarget::Sound, PartsMode::Remove, &whole, true);
        assert!(sound.nothing_left);
        let whole_sound = plan(SaveTarget::Sound, PartsMode::Remove, &whole, false);
        assert!(!whole_sound.nothing_left);
    }

    /// Oracle: docs/player-job.md's fields, from the player's own values:
    /// mpv's equalizer order (contrast, brightness, gamma, saturation, hue),
    /// `video-crop` as `WxH+X+Y`, and the effects in mpv's order, smooth
    /// gradients before the filter chain and sharpness after it.
    #[test]
    fn job_carries_the_player_changes() {
        let changes = [
            Adjustment::Picture([-5, 10, 20, 35, 0]),
            Adjustment::Crop {
                margins: crate::video::ui::media_adjust::CropMargins::default(),
                crop: "1920x800+0+140".into(),
            },
            Adjustment::Rotation(-90),
            Adjustment::VideoEffects(vec![
                "@gblur:lavfi=[gblur=sigma=5.0]".into(),
                "@colorize:lavfi=[colorize=hue=120]".into(),
            ]),
            Adjustment::AudioDelay(0.25),
            Adjustment::Speed(1.5),
        ];
        let deband = JobEffect {
            id: "smooth_gradients",
            level: None,
        };
        let sharpness = JobEffect {
            id: "sharpness",
            level: Some(50.0),
        };
        let adjust = job_adjust(&changes, Some("pq"), (Some(deband), Some(sharpness)), true);
        assert_eq!(
            serde_json::to_value(&adjust).unwrap(),
            serde_json::json!({
                "source_colors": "pq",
                "picture": {"brightness": 10, "contrast": -5, "saturation": 35, "gamma": 20, "hue": 0},
                "crop": {"x": 0, "y": 140, "width": 1920, "height": 800},
                "rotation": 270,
                "effects": [
                    {"id": "smooth_gradients"},
                    {"id": "blur", "level": 5.0},
                    {"id": "sharpness", "level": 50.0}
                ],
                "audio_delay": 0.25,
                "stabilize": true
            })
        );
    }
}
