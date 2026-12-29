//! What saving the marked video offers and says. No GTK.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use big_media_components::text::decimal_text;
use big_media_convert::{Cancel, Cut, LeftOut, Obstacle, PictureEffect, VideoCut};
use big_media_data::i18n::i18n;
use big_os_kit::settings::{UserDir, home_dir, user_dir};
use big_video_converter::Edits;
use gio::prelude::*;

use super::super::adjustments::Adjustment;
use super::super::edits::{Frame, edits_of};
use crate::video::ui::filters::{ShaderEffects, picture_effect};
use crate::video::ui::marking::parts::PartsMode;

/// A saving under way or just over.
#[derive(Clone, Debug)]
pub(super) enum Saving {
    Writing {
        name: String,
        fraction: f64,
        cancel: Arc<Cancel>,
    },
    Saved(PathBuf),
    Failed(String),
}

/// What of a new video a change goes into.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ChangedPart {
    Picture,
    Sound,
}

/// Where a new video takes `change`, `None` when it does not.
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
            .any(|entry| picture_effect(entry).is_some())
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

/// The names of the player's `changes`, and of the sound changes only it makes,
/// that a new video does not take.
pub(super) fn left_out(changes: &[Adjustment], player_only_sound: Vec<String>) -> Vec<String> {
    let left = changes.iter().filter(|change| leaves_out(change));
    left.map(Adjustment::label)
        .chain(player_only_sound)
        .collect()
}

/// Zoom and enlargement only fit the picture to the window, and the audio
/// converter takes the parts alone.
fn leaves_out(change: &Adjustment) -> bool {
    match change {
        Adjustment::SourceColors(_)
        | Adjustment::SleepTimer(_)
        | Adjustment::Picture(_)
        | Adjustment::Temperature(_)
        | Adjustment::Rotation(_)
        | Adjustment::Flip { .. }
        | Adjustment::Crop { .. }
        | Adjustment::AudioDelay(_)
        | Adjustment::Equalizer { .. }
        // [`takeable`] has them.
        | Adjustment::Sharpness(_)
        | Adjustment::SmoothGradients(_) => false,
        Adjustment::Speed(_)
        | Adjustment::Zoom { .. }
        | Adjustment::ImageEnhancement(_)
        | Adjustment::SubtitleDelay(_) => true,
        Adjustment::VideoEffects(entries) => {
            entries.iter().any(|entry| picture_effect(entry).is_none())
        }
    }
}

/// One change from normal the player shows and a new file can have.
#[derive(Clone, Debug)]
pub enum Change {
    Shown(Adjustment),
    SmoothGradients(PictureEffect),
    Sharpness(PictureEffect),
}

impl Change {
    pub(super) fn label(&self) -> String {
        match self {
            Self::Shown(adjustment) => adjustment.label(),
            Self::SmoothGradients(_) => i18n("Smooth Gradients"),
            Self::Sharpness(_) => i18n("Sharpness"),
        }
    }

    /// What of the video it changes.
    pub(super) fn part(&self) -> String {
        match self {
            Self::Shown(adjustment) if changed_part(adjustment) == Some(ChangedPart::Sound) => {
                i18n("Sound")
            }
            _ => i18n("Picture"),
        }
    }
}

/// The degrees the picture is turned by among the changes `shown`.
pub(super) fn turned(shown: &[Adjustment]) -> Option<i64> {
    shown.iter().find_map(|change| match change {
        Adjustment::Rotation(degrees) => Some(*degrees),
        _ => None,
    })
}

/// The other changes among `shown` and the GPU `effects` that a new file takes.
pub(super) fn takeable(
    shown: Vec<Adjustment>,
    (smooth_gradients, sharpness): ShaderEffects,
) -> Vec<Change> {
    shown
        .into_iter()
        .filter(|change| !matches!(change, Adjustment::Rotation(_)))
        .filter(|change| changed_part(change).is_some())
        .map(Change::Shown)
        .chain(smooth_gradients.map(Change::SmoothGradients))
        .chain(sharpness.map(Change::Sharpness))
        .collect()
}

/// `changes` to a video of `frame`, as the converter takes them.
pub(super) fn edits_for(changes: Vec<Change>, frame: Frame) -> Edits {
    let mut shown = Vec::new();
    let mut effects = (None, None);
    for change in changes {
        match change {
            Change::Shown(adjustment) => shown.push(adjustment),
            Change::SmoothGradients(effect) => effects.0 = Some(effect),
            Change::Sharpness(effect) => effects.1 = Some(effect),
        }
    }
    edits_of(&shown, effects, false, frame)
}

/// Seconds of picture made again that still take a moment.
const MOMENT: f64 = 30.0;

/// How the new file comes to be, as a title and a line.
pub(super) fn copying_words(cut: &VideoCut, at_key_frames: bool) -> (String, String) {
    if at_key_frames {
        return (
            i18n("An exact copy, ready in a moment"),
            i18n("Nothing is made again: picture and sound are the original's."),
        );
    }
    let again = cut.encoded_seconds();
    if again > MOMENT {
        return (
            i18n("Keeps the original quality, but takes longer"),
            i18n("{length} of the picture has to be made again; the rest is copied.").replace(
                "{length}",
                &big_media_components::time::playback_time(again.round()),
            ),
        );
    }
    let line = if again > 0.0 {
        i18n("Only an instant beside each cut is made again; the rest is copied.")
    } else {
        i18n("Nothing is made again: picture and sound are the original's.")
    };
    (i18n("Keeps the original quality, ready in a moment"), line)
}

/// Why the file cannot be copied in parts.
pub(super) fn obstacle_words(obstacle: Obstacle) -> String {
    match obstacle {
        Obstacle::Picture => i18n("The format of its picture does not let segments be copied."),
        Obstacle::Sound => i18n("The format of its sound does not let segments be copied."),
        Obstacle::Interlaced => i18n("Its picture is interlaced, as in old TV recordings."),
        Obstacle::DolbyVision => i18n("Its picture is Dolby Vision, which a cut would lose."),
        Obstacle::KeyFrames => i18n("Its picture has no safe place to be cut at."),
    }
}

pub(super) fn left_out_name(left_out: LeftOut) -> String {
    match left_out {
        LeftOut::Subtitles => i18n("subtitles"),
        LeftOut::Chapters => i18n("chapters"),
        LeftOut::Other => i18n("attached files"),
    }
}

/// How far the `real` parts, at key frames, reach beyond the ones `kept`, up
/// to the next one: a line for each that moved.
pub(super) fn shifts(kept: &[Cut], real: &[Cut], mode: PartsMode) -> Vec<String> {
    /// What the tenths shown would write as nothing.
    const LEAST: f64 = 0.05;
    let name = match mode {
        PartsMode::Keep => i18n("Segment {number}: {changes}"),
        PartsMode::Remove => i18n("What stays, {number}: {changes}"),
    };
    let numbered = kept.iter().zip(1_usize..);
    let moved = numbered.filter_map(|(part, number)| {
        let real = real
            .iter()
            .find(|real| real.start <= part.start + LEAST && part.stop <= real.stop + LEAST)?;
        let seconds = |by: f64| decimal_text(by, 1);
        let neighbor = |index: Option<usize>| index.and_then(|index| kept.get(index));
        let least = neighbor(number.checked_sub(2)).map_or(0.0, |before| before.stop);
        let most = neighbor(Some(number)).map_or(f64::INFINITY, |after| after.start);
        let before = part.start - real.start.max(least);
        let after = real.stop.min(most) - part.stop;
        let start = (before > LEAST)
            .then(|| i18n("begins {seconds} s earlier").replace("{seconds}", &seconds(before)));
        let end = (after > LEAST)
            .then(|| i18n("ends {seconds} s later").replace("{seconds}", &seconds(after)));
        let changes: Vec<String> = start.into_iter().chain(end).collect();
        (!changes.is_empty()).then(|| {
            name.replace("{number}", &number.to_string())
                .replace("{changes}", &changes.join(", "))
        })
    });
    moved.collect()
}

/// The name offered for what is cut from the video at `path`, or for all of it
/// turned.
pub(super) fn offered_name(path: &Path, is_whole: bool) -> String {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let offered = if is_whole {
        i18n("{name} (turned)")
    } else {
        i18n("{name} (cut)")
    };
    offered.replace("{name}", &name)
}

/// Longest name taken, in bytes: a file system's 255 less an extension and the
/// number a taken name gets.
const MOST_NAME_BYTES: usize = 240;

/// `name` as a file can have it, or why none can.
pub(super) fn file_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() {
        Err(i18n("Type a name"))
    } else if name.starts_with('.') {
        Err(i18n("The name cannot start with a dot"))
    } else if name.contains(['/', '\0']) {
        Err(i18n("The name cannot have a slash"))
    } else if name.len() > MOST_NAME_BYTES {
        Err(i18n("The name is too long"))
    } else {
        Ok(name)
    }
}

/// The folder of the video at `source` when files can be made there, else the
/// person's folder of videos.
pub(super) fn folder_for(source: &Path) -> PathBuf {
    let beside = source.parent().filter(|folder| can_write(folder));
    beside
        .map(Path::to_path_buf)
        .or_else(|| user_dir(UserDir::Videos))
        .or_else(home_dir)
        .unwrap_or_else(|| PathBuf::from("/"))
}

fn can_write(folder: &Path) -> bool {
    let asked = gio::FILE_ATTRIBUTE_ACCESS_CAN_WRITE;
    gio::File::for_path(folder)
        .query_info(asked, gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE)
        .is_ok_and(|info| info.boolean(asked))
}

#[cfg(test)]
mod tests {
    use big_media_convert::{Brightness, Turn};

    use super::*;

    fn cut(start: f64, stop: f64) -> Cut {
        Cut { start, stop }
    }

    #[test]
    fn key_frames_say_how_far_each_part_moves() {
        let kept = [cut(10.0, 20.0), cut(30.0, 40.0), cut(41.0, 50.0)];
        // The last two met and became one.
        let real = [cut(8.2, 20.0), cut(29.0, 50.5)];
        assert_eq!(
            shifts(&kept, &real, PartsMode::Keep),
            [
                "Segment 1: begins 1.8 s earlier",
                "Segment 2: begins 1.0 s earlier, ends 1.0 s later",
                "Segment 3: begins 1.0 s earlier, ends 0.5 s later",
            ]
        );
        assert_eq!(
            shifts(&kept, &kept, PartsMode::Remove),
            Vec::<String>::new()
        );
    }

    #[test]
    fn names_a_file_cannot_have_are_refused() {
        assert_eq!(file_name("  Beach (cut) "), Ok("Beach (cut)"));
        for name in ["", "  ", "a/b", ".hidden", "..", "a\0b"] {
            assert!(file_name(name).is_err(), "{name:?}");
        }
        assert_eq!(file_name(&"a".repeat(240)).map(str::len), Ok(240));
        assert!(file_name(&"a".repeat(241)).is_err());
        let beach = Path::new("/v/Beach.2.mp4");
        assert_eq!(offered_name(beach, false), "Beach.2 (cut)");
        assert_eq!(offered_name(beach, true), "Beach.2 (turned)");
    }

    #[test]
    fn a_folder_that_takes_no_file_is_not_offered() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(folder_for(&folder.path().join("a.mp4")), folder.path());
        assert_ne!(folder_for(Path::new("/proc/a.mp4")), Path::new("/proc"));
    }

    /// Only what the person left checked reaches the converter.
    #[test]
    fn the_converter_gets_the_changes_chosen() {
        let shown = vec![
            Adjustment::SourceColors(1),
            Adjustment::Rotation(90),
            Adjustment::Speed(1.5),
            Adjustment::AudioDelay(0.25),
        ];
        assert_eq!(turned(&shown), Some(90));
        let sharpness = PictureEffect::Sharpness(50.0);
        let mut changes = takeable(shown, (None, Some(sharpness)));
        let parts: Vec<String> = changes.iter().map(Change::part).collect();
        assert_eq!(parts, ["Picture", "Sound", "Picture"]);
        changes[0] = Change::Shown(Adjustment::Rotation(90));
        let edits = edits_for(changes, (1920, 1080, 0));
        assert_eq!((edits.turn, edits.sound_delay), (Turn::Right, 0.25));
        assert_eq!(edits.look.effects, [sharpness]);
        assert_eq!(edits.brightness, Brightness::AsWritten);
    }
}
