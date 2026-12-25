//! Finding the pauses of the file on screen, and what marking them replaced.
//!
//! What is marked is what is saved, so pauses go by marking the speech
//! between them and joining it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use big_media_convert::{
    AudioTrack, Cancel, Cut, Error, Speech, between, can_find_speech, find_speech,
};

use crate::kept::{Kept, Sound};

/// The least pauses offered, in seconds.
pub const LENGTHS: [f64; 3] = [0.5, 1.0, 2.0];
/// Recordings kept, of 1.4 MB for each hour.
const MOST_KEPT: usize = 4;

/// Tells one search from those before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Search(u64);

/// What a search tells.
#[derive(Debug)]
pub enum News {
    /// So many percent of the sound was heard.
    Percent(u8),
    /// It is over.
    Ended(Result<Arc<Speech>, Error>),
}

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

/// Where the search for the pauses of one file stands.
#[derive(Debug, PartialEq)]
pub enum Stage<'a> {
    /// No file is on screen.
    NoFile,
    /// The program that hears voices is not installed.
    Missing,
    /// Nothing was looked for yet.
    Ready,
    /// So many percent of the sound was heard.
    Searching(u8),
    /// Why it could not be done.
    Failed(&'a str),
    /// The search is over, and nobody speaks.
    NoSpeech,
    /// The search is over, and no speech of it is marked.
    Found(Pauses),
    /// The speech is marked: in how many parts, in place of how many.
    Marked {
        pauses: Pauses,
        parts: usize,
        replaced: usize,
    },
}

/// How many pauses there are, and their length together in seconds.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Pauses {
    pub count: usize,
    pub seconds: f64,
}

/// The pauses of the file on screen.
pub struct PauseFinder {
    kept: Arc<Kept<(Sound, u8), Speech>>,
    /// The last search begun; only it is heard.
    search: Search,
    running: Option<(Arc<Cancel>, u8)>,
    failure: Option<String>,
    /// What was found, and its pauses of the length last asked for.
    speech: Option<(Arc<Speech>, Pauses)>,
    /// The pauses are the whole recording.
    is_speechless: bool,
    marked: Option<Marked>,
}

impl Default for PauseFinder {
    fn default() -> Self {
        Self {
            kept: Arc::new(Kept::new(MOST_KEPT)),
            search: Search::default(),
            running: None,
            failure: None,
            speech: None,
            is_speechless: false,
            marked: None,
        }
    }
}

impl PauseFinder {
    /// Stop, and forget what belongs to the file that was on screen.
    pub fn forget(&mut self) {
        self.stop();
        self.speech = None;
        self.marked = None;
    }

    /// Stop looking.
    pub fn stop(&mut self) {
        if let Some((cancel, _)) = self.running.take() {
            cancel.cancel();
        }
        self.failure = None;
        self.search.0 += 1;
    }

    /// Whether it is looking.
    pub fn is_searching(&self) -> bool {
        self.running.is_some()
    }

    /// Whether the speech of the file on screen is known.
    pub fn is_found(&self) -> bool {
        self.speech.is_some()
    }

    /// Look in `track` of the file at `path`, in place of what was being looked
    /// for. `tell` gets the news from another thread, for [`Self::hear`].
    pub fn find(
        &mut self,
        path: PathBuf,
        track: AudioTrack,
        sensitivity: u8,
        tell: impl Fn(Search, News) + Send + 'static,
    ) {
        self.stop();
        self.speech = None;
        let cancel = Arc::new(Cancel::default());
        self.running = Some((Arc::clone(&cancel), 0));
        let kept = Arc::clone(&self.kept);
        let search = self.search;
        std::thread::spawn(move || {
            let found = find(&path, &track, sensitivity, &kept, &cancel, |percent| {
                tell(search, News::Percent(percent));
            });
            tell(search, News::Ended(found));
        });
    }

    /// Take in what a search told; whether it found the speech.
    pub fn hear(&mut self, search: Search, news: News) -> bool {
        let Some((_, percent)) = self.running.as_mut().filter(|_| search == self.search) else {
            return false;
        };
        match news {
            News::Percent(heard) => {
                *percent = heard;
                false
            }
            News::Ended(found) => {
                self.running = None;
                match found {
                    Ok(speech) => self.speech = Some((speech, Pauses::default())),
                    Err(error) => {
                        log::warn!("the pauses could not be found: {error}");
                        log::debug!("pauses: {error:?}");
                        self.failure = Some(error.to_string());
                    }
                }
                self.speech.is_some()
            }
        }
    }

    /// The speech to mark in a file with the cuts `now`, without its pauses of
    /// `least` seconds or more; `None` when there is no such pause, or nothing
    /// else.
    pub fn mark(&mut self, least: f64, now: Before) -> Option<Vec<Cut>> {
        let (speech, found) = self.speech.as_mut()?;
        let pauses = speech.pauses(least);
        *found = Pauses {
            count: pauses.len(),
            seconds: pauses.iter().map(|cut| cut.stop - cut.start).sum(),
        };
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
    pub fn stage(&self, cuts: Option<&[Cut]>) -> Stage<'_> {
        let Some(cuts) = cuts else {
            return Stage::NoFile;
        };
        if let Some((_, percent)) = self.running {
            return Stage::Searching(percent);
        }
        if let Some(failure) = &self.failure {
            return Stage::Failed(failure);
        }
        let Some((_, pauses)) = self.speech else {
            return if can_find_speech() {
                Stage::Ready
            } else {
                Stage::Missing
            };
        };
        if self.is_speechless {
            return Stage::NoSpeech;
        }
        match &self.marked {
            Some(marked) if marked.speech == cuts => Stage::Marked {
                pauses,
                parts: cuts.len(),
                replaced: marked.before.cuts.len(),
            },
            _ => Stage::Found(pauses),
        }
    }
}

impl Drop for PauseFinder {
    fn drop(&mut self) {
        self.stop();
    }
}

fn find(
    path: &Path,
    track: &AudioTrack,
    sensitivity: u8,
    kept: &Kept<(Sound, u8), Speech>,
    cancel: &Cancel,
    tell: impl Fn(u8),
) -> Result<Arc<Speech>, Error> {
    let key = (Sound::of(path, track.stream)?, sensitivity);
    if let Some(speech) = kept.find(&key) {
        return Ok(speech);
    }
    let mut told = 0;
    let stream = track.stream.to_string();
    let speech = find_speech(path, &stream, sensitivity, cancel, |heard| {
        let percent = track
            .seconds
            .map_or(0, |seconds| (heard / seconds * 100.0).min(100.0) as u8);
        if percent != told {
            told = percent;
            tell(percent);
        }
    })?;
    let speech = Arc::new(speech);
    kept.keep(key, Arc::clone(&speech));
    Ok(speech)
}
