//! Hand files to the BigLinux converter GUIs. The players do no conversion of
//! their own. A video edited in the player travels as a job file
//! ([`VideoJob`], the format Big Video Converter's `docs/player-job.md`
//! describes); a sound's cuts travel as `--segments=START-END,...` (seconds),
//! which the audio converter reads into its queue before the user converts,
//! with `--join` when they are to become one file.

use std::ffi::{OsStr, OsString};
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gdk::prelude::*;
use serde::Serialize;

use crate::i18n::i18n;

/// Video converter GUI. Plain `big-video-converter` is the headless CLI, which
/// would start converting at once with default settings.
pub const VIDEO_CONVERTER: &str = "big-video-converter-gui";
/// Audio converter GUI; it also takes video files and keeps only their audio.
pub const AUDIO_CONVERTER: &str = "big-audio-converter-gui";

/// True when `program` is on `PATH`.
pub fn is_installed(program: &str) -> bool {
    gtk::glib::find_program_in_path(program).is_some()
}

/// Open `paths` in the converter `program`, with the cuts to keep, if any.
/// Returns what to tell the person when the converter could not be started.
pub fn open(program: &str, paths: &[String], cuts: &[(f64, f64)]) -> Option<String> {
    start(program, &converter_args(cuts), paths)
}

/// Open the sound of `path` in Big Audio Converter, `cuts` set there to become
/// one file. `tell` gets what to say to the person when it could not be
/// started, or is too old to be asked to join: it then opens with the cuts
/// alone, for the person to join them there.
pub fn open_joined(path: &str, cuts: &[(f64, f64)], tell: impl FnOnce(String) + 'static) {
    open_joined_in(AUDIO_CONVERTER.to_owned(), path, cuts, tell);
}

fn open_joined_in(
    program: String,
    path: &str,
    cuts: &[(f64, f64)],
    tell: impl FnOnce(String) + 'static,
) {
    let mut args = vec![OsString::from(&program), "--join".into()];
    args.extend(converter_args(cuts));
    let file = gio::File::for_commandline_arg(path);
    args.push(file.path().map_or_else(|| path.into(), Into::into));
    let argv: Vec<&OsStr> = args.iter().map(OsString::as_os_str).collect();
    let started = Instant::now();
    let process = match converter_launcher().spawn(&argv) {
        Ok(process) => process,
        Err(error) => {
            log::warn!("could not launch {program}: {error}");
            tell(i18n("Could not launch the converter"));
            return;
        }
    };
    let (path, cuts) = (path.to_owned(), cuts.to_vec());
    let waited = process.clone();
    process.wait_async(None::<&gio::Cancellable>, move |result| {
        let refused = result.is_ok()
            && waited.has_exited()
            && waited.exit_status() == UNKNOWN_OPTION
            && started.elapsed() < OPTIONS_READ_WITHIN;
        if refused {
            tell(open(&program, &[path], &cuts).unwrap_or_else(|| {
                i18n("This version of Big Audio Converter does not join the cuts by itself. Choose there to join the segments, or update it.")
            }));
        }
    });
}

/// The status a GLib program exits with, before any window, for an option it
/// does not know.
const UNKNOWN_OPTION: i32 = 1;
/// Past this, an exit with that status is a window the person already used.
const OPTIONS_READ_WITHIN: Duration = Duration::from_secs(30);

/// A video edited in the player, as Big Video Converter takes it: the
/// format its `docs/player-job.md` describes, version 1.
#[derive(Debug, Serialize)]
pub struct VideoJob {
    version: u32,
    pub source: JobSource,
    /// The parts to keep, sorted and disjoint; empty keeps the whole video.
    pub ranges: Vec<JobRange>,
    ranges_mode: &'static str,
    pub adjust: JobAdjust,
}

impl VideoJob {
    /// A job keeping `ranges` of `source`, with nothing adjusted yet.
    #[must_use]
    pub fn new(source: JobSource, ranges: Vec<JobRange>) -> Self {
        Self {
            version: 1,
            source,
            ranges,
            ranges_mode: "keep",
            adjust: JobAdjust::default(),
        }
    }
}

/// The file the job edits, as it was when the player saved.
#[derive(Debug, Serialize)]
pub struct JobSource {
    pub path: PathBuf,
    pub size: u64,
    /// Seconds.
    pub duration: f64,
}

/// One part, in seconds.
#[derive(Debug, Serialize)]
pub struct JobRange {
    pub start: f64,
    pub end: f64,
}

/// What the player changed; a field left empty is not sent, so the converter
/// leaves that part of the picture or sound as it is.
#[derive(Debug, Default, Serialize)]
pub struct JobAdjust {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_colors: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<JobPicture>,
    /// Kelvin.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crop: Option<JobCrop>,
    /// Degrees clockwise: 0, 90, 180 or 270.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rotation: Option<i64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub flip_h: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub flip_v: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<JobEffect>,
    /// The gain in dB of each band's filter, 31 Hz to 16 kHz.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub equalizer: Option<[f64; 10]>,
    /// Seconds; positive plays the sound later.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_delay: Option<f64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub stabilize: bool,
}

/// mpv's video equalizer, each from -100 to 100.
#[derive(Debug, Serialize)]
pub struct JobPicture {
    pub brightness: i64,
    pub contrast: i64,
    pub saturation: i64,
    pub gamma: i64,
    pub hue: i64,
}

/// A rectangle of the source frame, in its pixels.
#[derive(Debug, Serialize)]
pub struct JobCrop {
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
}

/// An effect by the name the converter knows, with its level when it has one.
#[derive(Clone, Debug, Serialize)]
pub struct JobEffect {
    pub id: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<f64>,
}

/// Hand `job` to Big Video Converter: written where it reads jobs, then
/// opened with `--job`. `on_failure` gets what to tell the person when the job
/// could not be written or the converter turned it down: one older than the
/// job format exits at once with an unknown option, and its window never opens.
pub fn hand_job(job: &VideoJob, on_failure: impl FnOnce(String) + 'static) {
    // The job is UTF-8 JSON, which cannot name any other path.
    if job.source.path.to_str().is_none() {
        on_failure(i18n(
            "Big Video Converter cannot open this video: its name, or the name of a folder that holds it, uses an older text encoding. Rename it, then try again.",
        ));
        return;
    }
    let path = match write_job(job) {
        Ok(path) => path,
        Err(error) => {
            log::warn!("could not write the converter's job: {error}");
            on_failure(i18n("Could not hand the video to the converter"));
            return;
        }
    };
    let mut arg = OsString::from("--job=");
    arg.push(&path);
    let process = match converter_launcher().spawn(&[OsStr::new(VIDEO_CONVERTER), &arg]) {
        Ok(process) => process,
        Err(error) => {
            log::warn!("could not launch {VIDEO_CONVERTER}: {error}");
            let _ = std::fs::remove_file(&path);
            on_failure(i18n("Could not launch the converter"));
            return;
        }
    };
    let waited = process.clone();
    process.wait_async(None::<&gio::Cancellable>, move |result| {
        // The converter deletes the job once it is queued. Still there when the
        // process ends, it was never taken: refused with JOB_REFUSED, after the
        // converter told the person why itself, or ignored by a converter that
        // predates jobs, which exits at once without opening a window.
        if result.is_err() || !path.exists() {
            return;
        }
        let _ = std::fs::remove_file(&path);
        if waited.has_exited() && waited.exit_status() == JOB_REFUSED {
            return;
        }
        log::warn!("{VIDEO_CONVERTER} did not take the job");
        on_failure(i18n(
            "Big Video Converter did not take the video: update it to save edits from the player",
        ));
    });
}

/// The status Big Video Converter exits with when it read a job and turned it
/// down, as its `docs/player-job.md` describes.
const JOB_REFUSED: i32 = 2;

/// A launcher for the converter with the person's environment and an
/// activation token, so the compositor focuses its window.
fn converter_launcher() -> gio::SubprocessLauncher {
    let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::NONE);
    for (variable, value) in big_os_kit::subprocess::person_environment() {
        match value {
            Some(value) => launcher.setenv(variable, value, true),
            None => launcher.unsetenv(variable),
        }
    }
    if let Some(display) = gdk::Display::default()
        && let Some(token) = display
            .app_launch_context()
            .startup_notify_id(None::<&gio::AppInfo>, &[])
    {
        launcher.setenv("XDG_ACTIVATION_TOKEN", &token, true);
        launcher.setenv("DESKTOP_STARTUP_ID", &token, true);
    }
    launcher
}

/// Publish `job` under `$XDG_STATE_HOME/big-video-converter/jobs/`, readable
/// by this user alone, and return its path.
fn write_job(job: &VideoJob) -> std::io::Result<PathBuf> {
    let folder = glib::user_state_dir()
        .join("big-video-converter")
        .join("jobs");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)?;
    let path = folder.join(format!("{}.json", glib::uuid_string_random()));
    let bytes = serde_json::to_vec(job).map_err(std::io::Error::other)?;
    big_os_kit::storage::atomic_write_private(&path, &bytes)?;
    Ok(path)
}

/// Start `program` with `args` and `paths`; returns what to tell the person
/// when it could not be started.
fn start(program: &str, args: &[OsString], paths: &[String]) -> Option<String> {
    // The launch context hands the converter an activation token, so the
    // compositor focuses its window.
    let context = gdk::Display::default().map(|display| display.app_launch_context());
    // The converter shows the person's numbers, not the player's C.
    if let Some(context) = &context {
        for (variable, value) in big_os_kit::subprocess::person_environment() {
            match value {
                Some(value) => context.setenv(variable, value),
                None => context.unsetenv(variable),
            }
        }
    }
    match launch(program, args, paths, context.as_ref()) {
        // The converter's own window is the answer.
        Ok(()) => None,
        Err(error) => {
            log::warn!("could not launch {program}: {error}");
            Some(i18n("Could not launch the converter"))
        }
    }
}

/// Start `program` once with `args` and every path, through GIO, which
/// reaps it.
fn launch(
    program: &str,
    args: &[OsString],
    paths: &[String],
    context: Option<&gdk::AppLaunchContext>,
) -> Result<(), glib::Error> {
    // GLib splits the command line like a shell without running one, then
    // expands `%` field codes; the paths go in as files through `%F`.
    let mut commandline = glib::shell_quote(program);
    for arg in args {
        commandline.push(" ");
        commandline.push(glib::shell_quote(escape_field_codes(arg)));
    }
    commandline.push(" %F");
    // The activation token is asked for here rather than by GLib's startup
    // notification: with it, launching an AppInfo made from a command line
    // reads a key file that AppInfo lacks (GLib 2.90).
    if let Some(context) = context
        && let Some(token) = context.startup_notify_id(None::<&gio::AppInfo>, &[])
    {
        context.setenv("XDG_ACTIVATION_TOKEN", &token);
        context.setenv("DESKTOP_STARTUP_ID", &token);
    }
    let app =
        gio::AppInfo::create_from_commandline(commandline, None, gio::AppInfoCreateFlags::NONE)?;
    let files: Vec<gio::File> = paths.iter().map(gio::File::for_commandline_arg).collect();
    app.launch(&files, context)
}

/// `arg` with each `%` doubled, so GLib reads none as a field code.
fn escape_field_codes(arg: &OsStr) -> OsString {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let mut escaped = Vec::with_capacity(arg.len());
    for &byte in arg.as_bytes() {
        escaped.push(byte);
        if byte == b'%' {
            escaped.push(b'%');
        }
    }
    OsString::from_vec(escaped)
}

fn converter_args(cuts: &[(f64, f64)]) -> Vec<OsString> {
    let mut args = Vec::with_capacity(2);
    if !cuts.is_empty() {
        let ranges: Vec<String> = cuts
            .iter()
            // Exact shortest form: rounding could push an end-of-file cut
            // past the duration the converter measures.
            .map(|(start, end)| format!("{start}-{end}"))
            .collect();
        args.push(format!("--segments={}", ranges.join(",")).into());
    }
    // A file name starting with `-` must not read as an option.
    args.push("--".into());
    args
}

#[cfg(test)]
mod tests {
    use super::{
        JobAdjust, JobCrop, JobEffect, JobPicture, JobRange, JobSource, VideoJob, converter_args,
        launch, open_joined_in,
    };
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    #[test]
    fn cuts_precede_the_end_of_options_marker() {
        assert_eq!(
            converter_args(&[(1.5, 3.0), (10.0, 12.345_678_9)]),
            ["--segments=1.5-3,10-12.3456789", "--"]
        );
        assert_eq!(converter_args(&[]), ["--"]);
    }

    /// Arguments and paths reach one converter process separate and unparsed.
    #[test]
    fn launch_keeps_paths_verbatim() {
        let temp = tempfile::tempdir().unwrap();
        let record = temp.path().join("argv");
        let program = temp.path().join("converter");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{0}.part'\nmv '{0}.part' '{0}'\n",
                record.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let paths = [
            "/v/a b'c$HOME%f.mkv".to_string(),
            "/v/-dash.mkv".to_string(),
            "file:///v/u%20ri.mkv".to_string(),
        ];
        let mut args = converter_args(&[(1.5, 3.0)]);
        args.push("50%f%%".into());
        launch(program.to_str().unwrap(), &args, &paths, None).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !record.exists() {
            assert!(Instant::now() < deadline, "converter did not start");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            "--segments=1.5-3\n--\n50%f%%\n/v/a b'c$HOME%f.mkv\n/v/-dash.mkv\n/v/u ri.mkv\n"
        );
    }

    /// Runs `script` as the converter asked to join two cuts, and returns each
    /// command line it got and what the person was told.
    fn joined_in(script: &str) -> (String, Vec<String>) {
        let temp = tempfile::tempdir().unwrap();
        let record = temp.path().join("argv");
        let program = temp.path().join("converter");
        let text = format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\n{script}\n",
            record.display()
        );
        std::fs::write(&program, text).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let told = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let heard = told.clone();
        open_joined_in(
            program.to_str().unwrap().to_owned(),
            "/v/-a.mkv",
            &[(1.0, 2.0), (3.0, 4.0)],
            move |message| heard.borrow_mut().push(message),
        );
        let end = Instant::now() + Duration::from_secs(2);
        while Instant::now() < end {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(5));
        }
        let told = told.borrow().clone();
        (std::fs::read_to_string(&record).unwrap(), told)
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn converter_without_join_opens_with_the_cuts() {
        gtk::init().unwrap();
        let joined = "--join --segments=1-2,3-4 -- /v/-a.mkv\n";
        assert_eq!(joined_in("exit 0"), (joined.to_owned(), vec![]));

        let (lines, told) = joined_in("[ \"$1\" != --join ]");
        assert_eq!(lines, format!("{joined}--segments=1-2,3-4 -- /v/-a.mkv\n"));
        assert_eq!(told.len(), 1);
        assert!(told[0].contains("join the segments"), "{}", told[0]);
    }

    /// Guards: persisted format: the job reads as Big Video Converter's
    /// docs/player-job.md spells it, unchanged fields left out.
    #[test]
    fn job_reads_as_the_converter_expects() {
        let mut job = VideoJob::new(
            JobSource {
                path: "/v/festa.mkv".into(),
                size: 1024,
                duration: 312.4,
            },
            vec![JobRange {
                start: 5.0,
                end: 20.5,
            }],
        );
        job.adjust = JobAdjust {
            picture: Some(JobPicture {
                brightness: 10,
                contrast: -5,
                saturation: 35,
                gamma: 0,
                hue: 0,
            }),
            crop: Some(JobCrop {
                x: 0,
                y: 140,
                width: 1920,
                height: 800,
            }),
            rotation: Some(90),
            flip_v: true,
            effects: vec![
                JobEffect {
                    id: "blur",
                    level: Some(5.0),
                },
                JobEffect {
                    id: "monochrome",
                    level: None,
                },
            ],
            stabilize: true,
            ..JobAdjust::default()
        };
        let expected = serde_json::json!({
            "version": 1,
            "source": {"path": "/v/festa.mkv", "size": 1024, "duration": 312.4},
            "ranges": [{"start": 5.0, "end": 20.5}],
            "ranges_mode": "keep",
            "adjust": {
                "picture": {"brightness": 10, "contrast": -5, "saturation": 35, "gamma": 0, "hue": 0},
                "crop": {"x": 0, "y": 140, "width": 1920, "height": 800},
                "rotation": 90,
                "flip_v": true,
                "effects": [{"id": "blur", "level": 5.0}, {"id": "monochrome"}],
                "stabilize": true
            }
        });
        assert_eq!(serde_json::to_value(&job).unwrap(), expected);
    }
}
