//! The converter in the program it shares with the audio player: the command it
//! answers to, and its one window.

use std::cell::RefCell;
use std::ffi::{CStr, OsStr};
use std::path::{Path, PathBuf};

use adw::prelude::*;
use big_media_convert::{Cut, parse_segments};
use big_media_runtime::app::{AboutDialogConfig, name_window};
use gtk::{gio, glib};
use relm4::{Component, ComponentController};

use crate::window::{Input, Window};

/// The command that opens the converter: a second name of the player's program.
const COMMAND: &str = "big-audio-converter-gui";
/// Names the desktop entry.
const APP_ID: &CStr = c"br.com.biglinux.audio.converter";
/// Shows the window: what a click on a notification does.
pub(crate) const SHOW_ACTION: &str = "show-audio-converter";
/// The command line was not understood.
const USAGE_ERROR: u8 = 2;

pub(crate) const ABOUT: AboutDialogConfig = AboutDialogConfig {
    app_name: "Big Audio Converter",
    app_icon: "big-audio-converter",
    comments: "",
    credits: None,
};

thread_local! {
    /// The open window and what it is told through.
    static OPEN: RefCell<Option<(glib::WeakRef<adw::ApplicationWindow>, relm4::Sender<Input>)>> =
        const { RefCell::new(None) };
}

/// Whether `program`, the first word of a command line, asks for the converter.
#[must_use]
pub fn is_named(program: &OsStr) -> bool {
    Path::new(program).file_name() == Some(OsStr::new(COMMAND))
}

/// Add the options of the converter's command to `app`.
pub fn add_options(app: &impl IsA<gio::Application>) {
    app.add_main_option(
        "segments",
        glib::Char::from(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::String,
        "Cuts to keep, in seconds: START-END[,START-END...]",
        Some("RANGES"),
    );
    app.add_main_option(
        "join",
        glib::Char::from(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        "Join the cuts given with --segments into one file",
        None,
    );
}

/// Open what `line`, a command line of the converter, names; the exit status of
/// the process that sent it.
#[must_use]
pub fn answer(app: &gtk::Application, line: &gio::ApplicationCommandLine) -> glib::ExitCode {
    match marked_parts(line) {
        Ok(marked) => {
            // Relative names are of the caller's folder, not this process's.
            let files: Vec<_> = line
                .arguments()
                .iter()
                .skip(1)
                .map(|argument| line.create_file_for_arg(argument))
                .collect();
            show(app, &files, marked);
            glib::ExitCode::SUCCESS
        }
        Err(problem) => {
            line.printerr_literal(&format!("{COMMAND}: {problem}\n"));
            glib::ExitCode::from(USAGE_ERROR)
        }
    }
}

/// Add `files` to the converter of the running program, each with the parts
/// from `cuts`, start and end in seconds, when there are any.
pub fn open(app: &gtk::Application, files: &[gio::File], cuts: &[(f64, f64)]) {
    let cuts: Vec<_> = cuts
        .iter()
        .map(|&(start, stop)| Cut { start, stop })
        .collect();
    show(app, files, (!cuts.is_empty()).then_some((cuts, false)));
}

/// Whether the converter's window is open, on screen or converting without it.
#[must_use]
pub fn is_open() -> bool {
    open_window().is_some()
}

/// The parts `--segments` marks, and whether `--join` makes one file of them.
fn marked_parts(line: &gio::ApplicationCommandLine) -> Result<Option<(Vec<Cut>, bool)>, String> {
    let options = line.options_dict();
    let join = options.contains("join");
    match options.lookup::<String>("segments") {
        Ok(Some(ranges)) => Ok(Some((parse_segments(&ranges)?, join))),
        Ok(None) if join => Err("--join needs --segments".to_owned()),
        Ok(None) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn open_window() -> Option<(adw::ApplicationWindow, relm4::Sender<Input>)> {
    OPEN.with_borrow(|open| {
        let (window, input) = open.as_ref()?;
        let window = window.upgrade()?;
        window
            .application()
            .is_some()
            .then(|| (window, input.clone()))
    })
}

/// Bring the window forward, made when there is none, and hand it `files`.
fn show(app: &gtk::Application, files: &[gio::File], marked: Option<(Vec<Cut>, bool)>) {
    let (window, input) = open_window().unwrap_or_else(|| build_window(app));
    window.present();
    if files.is_empty() {
        return;
    }
    let (paths, remote): (Vec<_>, Vec<_>) =
        files.iter().map(FileExt::path).partition(Option::is_some);
    let paths: Vec<PathBuf> = paths.into_iter().flatten().collect();
    // A window that is closing takes nothing more.
    let _ = input.send(Input::Open {
        paths,
        marked,
        has_remote: !remote.is_empty(),
    });
}

fn build_window(app: &gtk::Application) -> (adw::ApplicationWindow, relm4::Sender<Input>) {
    big_gtk_kit::css::install(
        include_str!("style.css"),
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    if app.lookup_action(SHOW_ACTION).is_none() {
        let action = gio::ActionEntry::builder(SHOW_ACTION)
            .activate(|app: &gtk::Application, _, _| show(app, &[], None))
            .build();
        app.add_action_entries([action]);
    }
    let content = Window::builder().launch(()).detach();
    let window = content.widget().clone();
    let input = content.sender().clone();
    // The player's style sheet leaves out the windows of this class.
    window.add_css_class("big-audio-converter");
    window.set_application(Some(app));
    name_window(&window, APP_ID);
    window.add_controller(shortcuts());
    // The player can keep the program running after this window is gone.
    let content = RefCell::new(Some(content));
    window.connect_unrealize(move |_| {
        let content = content.take();
        glib::idle_add_local_once(move || drop(content));
    });
    OPEN.set(Some((window.downgrade(), input.clone())));
    (window, input)
}

/// The keys of the window alone: those set on the application are the
/// player's. Added after the application's, it answers first where both have a
/// key.
fn shortcuts() -> gtk::ShortcutController {
    let shortcuts = gtk::ShortcutController::new();
    shortcuts.set_propagation_phase(gtk::PropagationPhase::Capture);
    for (action, key) in [
        ("win.quit", "<Control>q"),
        ("win.add-files", "<Control>o"),
        ("win.convert", "<Control>Return"),
        ("win.play-pause", "<Control>space"),
        ("win.edit-segments", "<Control>e"),
    ] {
        shortcuts.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string(key),
            Some(gtk::NamedAction::new(action)),
        ));
    }
    shortcuts
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use big_gtk_kit::widget_tree::descendants;

    use super::*;

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn closed_window_leaves_nothing() {
        gtk::init().expect("GTK");
        adw::init().expect("libadwaita");
        let app = adw::Application::builder()
            .application_id("br.com.biglinux.AudioConverterTest")
            .build();
        app.register(gio::Cancellable::NONE).expect("a session bus");
        let other = gtk::Window::builder().application(&app).build();

        open(app.upcast_ref(), &[], &[]);
        let window = open_window().expect("an open window").0;
        open(app.upcast_ref(), &[], &[]);
        assert_eq!(app.windows().len(), 2, "one converter beside the other");
        let widgets: Vec<_> = std::iter::once(window.clone().upcast())
            .chain(descendants(&window))
            .map(|widget: gtk::Widget| (widget.type_(), widget.downgrade()))
            .collect();

        window.close();
        drop(window);
        let kept = || -> Vec<_> {
            let mut kept = widgets.clone();
            kept.retain(|(_, widget)| widget.upgrade().is_some());
            kept.into_iter().map(|(kind, _)| kind).collect()
        };
        let end = Instant::now() + Duration::from_secs(5);
        while !kept().is_empty() && Instant::now() < end {
            glib::MainContext::default().iteration(false);
        }
        assert!(kept().is_empty(), "still here: {:?}", kept());
        assert!(!is_open());
        assert_eq!(app.windows(), [other]);
    }
}
