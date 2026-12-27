//! What marking the speech of the file on screen replaced.
//!
//! What is marked is what is saved, so pauses go by marking the speech
//! between them and joining it.

use std::path::PathBuf;

use big_converter_ui::{PauseSearch, PauseStage, Pauses, Search, SearchNews};
use big_media_convert::{AudioTrack, Cut, between};
use big_media_data::i18n::{i18n, ni18n};

/// How the cuts were before the speech was marked.
#[derive(Debug, Clone, PartialEq)]
pub struct Before {
    /// The marked parts.
    pub cuts: Vec<Cut>,
    /// The marked parts were taken out.
    pub removes_cuts: bool,
    /// The parts went into one file, in the order of the source.
    pub is_one_piece: bool,
}

struct Marked {
    speech: Vec<Cut>,
    before: Before,
}

/// The pauses of the file on screen.
#[derive(Default)]
pub struct PauseFinder {
    search: PauseSearch,
    /// Those of the length last asked for.
    pauses: Pauses,
    /// The pauses are the whole recording.
    is_speechless: bool,
    marked: Option<Marked>,
}

impl PauseFinder {
    /// Stop, and forget what belongs to the file that was on screen.
    pub fn forget(&mut self) {
        self.search.forget();
        self.marked = None;
    }

    /// Stop looking.
    pub fn stop(&mut self) {
        self.search.stop();
    }

    /// Whether it is looking, or knows the speech of the file on screen.
    pub fn is_asked_for(&self) -> bool {
        self.search.is_searching() || self.is_found()
    }

    /// Whether the speech of the file on screen is known.
    pub fn is_found(&self) -> bool {
        self.search.speech().is_some()
    }

    /// Look in `track` of the file at `path`, in place of what was being looked
    /// for. `tell` gets the news from another thread, for [`Self::hear`].
    pub fn find(
        &mut self,
        path: PathBuf,
        track: &AudioTrack,
        sensitivity: u8,
        tell: impl Fn(Search, SearchNews) + Send + 'static,
    ) {
        let stream = track.stream.to_string();
        self.search
            .find(path, stream, track.seconds, sensitivity, tell);
    }

    /// Take in what a search told; whether it found the speech.
    pub fn hear(&mut self, search: Search, news: SearchNews) -> bool {
        self.search.hear(search, news)
    }

    /// The speech to mark in a file with the cuts `now`, without its pauses of
    /// `least` seconds or more; `None` when there is no such pause, or nothing
    /// else.
    pub fn mark(&mut self, least: f64, now: Before) -> Option<Vec<Cut>> {
        let speech = self.search.speech()?;
        let pauses = speech.pauses(least);
        self.pauses = Pauses::of(&pauses);
        let speech = between(&pauses, speech.seconds());
        self.is_speechless = speech.is_empty();
        // No marked part at all would save the whole file.
        if pauses.is_empty() || speech.is_empty() {
            return None;
        }
        self.marked = Some(Marked {
            speech: speech.clone(),
            before: now,
        });
        Some(speech)
    }

    /// How the file was before its speech was marked, unless its `cuts` are
    /// the person's since then.
    pub fn undo(&mut self, cuts: &[Cut]) -> Option<Before> {
        let marked = self.marked.take()?;
        (marked.speech == cuts).then_some(marked.before)
    }

    /// Where it stands for the file on screen, which has `cuts`.
    pub fn stage(&self, cuts: Option<&[Cut]>) -> PauseStage<'_> {
        let Some(cuts) = cuts else {
            return PauseStage::Nowhere(i18n("Open a file to find its pauses"));
        };
        if let Some(stage) = self.search.stage() {
            return stage;
        }
        if self.is_speechless {
            return PauseStage::NoSpeech;
        }
        match &self.marked {
            Some(marked) if marked.speech == cuts => self.used(cuts.len(), &marked.before),
            _ => PauseStage::Found(self.pauses),
        }
    }

    /// The speech is marked in so many `parts`.
    fn used(&self, parts: usize, before: &Before) -> PauseStage<'static> {
        let count = |text: String, count: usize| text.replace("{count}", &count.to_string());
        let mut notes = vec![self.pauses.text()];
        let replaced = before.cuts.len();
        if replaced > 0 {
            let note = ni18n(
                "This replaces the {count} segment already marked on the file.",
                "This replaces the {count} segments already marked on the file.",
                replaced as u64,
            );
            notes.push(count(note, replaced));
        }
        notes.push(i18n("Nothing is deleted from the original file."));
        let title = ni18n(
            "Speech marked in {count} segment",
            "Speech marked in {count} segments",
            parts as u64,
        );
        PauseStage::Used {
            brief: count(
                ni18n("{count} segment", "{count} segments", parts as u64),
                parts,
            ),
            title: count(title, parts),
            notes: notes.join("\n"),
        }
    }
}
