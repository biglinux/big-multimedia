//! Runs one job for the window that asks: the job comes on standard input, what
//! it tells goes to standard output, and it stops when the input closes.
//!
//! A person starts it as `big-video-converter`: see [`command_line`].

mod command_line;

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use big_media_convert::{
    Answer, Cancel, News, Originals, Request, TAKES_REQUEST, convert_videos, estimate_videos, run,
};
use big_os_kit::signal_pipe;
use gio::prelude::*;
use rustix::process::Signal;
use serde::Serialize;

fn main() -> ExitCode {
    if let Err(error) = speak_the_language() {
        eprintln!("big-media-converter: {error}");
    }
    let mut arguments = std::env::args_os();
    let name = arguments.next().unwrap_or_default();
    if Path::new(&name).file_name() == Some(OsStr::new(command_line::NAME)) {
        return ExitCode::from(command_line::run(arguments));
    }
    if arguments.next().is_none_or(|first| first != TAKES_REQUEST) {
        eprintln!("big-media-converter is started by the players and the converters.");
        return ExitCode::from(2);
    }
    match answer() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("big-media-converter: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Take the texts from where the program that asks has them.
fn speak_the_language() -> io::Result<()> {
    // SAFETY: no other thread runs yet, so none reads the locale.
    unsafe { gettextrs::setlocale(gettextrs::LocaleCategory::LcAll, "") };
    let (Some(domain), Some(folder)) = (
        std::env::var_os("TEXTDOMAIN"),
        std::env::var_os("TEXTDOMAINDIR"),
    ) else {
        return Ok(());
    };
    let domain = domain.into_encoded_bytes();
    gettextrs::bindtextdomain(domain.clone(), folder)?;
    gettextrs::bind_textdomain_codeset(domain.clone(), "UTF-8")?;
    gettextrs::textdomain(domain)?;
    Ok(())
}

/// Run the job on standard input.
fn answer() -> io::Result<()> {
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    let request = serde_json::from_str(&line)?;
    let cancel = Arc::new(Cancel::default());
    let leash = Arc::clone(&cancel);
    std::thread::spawn(move || {
        // Ends as the window lets go, or is gone.
        for line in io::stdin().lines().map_while(Result::ok) {
            if let Ok(entry) = line.parse() {
                leash.skip(entry);
            }
        }
        leash.cancel();
    });
    let signals = [Signal::INT, Signal::TERM, Signal::HUP];
    cancel_on_signals(&signals, Arc::clone(&cancel))?;
    match request {
        Request::Sound(job) => {
            let remove = |path: &Path| remove(path, job.originals);
            say(&Answer::Done(run(&job, &cancel, &news(&cancel), &remove)))
        }
        Request::Videos(job) => {
            let remove = |path: &Path| remove(path, job.originals);
            say(&Answer::Done(convert_videos(
                &job,
                None,
                &cancel,
                &news(&cancel),
                &remove,
            )))
        }
        Request::Estimates(job) => say(&Answer::Done(estimate_videos(
            &job,
            &cancel,
            &news(&cancel),
        ))),
    }
}

/// Ask for `cancel` when one of `signals` ends the program, which is then told
/// the signal. 0 is none.
fn cancel_on_signals(signals: &[Signal], cancel: Arc<Cancel>) -> io::Result<Arc<AtomicU8>> {
    let mut signals = File::from(signal_pipe::install(signals)?);
    let ended_by = Arc::new(AtomicU8::new(0));
    let told = Arc::clone(&ended_by);
    std::thread::spawn(move || {
        let mut signal = [0];
        while signals.read_exact(&mut signal).is_ok() {
            told.store(signal[0], Ordering::Release);
            cancel.cancel();
        }
    });
    Ok(ended_by)
}

/// Says what a job tells, and stops the job once nobody hears it.
fn news<Made: Serialize>(cancel: &Cancel) -> impl Fn(News<Made>) + Sync {
    |news| {
        if say(&Answer::News(news)).is_err() {
            cancel.cancel();
        }
    }
}

fn say(answer: &Answer<impl Serialize>) -> io::Result<()> {
    let mut line = serde_json::to_vec(answer)?;
    line.push(b'\n');
    io::stdout().write_all(&line)
}

/// Take the original at `path` to where `originals` says.
fn remove(path: &Path, originals: Originals) -> io::Result<()> {
    if originals == Originals::Delete {
        return std::fs::remove_file(path);
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "kept: trash_file is in the runtime crate, which would bring mpv and GTK here"
    )]
    let trashed = gio::File::for_path(path).trash(gio::Cancellable::NONE);
    trashed.map_err(io::Error::other)
}
