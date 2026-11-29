//! What the Save dialog offers for the marked parts and what it hands the
//! converter. No GTK: the dialog shows a [`SavePlan`] and Save sends its
//! ranges.

use big_media_runtime::converter_handoff;

use super::parts::{PartsMode, kept_ranges};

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
    /// The person told the player how to read the colors: the converter
    /// receives it and makes the video again instead of copying it.
    pub(super) recolor: bool,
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
    /// Video keeping two or more parts: joined or a file each.
    pub(super) join_choice: bool,
    /// Removing the marked parts leaves nothing to save.
    pub(super) nothing_left: bool,
    /// The video is made again, not copied: slower.
    pub(super) remade: bool,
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
    SavePlan {
        program,
        nothing_left: use_parts && ranges.is_empty(),
        source_choice: case.target == SaveTarget::Sound && !case.parts.is_empty(),
        join_choice: case.target == SaveTarget::Video
            && case.mode == PartsMode::Keep
            && case.parts.len() > 1,
        remade: case.target == SaveTarget::Video && case.recolor,
        ranges,
    }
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
            recolor: false,
        })
    }

    /// What the dialog offers in each case: the converter, the pieces it
    /// keeps, and the "From" and "The parts" rows.
    type Offered = (&'static str, Vec<(f64, f64)>, bool, bool);

    fn offered(plan: SavePlan) -> Offered {
        (
            plan.program,
            plan.ranges,
            plan.source_choice,
            plan.join_choice,
        )
    }

    /// The dialog's cases, from the approved mockup's save states; ranges
    /// computed by hand for a 60 s video.
    #[test]
    fn each_case_offers_its_rows() {
        use PartsMode::{Keep, Remove};
        use SaveTarget::{Sound, Video};
        let video = converter_handoff::VIDEO_CONVERTER;
        let audio = converter_handoff::AUDIO_CONVERTER;
        type Row<'a> = (SaveTarget, PartsMode, &'a [(f64, f64)], bool, Offered);
        let table: [Row; 7] = [
            // Nothing marked: the whole video.
            (Video, Keep, &[], false, (video, vec![], false, false)),
            // One part kept.
            (
                Video,
                Keep,
                &TWO[..1],
                false,
                (video, vec![(11.0, 16.0)], false, false),
            ),
            // Two parts kept: joined or a file each.
            (Video, Keep, &TWO, false, (video, TWO.to_vec(), false, true)),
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
                    false,
                ),
            ),
            // Sound from the parts.
            (
                Sound,
                Keep,
                &TWO[..1],
                true,
                (audio, vec![(11.0, 16.0)], true, false),
            ),
            // Sound of the whole video, parts marked.
            (Sound, Remove, &TWO, false, (audio, vec![], true, false)),
            // Sound, nothing marked: no choice of where from.
            (Sound, Keep, &[], true, (audio, vec![], false, false)),
        ];
        for (target, mode, parts, from_parts, expected) in table {
            let plan = plan(target, mode, parts, from_parts);
            assert!(!plan.nothing_left && !plan.remade, "{target:?} {mode:?}");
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
            recolor: true,
        };
        assert!(offer(&case(SaveTarget::Video)).remade);
        assert!(!offer(&case(SaveTarget::Sound)).remade);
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
}
