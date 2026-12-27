//! Jobs run by a program of their own, so that what a conversion takes ends
//! with it and nothing FFmpeg does reaches a window.

use std::fmt;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};

use big_media_data::i18n::{catalogs, i18n};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::batch::{Converted, Outcome};
use crate::error::{Error, Result};
use crate::job::Job;
use crate::news::News;
use crate::process::Cancel;
use crate::video::{ConvertedVideo, Estimate, VideoJob};

/// The program, installed beside those that ask it.
const PROGRAM: &str = "big-media-converter";
/// Its argument for a [`Request`] on its standard input.
pub const TAKES_REQUEST: &str = "--request";

/// What the program is asked, as a line of JSON. Each line after it is the
/// place of an entry to leave out. It works until its input closes, which stops
/// it.
#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    /// For [`crate::run`].
    Sound(Box<Job>),
    /// For [`crate::convert_videos`].
    Videos(VideoJob),
    /// For [`crate::estimate_videos`].
    Estimates(VideoJob),
}

/// What the program answers, each as a line of JSON.
#[derive(Debug, Serialize, Deserialize)]
pub enum Answer<Made> {
    /// What the job tells on its way.
    News(News<Made>),
    /// What became of each entry. The last answer.
    Done(Vec<std::result::Result<Made, Error>>),
}

/// The program that runs jobs.
#[derive(Debug, Clone)]
pub struct Converter(PathBuf);

impl Converter {
    /// The one in the folder of the program that calls, or in the nearest one
    /// that holds this folder, as Cargo has the tests.
    ///
    /// # Errors
    ///
    /// The system does not say where the caller is, or there is none.
    pub fn beside_this() -> io::Result<Self> {
        let this = std::env::current_exe()?;
        let mut near = this
            .ancestors()
            .map(|folder| folder.with_file_name(PROGRAM));
        near.find(|path| path.is_file())
            .map(Self)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, PROGRAM))
    }

    /// The one at `path`.
    #[must_use]
    pub fn at(path: PathBuf) -> Self {
        Self(path)
    }

    /// Run `job` as [`crate::run`] does. Blocks.
    pub fn run(&self, job: Job, cancel: &Cancel, report: &dyn Fn(News<Converted>)) -> Vec<Outcome> {
        let entries = job.entries.len();
        self.ask(&Request::Sound(Box::new(job)), entries, cancel, report)
    }

    /// Run `job` as [`crate::convert_videos`] does. Blocks.
    pub fn convert_videos(
        &self,
        job: VideoJob,
        cancel: &Cancel,
        report: &dyn Fn(News<ConvertedVideo>),
    ) -> Vec<std::result::Result<ConvertedVideo, Error>> {
        let entries = job.entries.len();
        self.ask(&Request::Videos(job), entries, cancel, report)
    }

    /// Tell of `job` as [`crate::estimate_videos`] does. Blocks.
    pub fn estimate_videos(
        &self,
        job: VideoJob,
        cancel: &Cancel,
        report: &dyn Fn(News<Estimate>),
    ) -> Vec<std::result::Result<Estimate, Error>> {
        let entries = job.entries.len();
        self.ask(&Request::Estimates(job), entries, cancel, report)
    }

    fn ask<Made: DeserializeOwned + Clone>(
        &self,
        request: &Request,
        entries: usize,
        cancel: &Cancel,
        report: &dyn Fn(News<Made>),
    ) -> Vec<Result<Made>> {
        let mut finished = vec![None; entries];
        let done = self.answers(request, cancel, |news| {
            if let News::Finished(entry, made) = &news
                && let Some(finished) = finished.get_mut(*entry)
            {
                *finished = Some(made.clone());
            }
            report(news);
        });
        cancel.let_go();
        done.unwrap_or_else(|error| {
            // What has its name already is not taken back.
            let ended = |made: Option<Result<Made>>| made.unwrap_or_else(|| Err(error.clone()));
            finished.into_iter().map(ended).collect()
        })
    }

    fn answers<Made: DeserializeOwned>(
        &self,
        request: &Request,
        cancel: &Cancel,
        report: impl FnMut(News<Made>),
    ) -> Result<Vec<Result<Made>>> {
        cancel.check()?;
        let mut command = Command::new(&self.0);
        if let Some((domain, folder)) = catalogs() {
            command
                .env("TEXTDOMAIN", domain)
                .env("TEXTDOMAINDIR", folder);
        }
        let mut child = command
            .arg(TAKES_REQUEST)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|error| not_started(&self.0.display(), &error))?;
        let done = talk(&mut child, request, cancel, report);
        if done.is_err() {
            cancel.let_go();
        }
        let status = child.wait()?;
        cancel.check()?;
        done.map_err(|error| {
            Error::with_details(
                i18n("The conversion ended before it was done. Try again."),
                format!("{PROGRAM}: {status}, {error}"),
            )
        })
    }
}

fn not_started(program: &dyn fmt::Display, error: &io::Error) -> Error {
    Error::with_details(
        i18n("A program this conversion needs could not be started."),
        format!("{program}: {error}"),
    )
}

/// A job the program runs, heard on a thread of its own. Dropping it stops the
/// job.
#[derive(Debug)]
pub struct Running<Made> {
    cancel: Arc<Cancel>,
    fresh: Arc<Mutex<Vec<News<Made>>>>,
}

/// What a [`Running`] job calls for.
#[derive(Debug)]
pub enum Call<Made> {
    /// [`Running::take_news`] has something.
    News,
    /// It is over, with what became of each entry.
    Done(Vec<std::result::Result<Made, Error>>),
}

impl Running<Converted> {
    /// Start `job` as [`crate::run`] does; `call` runs on another thread.
    pub fn sound(job: Job, call: impl Fn(Call<Converted>) + Send + 'static) -> Self {
        let entries = job.entries.len();
        Self::start(entries, call, |converter, cancel, report| {
            converter.run(job, cancel, report)
        })
    }
}

impl Running<ConvertedVideo> {
    /// Start `job` as [`crate::convert_videos`] does; `call` runs on another
    /// thread.
    pub fn videos(job: VideoJob, call: impl Fn(Call<ConvertedVideo>) + Send + 'static) -> Self {
        let entries = job.entries.len();
        Self::start(entries, call, |converter, cancel, report| {
            converter.convert_videos(job, cancel, report)
        })
    }

    /// Leave out the video at `entry`, also when it is being converted.
    pub fn skip(&self, entry: usize) {
        self.cancel.skip(entry);
    }
}

impl Running<Estimate> {
    /// Tell of `job` as [`crate::estimate_videos`] does; `call` runs on another
    /// thread.
    pub fn estimates(job: VideoJob, call: impl Fn(Call<Estimate>) + Send + 'static) -> Self {
        let entries = job.entries.len();
        Self::start(entries, call, |converter, cancel, report| {
            converter.estimate_videos(job, cancel, report)
        })
    }
}

type Outcomes<Made> = Vec<std::result::Result<Made, Error>>;

impl<Made: Send + 'static> Running<Made> {
    fn start(
        entries: usize,
        call: impl Fn(Call<Made>) + Send + 'static,
        convert: impl FnOnce(&Converter, &Cancel, &dyn Fn(News<Made>)) -> Outcomes<Made>
        + Send
        + 'static,
    ) -> Self {
        let cancel = Arc::new(Cancel::default());
        let fresh = Arc::new(Mutex::new(Vec::new()));
        let running = Self {
            cancel: Arc::clone(&cancel),
            fresh: Arc::clone(&fresh),
        };
        std::thread::spawn(move || {
            let report = |news| {
                let mut fresh = fresh.lock().unwrap_or_else(PoisonError::into_inner);
                fresh.push(news);
                // The window takes all there is each time it is called.
                let is_first = fresh.len() == 1;
                drop(fresh);
                if is_first {
                    call(Call::News);
                }
            };
            call(Call::Done(match Converter::beside_this() {
                Ok(converter) => convert(&converter, &cancel, &report),
                Err(error) => {
                    let failed = |_| Err(not_started(&PROGRAM, &error));
                    (0..entries).map(failed).collect()
                }
            }));
        });
        running
    }

    /// What was told since the last time.
    #[must_use]
    pub fn take_news(&self) -> Vec<News<Made>> {
        std::mem::take(&mut *self.fresh.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Stop it; it still calls when it is over.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
}

impl<Made> Drop for Running<Made> {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Send `request` to `child`, which `cancel` can stop from then on, and hear it
/// to the end.
fn talk<Made: DeserializeOwned>(
    child: &mut Child,
    request: &Request,
    cancel: &Cancel,
    mut report: impl FnMut(News<Made>),
) -> io::Result<Vec<Result<Made>>> {
    if let Some(input) = child.stdin.take() {
        let mut input = BufWriter::new(input);
        serde_json::to_writer(&mut input, request)?;
        input.write_all(b"\n")?;
        cancel.hold(input.into_inner()?);
    }
    let output = child.stdout.take().into_iter().map(BufReader::new);
    for line in output.flat_map(BufRead::lines) {
        match serde_json::from_str(&line?)? {
            Answer::News(news) => report(news),
            Answer::Done(outcomes) => return Ok(outcomes),
        }
    }
    Err(io::ErrorKind::UnexpectedEof.into())
}
