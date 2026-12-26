//! The application: one window, which files and marked parts are handed to.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use big_media_convert::{Cut, parse_segments};
use big_media_runtime::app::{
    AboutDialogConfig, boot_player, init_logging, init_process_locale, install_app_actions,
    use_gl_renderer,
};
use gtk::{gio, glib};
use relm4::{Component, ComponentController, Controller};

use crate::window::{Input, Window};

/// Also names the program's icon.
const PROGRAM: &str = "big-audio-converter";
const APP_NAME: &str = "Big Audio Converter";
const APP_ID: &str = "br.com.biglinux.audio.converter";
/// The command line was not understood.
const USAGE_ERROR: u8 = 2;

/// The open window, if any.
type Open = Rc<RefCell<Option<Controller<Window>>>>;

/// Run the program and give its exit code.
#[must_use]
pub fn run() -> glib::ExitCode {
    init_logging("big_media_runtime=warn,big_audio_converter=info");
    use_gl_renderer(false);
    init_process_locale();
    boot_player(&[]);
    glib::set_prgname(Some(PROGRAM));
    glib::set_application_name(APP_NAME);
    let app = adw::Application::new(
        Some(APP_ID),
        gio::ApplicationFlags::HANDLES_OPEN | gio::ApplicationFlags::HANDLES_COMMAND_LINE,
    );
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
    app.connect_startup(|app| {
        big_gtk_kit::install();
        big_gtk_kit::css::install(
            include_str!("style.css"),
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        install_app_actions(
            app,
            AboutDialogConfig {
                app_name: APP_NAME,
                app_icon: PROGRAM,
                comments: "",
                credits: None,
            },
        );
        // Through the window, so a conversion asks before it stops.
        let quit = gio::ActionEntry::builder("quit")
            .activate(|app: &adw::Application, _, _| match app.active_window() {
                Some(window) => {
                    let _ = WidgetExt::activate_action(&window, "win.quit", None);
                }
                None => app.quit(),
            })
            .build();
        app.add_action_entries([quit]);
        for (action, key) in [
            ("app.quit", "<Control>q"),
            ("win.add-files", "<Control>o"),
            ("win.convert", "<Control>Return"),
            ("win.play-pause", "<Control>space"),
            ("win.edit-segments", "<Control>e"),
        ] {
            app.set_accels_for_action(action, &[key]);
        }
    });
    let open = Open::default();
    app.connect_activate({
        let open = Rc::clone(&open);
        move |app| present(app, &open)
    });
    app.connect_open({
        let open = Rc::clone(&open);
        move |app, files, _| {
            present(app, &open);
            hand_over(&open, files, None);
        }
    });
    app.connect_command_line(move |app, line| match marked_parts(line) {
        Ok(marked) => {
            present(app, &open);
            // Relative names are of the caller's folder, not this process's.
            let files: Vec<_> = line.arguments()[1..]
                .iter()
                .map(|argument| line.create_file_for_arg(argument))
                .collect();
            if !files.is_empty() {
                hand_over(&open, &files, marked);
            }
            glib::ExitCode::SUCCESS
        }
        Err(problem) => {
            line.printerr_literal(&format!("{PROGRAM}: {problem}\n"));
            glib::ExitCode::from(USAGE_ERROR)
        }
    });
    app.run()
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

/// Show the window, made on the first call and again after it closed for good:
/// one that converts is only hidden.
fn present(app: &adw::Application, open: &Open) {
    if let Some(window) = open.borrow().as_ref().map(|window| window.widget().clone())
        && window.application().is_some()
    {
        window.present();
        return;
    }
    let window = Window::builder().launch(()).detach();
    window.widget().set_application(Some(app));
    window.widget().present();
    open.replace(Some(window));
}

fn hand_over(open: &Open, files: &[gio::File], marked: Option<(Vec<Cut>, bool)>) {
    let (paths, remote): (Vec<_>, Vec<_>) =
        files.iter().map(FileExt::path).partition(Option::is_some);
    let paths: Vec<PathBuf> = paths.into_iter().flatten().collect();
    if let Some(window) = open.borrow().as_ref() {
        // A window that is closing takes nothing more.
        let _ = window.sender().send(Input::Open {
            paths,
            marked,
            has_remote: !remote.is_empty(),
        });
    }
}
