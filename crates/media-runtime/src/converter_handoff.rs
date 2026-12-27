//! Hand sound to Big Audio Converter, a program of its own beside the video
//! player, which converts none itself. The cuts travel as
//! `--segments=START-END,...` (seconds), which the converter reads into its
//! list before the person converts, with `--join` when they are to become one
//! file.

use std::ffi::{OsStr, OsString};
use std::time::{Duration, Instant};

use gdk::prelude::*;

use crate::i18n::i18n;

/// Audio converter GUI; it also takes video files and keeps only their audio.
pub const AUDIO_CONVERTER: &str = "big-audio-converter-gui";

/// True when `program` is on `PATH`.
pub fn is_installed(program: &str) -> bool {
    big_os_kit::subprocess::program_on_path(program)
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
    use super::{converter_args, launch, open_joined_in};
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
}
