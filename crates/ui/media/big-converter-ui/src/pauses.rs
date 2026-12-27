//! Looking for the pauses in the speech of a recording.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use big_media_convert::{Cancel, Cut, Error, Speech, can_find_speech, find_speech};
use big_media_data::i18n::{i18n, ni18n};
use big_media_widgets::time::playback_time;

use crate::kept::{Kept, Sound};

/// The least pauses offered, in seconds.
pub const PAUSE_LENGTHS: [f64; 3] = [0.5, 1.0, 2.0];
/// Recordings kept, of 1.4 MB for each hour.
const MOST_KEPT: usize = 4;

/// Tells one search from those before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Search(u64);

/// What a search tells.
#[derive(Debug)]
pub enum SearchNews {
    /// So many percent of the sound was heard.
    Percent(u8),
    /// It is over.
    Ended(Result<Arc<Speech>, Error>),
}

/// Where a search for pauses stands, and what became of those found.
#[derive(Debug, PartialEq)]
pub enum PauseStage<'a> {
    /// There is no sound to look in, and why.
    Nowhere(String),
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
    /// The search is over, and its pauses are where they were.
    Found(Pauses),
    /// The pauses are left out.
    Used {
        /// What was done, in a few words.
        brief: String,
        /// The same, in full.
        title: String,
        /// What else there is to know of it.
        notes: String,
    },
}

impl PauseStage<'_> {
    /// How it goes in a word or two; nothing where there is nothing to tell.
    #[must_use]
    pub fn brief(&self) -> Option<String> {
        match self {
            Self::Searching(percent) => {
                Some(i18n("{percent}%").replace("{percent}", &percent.to_string()))
            }
            Self::Failed(_) => Some(i18n("Failed")),
            Self::Used { brief, .. } => Some(brief.clone()),
            _ => None,
        }
    }
}

/// How many pauses there are, and their length together in seconds.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Pauses {
    /// How many.
    pub count: usize,
    /// Of all of them.
    pub seconds: f64,
}

impl Pauses {
    /// Those of `cuts`.
    #[must_use]
    pub fn of(cuts: &[Cut]) -> Self {
        Self {
            count: cuts.len(),
            seconds: cuts.iter().map(|cut| cut.stop - cut.start).sum(),
        }
    }

    /// What a recording gets without them.
    #[must_use]
    pub fn text(self) -> String {
        if self.count == 0 {
            return i18n("No pauses found. Nothing would change.");
        }
        ni18n(
            "{count} pause · {duration} shorter",
            "{count} pauses · {duration} shorter",
            self.count as u64,
        )
        .replace("{count}", &self.count.to_string())
        .replace("{duration}", &playback_time(self.seconds))
    }
}

/// Listens for the speech of one recording at a time, the last asked for.
pub struct PauseSearch {
    kept: Arc<Kept<(Sound, u8), Speech>>,
    /// The last search begun; only it is heard.
    search: Search,
    running: Option<(Arc<Cancel>, u8)>,
    failure: Option<String>,
    speech: Option<Arc<Speech>>,
}

impl Default for PauseSearch {
    fn default() -> Self {
        Self {
            kept: Arc::new(Kept::new(MOST_KEPT)),
            search: Search::default(),
            running: None,
            failure: None,
            speech: None,
        }
    }
}

impl PauseSearch {
    /// Stop, and forget the recording.
    pub fn forget(&mut self) {
        self.stop();
        self.speech = None;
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
    #[must_use]
    pub fn is_searching(&self) -> bool {
        self.running.is_some()
    }

    /// The speech of the recording, once it is known.
    #[must_use]
    pub fn speech(&self) -> Option<&Speech> {
        self.speech.as_deref()
    }

    /// Look in the sound `stream` of the file at `path`, by FFmpeg's name of
    /// it, in place of what was being looked for. The percent told are of
    /// `seconds`. `tell` gets the news from another thread, for
    /// [`Self::hear`].
    pub fn find(
        &mut self,
        path: PathBuf,
        stream: String,
        seconds: Option<f64>,
        sensitivity: u8,
        tell: impl Fn(Search, SearchNews) + Send + 'static,
    ) {
        self.forget();
        let cancel = Arc::new(Cancel::default());
        self.running = Some((Arc::clone(&cancel), 0));
        let kept = Arc::clone(&self.kept);
        let search = self.search;
        std::thread::spawn(move || {
            let mut told = 0;
            let found = find(&path, &stream, sensitivity, &kept, &cancel, |heard| {
                let part = seconds.map_or(0.0, |seconds| heard / seconds);
                let percent = (part * 100.0).min(100.0) as u8;
                if percent != told {
                    told = percent;
                    tell(search, SearchNews::Percent(percent));
                }
            });
            tell(search, SearchNews::Ended(found));
        });
    }

    /// Take in what a search told; whether it found the speech.
    pub fn hear(&mut self, search: Search, news: SearchNews) -> bool {
        let Some((_, percent)) = self.running.as_mut().filter(|_| search == self.search) else {
            return false;
        };
        match news {
            SearchNews::Percent(heard) => *percent = heard,
            SearchNews::Ended(found) => {
                self.running = None;
                match found {
                    Ok(speech) => self.speech = Some(speech),
                    Err(error) => {
                        // FFmpeg's own text names the file by its whole path.
                        log::warn!("the pauses could not be found");
                        log::debug!("pauses: {error:?}");
                        self.failure = Some(error.to_string());
                    }
                }
            }
        }
        self.speech.is_some()
    }

    /// Where the search stands; nothing once the speech is known.
    #[must_use]
    pub fn stage(&self) -> Option<PauseStage<'_>> {
        if let Some((_, percent)) = self.running {
            return Some(PauseStage::Searching(percent));
        }
        if let Some(failure) = &self.failure {
            return Some(PauseStage::Failed(failure));
        }
        self.speech.is_none().then(|| {
            if can_find_speech() {
                PauseStage::Ready
            } else {
                PauseStage::Missing
            }
        })
    }
}

impl Drop for PauseSearch {
    fn drop(&mut self) {
        self.stop();
    }
}

fn find(
    path: &Path,
    stream: &str,
    sensitivity: u8,
    kept: &Kept<(Sound, u8), Speech>,
    cancel: &Cancel,
    on_progress: impl FnMut(f64),
) -> Result<Arc<Speech>, Error> {
    let key = (Sound::of(path, stream)?, sensitivity);
    if let Some(speech) = kept.find(&key) {
        return Ok(speech);
    }
    let speech = find_speech(path, stream, sensitivity, cancel, on_progress)?;
    let speech = Arc::new(speech);
    kept.keep(key, Arc::clone(&speech));
    Ok(speech)
}
