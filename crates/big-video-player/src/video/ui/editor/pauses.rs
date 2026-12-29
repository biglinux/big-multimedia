//! The pauses in the speech of the open video, which leave it as marked parts.

use big_converter_ui::{PauseSearch, PauseStage, Pauses};
use big_media_convert::{Cut, between};

use crate::video::ui::video_shell::cutting::sound::SoundSource;
use big_media_data::i18n::i18n;

pub(super) struct Finder {
    pub(super) search: PauseSearch,
    pub(super) sound: Option<SoundSource>,
    /// The least pause looked for, in seconds.
    pub(super) least: f64,
    /// How clear a voice must be not to count as a pause, from 1 to 5.
    pub(super) sensitivity: u8,
    found: Vec<Cut>,
    /// The found pauses are the whole sound.
    is_speechless: bool,
    /// What left the video for them.
    pub(super) taken: Vec<Cut>,
}

impl Default for Finder {
    fn default() -> Self {
        Self {
            search: PauseSearch::default(),
            sound: None,
            least: 1.0,
            sensitivity: 3,
            found: Vec::new(),
            is_speechless: false,
            taken: Vec::new(),
        }
    }
}

impl Finder {
    /// Go on to another video, with this `sound`.
    pub(super) fn turn_to(&mut self, sound: Option<SoundSource>) {
        self.search.forget();
        self.sound = sound;
        self.found.clear();
        self.taken.clear();
        self.is_speechless = false;
    }

    /// The pauses that leave a video of `duration` seconds; none while its
    /// speech is not known, or where nobody speaks.
    pub(super) fn leaving(&mut self, duration: f64) -> &[Cut] {
        let Some(speech) = self.search.speech() else {
            return &[];
        };
        let sound = speech.seconds();
        self.found = speech.pauses(self.least);
        self.is_speechless = between(&self.found, sound).is_empty();
        lengthen(&mut self.found, sound, duration, self.least);
        if self.is_speechless { &[] } else { &self.found }
    }

    /// Where the search stands for a video that is without its parts `leaving`.
    pub(super) fn stage(&self, leaving: &[(f64, f64)]) -> PauseStage<'_> {
        if self.sound.is_none() {
            return PauseStage::Nowhere(i18n("This video has no sound"));
        }
        if let Some(stage) = self.search.stage() {
            return stage;
        }
        if self.is_speechless {
            return PauseStage::NoSpeech;
        }
        let mut gone = self.found.clone();
        gone.retain(|pause| {
            let middle = f64::midpoint(pause.start, pause.stop);
            leaving
                .iter()
                .any(|(start, end)| (*start..=*end).contains(&middle))
        });
        if gone.is_empty() {
            return PauseStage::Found(Pauses::of(&self.found));
        }
        let title = Pauses::of(&gone).text();
        PauseStage::Used {
            brief: title.clone(),
            title,
            notes: i18n("To bring one back, choose it below and unmark it."),
        }
    }
}

/// Count what a video of `duration` seconds has after its `sound` ended as a
/// pause too, with the one the sound ends with, or alone where it has `least`
/// seconds.
fn lengthen(pauses: &mut Vec<Cut>, sound: f64, duration: f64, least: f64) {
    match pauses.last_mut() {
        Some(last) if last.stop >= sound => last.stop = last.stop.max(duration),
        _ if duration - sound >= least => pauses.push(Cut {
            start: sound,
            stop: duration,
        }),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_video_goes_on_silent_after_its_sound() {
        let ends = |pauses: &[(f64, f64)], duration| {
            let cut = |&(start, stop): &(f64, f64)| Cut { start, stop };
            let mut pauses: Vec<_> = pauses.iter().map(cut).collect();
            lengthen(&mut pauses, 10.0, duration, 1.0);
            pauses
                .iter()
                .map(|it| (it.start, it.stop))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ends(&[(2.0, 4.0), (9.0, 10.0)], 10.2),
            [(2.0, 4.0), (9.0, 10.2)]
        );
        assert_eq!(ends(&[(2.0, 4.0)], 10.2), [(2.0, 4.0)]);
        assert_eq!(ends(&[], 11.0), [(10.0, 11.0)]);
        assert_eq!(ends(&[(9.0, 10.0)], 9.9), [(9.0, 10.0)]);
    }
}
