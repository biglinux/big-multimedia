//! What a conversion came to, in words.

use std::path::PathBuf;

use big_media_convert::Error;
use big_media_data::i18n::{i18n, ni18n};
use big_relm4_components::text::file_size;

use crate::queue::{Outcome, QueueEntry};

/// What a conversion came to.
#[derive(Default)]
pub struct Done {
    /// How many videos were converted.
    videos: usize,
    /// How many new videos came of them; none when only subtitles were wanted.
    new_videos: usize,
    pub files: Vec<PathBuf>,
    /// Bytes of those videos before and after.
    before: u64,
    after: u64,
    pub failed: Vec<QueueEntry>,
    /// How many the person did not wait for.
    pub cancelled: usize,
    /// Originals that left, and those that were to and did not.
    pub gone: usize,
    pub kept: usize,
}

impl Done {
    /// What `entries`, which are over, came to with these `outcomes`.
    pub fn of(entries: &[QueueEntry], outcomes: &[Outcome]) -> Self {
        let mut done = Self::default();
        for (entry, outcome) in entries.iter().zip(outcomes) {
            match outcome {
                Ok(made) => {
                    done.videos += 1;
                    done.new_videos += made.videos().count();
                    done.files.extend(made.outputs.iter().cloned());
                    let state = entry.state();
                    done.before += state.bytes();
                    done.after += made.sizes.iter().sum::<u64>();
                    match state.original() {
                        Some(original) if original.is_kept => done.kept += 1,
                        Some(_) => done.gone += 1,
                        None => {}
                    }
                }
                Err(Error::Cancelled) => done.cancelled += 1,
                Err(_) => done.failed.push(entry.clone()),
            }
        }
        done
    }

    /// How many are ready and how many are not; `None` where the person
    /// cancelled it before any was.
    pub fn title(&self) -> Option<String> {
        let (made, failed, files) = (self.videos, self.failed.len(), self.new_videos);
        let ready = if files == 0 {
            let subtitles = self.files.len();
            ni18n(
                "{count} subtitle file is ready",
                "{count} subtitle files are ready",
                subtitles as u64,
            )
            .replace("{count}", &subtitles.to_string())
        } else {
            ni18n(
                "{count} video is ready",
                "{count} videos are ready",
                made as u64,
            )
            .replace("{count}", &made.to_string())
        };
        let not_ready = ni18n(
            "{count} video could not be converted",
            "{count} videos could not be converted",
            failed as u64,
        )
        .replace("{count}", &failed.to_string());
        let cancelled = ni18n(
            "{count} video was not converted",
            "{count} videos were not converted",
            self.cancelled as u64,
        )
        .replace("{count}", &self.cancelled.to_string());
        let ready = if files > made {
            let told = ni18n(
                "{ready}, in {count} file",
                "{ready}, in {count} files",
                files as u64,
            );
            told.replace("{ready}", &ready)
                .replace("{count}", &files.to_string())
        } else {
            ready
        };
        let mut told = Vec::new();
        for (count, words) in [
            (made, ready),
            (failed, not_ready),
            (self.cancelled, cancelled),
        ] {
            if count > 0 {
                told.push(words);
            }
        }
        (made + failed > 0).then(|| told.join(" · "))
    }

    /// What there is to tell of them. `place` is where they are, unless that is
    /// beside the originals.
    pub fn told(&self, place: Option<String>) -> String {
        let mut told = Vec::new();
        if self.videos > 0 && self.new_videos == 0 {
            told.push(match place {
                None => i18n("In the same folder as the videos."),
                Some(place) => i18n("In {place}.").replace("{place}", &place),
            });
        } else if self.videos > 0 {
            let sizes = i18n("From {before} to {after}")
                .replace("{before}", &file_size(self.before))
                .replace("{after}", &file_size(self.after));
            let whole = match place {
                None => i18n("{sizes}, in the same folder as the originals."),
                Some(place) => i18n("{sizes}, in {place}.").replace("{place}", &place),
            };
            told.push(whole.replace("{sizes}", &sizes));
        }
        told.extend(self.originals_told());
        told.join(" ")
    }

    /// What became of the originals, when they were to leave.
    fn originals_told(&self) -> Vec<String> {
        let mut told = Vec::new();
        if self.gone > 0 {
            let gone = ni18n(
                "{count} original was removed.",
                "{count} originals were removed.",
                self.gone as u64,
            );
            told.push(gone.replace("{count}", &self.gone.to_string()));
        }
        if self.kept > 0 {
            let kept = ni18n(
                "{count} original was kept.",
                "{count} originals were kept.",
                self.kept as u64,
            );
            told.push(kept.replace("{count}", &self.kept.to_string()));
        }
        if !self.failed.is_empty() && self.gone == 0 {
            told.push(i18n("The originals did not change."));
        }
        told
    }
}
