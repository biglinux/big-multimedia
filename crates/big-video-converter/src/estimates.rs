//! About what the new videos will take, found while the person chooses.

use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use big_gtk_kit::timer::OnceTimer;
use big_media_app::files::mounted_drives;
use big_media_convert::{Call, Error, Estimate, News, Originals, Running, VideoEntry, VideoJob};

use big_os_kit::filesystem_capacity::filesystem_capacity;

use crate::plan::Fate;
use crate::queue::QueueEntry;

/// Videos of a queue that are looked at. The first ones tell of the rest.
pub const MOST_ESTIMATED: usize = 30;
/// How long the choices rest before videos are looked at.
const SETTLED: Duration = Duration::from_millis(500);

/// A video of the queue, and how it was asked for.
type Asked = (QueueEntry, VideoEntry);

/// Looks at one group of videos at a time, a few seconds of each.
pub struct Estimates {
    settled: OnceTimer,
    running: Option<Running<Estimate>>,
    /// Those `running` looks at, until it told of each.
    asked: Vec<Option<Asked>>,
    /// Tells the calls of `running` from those of one that was let go.
    turn: u64,
}

impl Estimates {
    pub fn new() -> Self {
        Self {
            settled: OnceTimer::new(),
            running: None,
            asked: Vec::new(),
            turn: 0,
        }
    }

    /// Something changed: `look` once nothing else did for a moment.
    pub fn changed(&self, look: impl FnOnce() + 'static) {
        self.settled.arm(SETTLED, look);
    }

    /// Look at `wanted`, unless it is at work on nothing else. `heard` runs on
    /// another thread, with the turn that [`Self::take`] asks for.
    pub fn look_at(
        &mut self,
        wanted: Vec<Asked>,
        heard: impl Fn(u64, Call<Estimate>) + Send + 'static,
    ) {
        let mut asked = self.asked.iter().flatten();
        if self.running.is_some() && asked.all(|asked| wanted.contains(asked)) {
            return;
        }
        self.stop();
        if wanted.is_empty() {
            return;
        }
        self.turn += 1;
        let turn = self.turn;
        let job = VideoJob {
            entries: wanted.iter().map(|(_, video)| video.clone()).collect(),
            originals: Originals::Keep,
            needed: Vec::new(),
        };
        self.running = Some(Running::estimates(job, move |call| heard(turn, call)));
        self.asked = wanted.into_iter().map(Some).collect();
    }

    /// Whether it is at work.
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    pub fn stop(&mut self) {
        self.running = None;
        self.asked.clear();
    }

    /// What the `call` of a `turn` tells, of each video and how it was asked for.
    pub fn take(
        &mut self,
        turn: u64,
        call: Call<Estimate>,
    ) -> Vec<(Asked, Result<Estimate, Error>)> {
        let Some(running) = self.running.as_ref().filter(|_| turn == self.turn) else {
            return Vec::new();
        };
        let told = match call {
            Call::News => {
                let finished = running
                    .take_news()
                    .into_iter()
                    .filter_map(|news| match news {
                        News::Finished(place, estimate) => Some((place, estimate)),
                        News::Progress(_) | News::Log { .. } => None,
                    });
                finished.collect()
            }
            Call::Done(estimates) => {
                self.running = None;
                estimates.into_iter().enumerate().collect::<Vec<_>>()
            }
        };
        let told = told.into_iter().filter_map(|(place, estimate)| {
            let asked = self.asked.get_mut(place)?.take()?;
            Some((asked, estimate))
        });
        told.collect()
    }
}

/// What videos come to.
#[derive(Debug, Default, PartialEq)]
pub struct Sum {
    /// Bytes of the videos.
    pub before: u64,
    /// About the bytes of the new ones, once that can be told.
    pub after: Option<u64>,
    /// About how many seconds their pictures take to encode, once that can be
    /// told; `None` too where none is encoded.
    pub takes: Option<f64>,
}

impl Sum {
    pub fn of(entries: &[QueueEntry]) -> Self {
        let mut before = 0;
        let (mut copied, mut is_known) = (0, true);
        let (mut looked_at, mut rest) = (Group::default(), Group::default());
        for entry in entries {
            let state = entry.state();
            let bytes = state.bytes();
            before += bytes;
            if state.fate() == Some(Fate::Stays) {
                // It is here to be encoded all the same.
                is_known = false;
            } else if state.is_encoded() {
                let group = match state.estimate() {
                    Some(Ok(estimate)) => {
                        looked_at.new_bytes += estimate.bytes as f64;
                        looked_at.takes += estimate.takes;
                        &mut looked_at
                    }
                    Some(Err(_)) => {
                        is_known = false;
                        continue;
                    }
                    None => &mut rest,
                };
                group.videos += 1;
                group.bytes += bytes as f64;
                group.seconds += state.seconds().unwrap_or(0.0);
            } else if let Some(bytes) = state.copied_bytes() {
                copied += bytes;
            } else {
                is_known = false;
            }
        }
        let is_enough = rest.videos == 0 || looked_at.videos >= MOST_ESTIMATED;
        let with_rest = |known: f64, rest: f64, of: f64| known * (1.0 + rest / of.max(1.0));
        let encoded = is_enough.then(|| {
            let bytes = with_rest(looked_at.new_bytes, rest.bytes, looked_at.bytes);
            let takes = with_rest(looked_at.takes, rest.seconds, looked_at.seconds);
            (bytes, takes)
        });
        let encoded = encoded.filter(|_| is_known);
        Self {
            before,
            after: encoded.map(|(bytes, _)| copied + bytes as u64),
            takes: encoded.map(|(_, takes)| takes).filter(|takes| *takes > 0.0),
        }
    }
}

/// Videos whose pictures are encoded.
#[derive(Default)]
struct Group {
    videos: usize,
    bytes: f64,
    seconds: f64,
    new_bytes: f64,
    takes: f64,
}

/// The room a drive lacks for new videos.
#[derive(Debug, PartialEq, Eq)]
pub struct Lacking {
    pub bytes: u64,
    /// Where it is mounted; `None` for what is not a drive of its own.
    pub drive: Option<PathBuf>,
}

/// The folders the new videos of `entries` go to, `folder` or that of each
/// source, with about the bytes they take there, once that can be told.
pub fn needed(entries: &[QueueEntry], folder: Option<&Path>) -> Vec<(PathBuf, u64)> {
    let mut folders: BTreeMap<PathBuf, Vec<QueueEntry>> = BTreeMap::new();
    for entry in entries {
        let state = entry.state();
        if let Some(folder) = folder.or(state.path.parent()) {
            let group = folders.entry(folder.to_owned()).or_default();
            group.push(entry.clone());
        }
    }
    let known = folders.into_iter().filter_map(|(folder, entries)| {
        let bytes = Sum::of(&entries).after?;
        Some((folder, bytes))
    });
    known.collect()
}

/// The drive that lacks the most room for what is `needed`. Blocks.
pub fn lacking(needed: Vec<(PathBuf, u64)>) -> Option<Lacking> {
    let mut drives = BTreeMap::new();
    for (folder, bytes) in needed {
        if let Ok(metadata) = std::fs::metadata(&folder) {
            drives.entry(metadata.dev()).or_insert((folder, 0)).1 += bytes;
        }
    }
    let lacking = drives.into_values().filter_map(|(folder, bytes)| {
        let room = filesystem_capacity(&folder).ok()?.available_bytes;
        Some((bytes.checked_sub(room)?, folder))
    });
    let (bytes, folder) = lacking.max().filter(|(bytes, _)| *bytes > 0)?;
    let drive = mounted_drives()
        .into_iter()
        .find(|drive| folder.starts_with(drive));
    Some(Lacking { bytes, drive })
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use big_media_convert::{Cancel, VideoSource};

    use super::*;
    use crate::choices::Choices;
    use crate::queue::Queue;

    #[test]
    fn a_drive_lacks_what_all_its_folders_need() {
        let folders = [(); 2].map(|()| tempfile::tempdir().expect("a folder"));
        let needed = |bytes: u64| {
            let folders = folders.iter().map(|folder| folder.path().to_owned());
            folders.map(|folder| (folder, bytes)).collect::<Vec<_>>()
        };
        assert_eq!(lacking(needed(0)), None);
        let much = 1 << 60;
        let lacking = lacking(needed(much)).expect("a full drive");
        assert!(lacking.bytes > much, "{lacking:?}");
    }

    #[test]
    fn the_first_videos_tell_of_the_rest() {
        let folder = tempfile::tempdir().expect("a folder");
        let path = folder.path().join("film.avi");
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-f", "lavfi"])
            .args(["-i", "testsrc2=size=64x64:rate=25:duration=2"])
            .args(["-c:v", "mpeg4"])
            .arg(&path)
            .status()
            .expect("ffmpeg");
        assert!(made.success());
        let choices = Choices::default();
        let mut queue = Queue::default();
        let paths = (0..MOST_ESTIMATED * 2).map(|number| format!("/{number}.avi").into());
        let (added, _) = queue.add(paths.collect(), None);
        for (id, _) in added {
            let source = VideoSource::open(&path, &Cancel::default()).expect("a video");
            queue.inspected(id, vec![source], &choices);
        }
        let entries: Vec<_> = queue.iter().collect();
        let wanted = queue.to_estimate(&choices, None);
        assert_eq!(wanted.len(), MOST_ESTIMATED);
        let old = std::fs::metadata(&path).expect("its size").len();
        let before = old * entries.len() as u64;
        for (entry, of) in wanted {
            assert_eq!(Sum::of(&entries).after, None);
            let estimate = Estimate {
                bytes: 1000,
                files: 1,
                takes: 2.0,
                smaller: None,
                files_with_detail: None,
            };
            entry.update(|state| state.estimated(of, Ok(estimate), &choices));
        }
        let told = Sum {
            before,
            after: Some(1000 * entries.len() as u64),
            takes: Some(2.0 * entries.len() as f64),
        };
        assert_eq!(Sum::of(&entries), told);
        assert!(queue.to_estimate(&choices, None).is_empty());
        let smaller = Choices {
            size: Some((32, 32)),
            ..Choices::default()
        };
        queue.plan(&smaller);
        assert_eq!(queue.to_estimate(&smaller, None).len(), MOST_ESTIMATED);
        let elsewhere = Choices {
            folder: Some("/elsewhere".into()),
            ..smaller.clone()
        };
        let sized = |choices| {
            queue
                .to_estimate(choices, None)
                .into_iter()
                .map(|(_, of)| of)
        };
        assert!(sized(&smaller).eq(sized(&elsewhere)));
    }
}
