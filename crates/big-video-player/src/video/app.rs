//! Video player `adw::Application` subclass: single-instance activation, the
//! command line (whose program name chooses the player or the converter),
//! file-open (delivered to the Relm4 `VideoShell` via its thread-local
//! broker), startup (decoration-icon strip, color-scheme, actions, accels).
//! `--edit` after the converter's name opens its editor, which begins
//! a video with the files after it. `--new-window` (the desktop file's New Window
//! action) sets `NON_UNIQUE`, so the player opens its own window instead of
//! activating the running one.
//! `--maximized` maps the window this process builds maximized.

use adw::prelude::*;
use adw::subclass::prelude::*;
use big_media_data::config;
use big_media_data::i18n::i18n;
use gtk::{gio, glib};

use crate::video::ui::editor::EDITOR;

/// Show the player with `files`, or as it is without any.
fn open_in_player(app: &gtk::Application, files: &[gio::File]) {
    // A stream has no local path: keep its URL.
    let paths: Vec<String> = files
        .iter()
        .map(|file| {
            file.path().map_or_else(
                || file.uri().to_string(),
                |path| big_media_engines::url::path_text(&path).into_owned(),
            )
        })
        .collect();
    if !paths.is_empty() {
        crate::video::ui::video_shell::mark_opening_files();
    }
    // The shell is there to receive the files once its window shows.
    big_media_runtime::app::present_for_open(app);
    crate::open_paths(paths);
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Application;

    #[glib::object_subclass]
    impl ObjectSubclass for Application {
        const NAME: &'static str = "BigMediaPlayerApplication";
        type Type = super::Application;
        type ParentType = adw::Application;
    }

    impl ObjectImpl for Application {}

    impl ApplicationImpl for Application {
        // No `activate` override: `open_window_once` connects to the signal the
        // default emits.

        fn open(&self, files: &[gio::File], _hint: &str) {
            open_in_player(self.obj().upcast_ref(), files);
        }

        /// Runs in the first process for every later one too: the name in the
        /// command line, not this process's own, says which window it asks for.
        fn command_line(&self, line: &gio::ApplicationCommandLine) -> glib::ExitCode {
            let app = self.obj();
            let arguments = line.arguments();
            let is_converter = arguments
                .first()
                .is_some_and(|program| big_video_converter::is_named(program));
            if is_converter
                && arguments
                    .get(1)
                    .is_some_and(|argument| argument == "--edit")
            {
                let files = arguments
                    .iter()
                    .skip(2)
                    .filter_map(|argument| line.create_file_for_arg(argument).path())
                    .collect();
                big_video_converter::start(app.upcast_ref(), EDITOR, files);
                return glib::ExitCode::SUCCESS;
            }
            // Relative names are of the caller's folder, not this process's.
            let files: Vec<_> = arguments
                .iter()
                .skip(1)
                .map(|argument| line.create_file_for_arg(argument))
                .collect();
            if is_converter {
                big_video_converter::open(app.upcast_ref(), EDITOR, &files);
            } else {
                open_in_player(app.upcast_ref(), &files);
            }
            glib::ExitCode::SUCCESS
        }

        fn startup(&self) {
            self.parent_startup();
            big_media_runtime::app::player_startup();

            let app = self.obj();
            big_media_runtime::app::install_app_actions(
                &*app,
                big_media_runtime::app::AboutDialogConfig {
                    app_name: config::video::APP_NAME,
                    app_icon: config::video::ICON_NAME,
                    comments: "",
                    credits: None,
                },
            );
            app.set_accels_for_action("app.quit", &["<Ctrl>q"]);
        }
    }

    impl GtkApplicationImpl for Application {}
    impl AdwApplicationImpl for Application {}
}

glib::wrapper! {
    pub struct Application(ObjectSubclass<imp::Application>)
        @extends gio::Application, gtk::Application, adw::Application,
        @implements gio::ActionGroup, gio::ActionMap;
}

/// Whether `flag` is among `args`. GLib's parser reads these options too, but
/// only after the application flags are set; argv may hold non-UTF-8 paths.
pub(crate) fn launched_with(
    args: impl IntoIterator<Item = std::ffi::OsString>,
    flag: &str,
) -> bool {
    args.into_iter().any(|argument| argument == flag)
}

impl Application {
    #[expect(
        clippy::new_without_default,
        reason = "building the application registers it with the session"
    )]
    pub fn new() -> Self {
        let is_converter = std::env::args_os()
            .next()
            .is_some_and(|program| big_video_converter::is_named(&program));
        let mut flags =
            gio::ApplicationFlags::HANDLES_OPEN | gio::ApplicationFlags::HANDLES_COMMAND_LINE;
        if !is_converter && launched_with(std::env::args_os(), "--new-window") {
            flags |= gio::ApplicationFlags::NON_UNIQUE;
        }
        let app: Self = glib::Object::builder()
            .property("application-id", config::video::APP_ID)
            .property("flags", flags)
            .property("version", config::APP_VERSION)
            .build();
        if is_converter {
            return app;
        }
        // Read above, before the flags are set; registered so the option
        // parser accepts it instead of refusing to start.
        app.add_main_option(
            "new-window",
            glib::Char::from(0),
            glib::OptionFlags::NONE,
            glib::OptionArg::None,
            &i18n("Open a separate player window instead of using the running one"),
            None,
        );
        // Read from argv by `crate::run`; a launch forwarded to the running
        // player leaves its window as it is.
        app.add_main_option(
            "maximized",
            glib::Char::from(0),
            glib::OptionFlags::NONE,
            glib::OptionArg::None,
            &i18n("Open the player window maximized"),
            None,
        );
        app
    }

    pub fn run(&self) -> glib::ExitCode {
        ApplicationExtManual::run(self)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn flag_found_beside_non_utf8_paths() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        let args = || {
            [
                OsString::from("big-video-player"),
                OsString::from_vec(b"/media/v\xeddeo.mp4".to_vec()),
                OsString::from("--maximized"),
            ]
        };
        assert!(super::launched_with(args(), "--maximized"));
        assert!(!super::launched_with(args(), "--new-window"));
    }

    #[test]
    fn about_icon_matches_installed_icon() {
        let icon = big_media_data::config::video::ICON_NAME;
        let desktop =
            include_str!("../../resources/applications/br.com.biglinux.VideoPlayer.desktop");
        assert!(desktop.lines().any(|line| line == format!("Icon={icon}")));
        let svg = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("resources/icons/hicolor/scalable/apps/{icon}.svg"));
        assert!(svg.is_file(), "{} is missing", svg.display());
    }
}
