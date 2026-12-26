//! `BigAudioPlayerApplication`: AdwApplication entry point for single-instance
//! activation, file-open, app-level actions (quit/about), accel registration.

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib};

use crate::audio::ui::audio_shell::AudioShellInput;
use crate::config;
use crate::i18n::{gettext_noop, i18n};
use big_player_ui::playback_bar::AudioPlaybackBarOutput;

const AUDIO_ABOUT_COMMENTS: &str = gettext_noop(
    "Lyrics: LRCLIB · lyrics.ovh\n\
     Metadata: MusicBrainz\n\
     Radio: Radio Browser\n\
     Art: Cover Art Archive",
);
const AUDIO_ABOUT_CREDIT_SECTION_HEADING: &str = gettext_noop("Data Sources");
const AUDIO_ABOUT_CREDIT_LINES: &[&str] = &[
    "LRCLIB https://lrclib.net",
    "lyrics.ovh https://lyrics.ovh",
    "MusicBrainz https://musicbrainz.org",
    "Cover Art Archive https://coverartarchive.org",
    "Radio Browser https://www.radio-browser.info",
];

pub(crate) fn open_paths_message(paths: Vec<String>) -> Option<AudioShellInput> {
    if paths.is_empty() {
        None
    } else {
        Some(AudioShellInput::OpenPaths(paths))
    }
}

/// Show the player with `files`, or as it is without any.
fn open_in_player(app: &gtk::Application, files: &[gio::File]) {
    big_media_runtime::app::present_for_open(app);
    if let Some(message) = open_files_message(files) {
        crate::audio::ui::audio_shell::send_to_shell(message);
    }
}

fn open_files_message(files: &[gio::File]) -> Option<AudioShellInput> {
    let paths: Vec<String> = files
        .iter()
        .filter_map(|file| {
            file.path()
                .map(|path| big_media_engines::url::path_text(&path).into_owned())
        })
        .collect();
    open_paths_message(paths)
}

/// Playback controls offered on the dock icon's menu: each `.desktop` action
/// runs `big-audio-player --<option>`, which hands the matching application
/// action to the running player and exits. `(option, action, help)`.
const DOCK_CONTROLS: &[(&str, &str, &str)] = &[
    (
        "play-pause",
        "play-pause",
        gettext_noop("Play or pause the running player"),
    ),
    (
        "next",
        "next-track",
        gettext_noop("Skip to the next track in the running player"),
    ),
    (
        "previous",
        "prev-track",
        gettext_noop("Go back to the previous track in the running player"),
    ),
];

/// The shell message behind one dock control action.
fn dock_control_message(action: &str) -> Option<AudioShellInput> {
    let command = match action {
        "play-pause" => AudioPlaybackBarOutput::TogglePlay,
        "next-track" => AudioPlaybackBarOutput::Next,
        "prev-track" => AudioPlaybackBarOutput::Previous,
        _ => return None,
    };
    Some(AudioShellInput::Playback(command))
}

fn audio_about_dialog_config() -> big_media_runtime::app::AboutDialogConfig {
    big_media_runtime::app::AboutDialogConfig {
        app_name: config::audio::APP_NAME,
        app_icon: config::audio::ICON_NAME,
        comments: AUDIO_ABOUT_COMMENTS,
        credits: Some((AUDIO_ABOUT_CREDIT_SECTION_HEADING, AUDIO_ABOUT_CREDIT_LINES)),
    }
}

fn audio_accel_action_name(action: &str) -> String {
    if action.contains('.') {
        action.to_string()
    } else {
        format!("win.{action}")
    }
}

fn resolved_audio_application_accels(custom_shortcuts: &str) -> Vec<(String, String)> {
    use crate::audio::keybindings::{SHORTCUTS, resolve_accels};

    resolve_accels(SHORTCUTS, custom_shortcuts)
        .into_iter()
        .filter(|(definition, _)| !definition.single_key)
        .map(|(definition, accel)| (audio_accel_action_name(definition.action), accel))
        .collect()
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Application {
        /// What a reset that closed the player forgets once it reopens.
        pub(super) reset_choice: std::cell::RefCell<Option<crate::audio::reset::ResetChoice>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Application {
        const NAME: &'static str = "BigAudioPlayerApplication";
        type Type = super::Application;
        type ParentType = adw::Application;
    }

    impl ObjectImpl for Application {}

    impl ApplicationImpl for Application {
        // No `activate` override: the default emits the `activate` signal that
        // relm4's `RelmApp::run` connects to (it creates the AudioShell window
        // at startup and shows it on activate). Overriding without chaining
        // would suppress that signal and the window would never appear.

        fn open(&self, files: &[gio::File], _hint: &str) {
            open_in_player(self.obj().upcast_ref(), files);
        }

        /// Runs in the first process for every later one too: the name in the
        /// command line, not this process's own, says which window it asks for.
        fn command_line(&self, line: &gio::ApplicationCommandLine) -> glib::ExitCode {
            let app = self.obj();
            let arguments = line.arguments();
            if arguments
                .first()
                .is_some_and(|program| big_audio_converter::is_named(program))
            {
                return big_audio_converter::answer(app.upcast_ref(), line);
            }
            let files: Vec<_> = arguments
                .iter()
                .skip(1)
                .map(|argument| line.create_file_for_arg(argument))
                .collect();
            open_in_player(app.upcast_ref(), &files);
            glib::ExitCode::SUCCESS
        }

        /// `--play-pause`, `--next` and `--previous` from the dock menu: with
        /// a player already open, hand it the action over D-Bus and exit
        /// without a window of our own; otherwise start the player as usual.
        fn handle_local_options(
            &self,
            options: &glib::VariantDict,
        ) -> std::ops::ControlFlow<glib::ExitCode> {
            let Some(action) = DOCK_CONTROLS
                .iter()
                .find(|(option, _, _)| options.contains(option))
                .map(|(_, action, _)| *action)
            else {
                return self.parent_handle_local_options(options);
            };
            let app = self.obj();
            if app.register(gio::Cancellable::NONE).is_ok() && app.is_remote() {
                app.activate_action(action, None);
                // The call is queued on the bus: send it before exiting.
                if let Some(connection) = app.dbus_connection() {
                    let _ = connection.flush_sync(gio::Cancellable::NONE);
                }
                return std::ops::ControlFlow::Break(glib::ExitCode::SUCCESS);
            }
            std::ops::ControlFlow::Continue(())
        }

        fn startup(&self) {
            self.parent_startup();
            big_media_runtime::app::player_startup();

            let app = self.obj();
            Self::setup_actions(&app);
            super::install_audio_accels(app.upcast_ref());
        }
    }

    impl GtkApplicationImpl for Application {}
    impl AdwApplicationImpl for Application {}

    impl Application {
        fn setup_actions(app: &super::Application) {
            big_media_runtime::app::install_app_actions(app, audio_about_dialog_config());
            for (_, action, _) in DOCK_CONTROLS {
                let control = gio::SimpleAction::new(action, None);
                control.connect_activate(glib::clone!(
                    #[weak]
                    app,
                    move |action, _| {
                        // Only the converter may be open.
                        if big_media_runtime::app::open_player_window().is_none() {
                            app.activate();
                        } else if let Some(message) = dock_control_message(&action.name()) {
                            crate::audio::ui::audio_shell::send_to_shell(message);
                        }
                    }
                ));
                app.add_action(&control);
            }
            let reset = gio::SimpleAction::new(
                crate::audio::reset::RESET_ACTION,
                Some(glib::VariantTy::STRING),
            );
            reset.connect_activate(glib::clone!(
                #[weak]
                app,
                move |_, parameter| {
                    let choice = parameter
                        .and_then(glib::Variant::str)
                        .and_then(crate::audio::reset::ResetChoice::from_parameter);
                    let Some(choice) = choice else {
                        log::error!("reset: the action names nothing to forget");
                        return;
                    };
                    // The restart replaces this process: queued saves finish
                    // first, and a quit the person cancels resets nothing.
                    big_media_runtime::settings::saving::after_writes(move || {
                        app.imp().reset_choice.replace(Some(choice));
                        app.quit();
                    });
                }
            ));
            app.add_action(&reset);
        }
    }
}

glib::wrapper! {
    pub struct Application(ObjectSubclass<imp::Application>)
        @extends gio::Application, gtk::Application, adw::Application,
        @implements gio::ActionGroup, gio::ActionMap;
}

impl Application {
    #[expect(
        clippy::new_without_default,
        reason = "building the application registers it with the session"
    )]
    pub fn new() -> Self {
        let app: Self = glib::Object::builder()
            .property("application-id", config::audio::APP_ID)
            .property(
                "flags",
                gio::ApplicationFlags::HANDLES_OPEN | gio::ApplicationFlags::HANDLES_COMMAND_LINE,
            )
            .build();
        if std::env::args_os()
            .next()
            .is_some_and(|program| big_audio_converter::is_named(&program))
        {
            big_audio_converter::add_options(&app);
            return app;
        }
        for (option, _, description) in DOCK_CONTROLS {
            app.add_main_option(
                option,
                glib::Char::from(0),
                glib::OptionFlags::NONE,
                glib::OptionArg::None,
                &i18n(description),
                None,
            );
        }
        app
    }

    pub fn run(&self) -> glib::ExitCode {
        ApplicationExtManual::run(self)
    }

    /// What the reset that ended [`Self::run`] forgets, if one did.
    pub(crate) fn take_reset_choice(&self) -> Option<crate::audio::reset::ResetChoice> {
        self.imp().reset_choice.take()
    }
}

/// Install the audio player's configured GTK accelerators on the supplied app,
/// which menu labels follow; again after each rebind.
///
/// Standalone startup calls this through [`Application`]; `big-host` modules
/// call it during embed boot because they reuse the host `gtk::Application`.
pub(crate) fn install_audio_accels(app: &gtk::Application) {
    use crate::settings::{Settings, keys};

    let custom_str = Settings::for_audio().get_string(keys::CUSTOM_KEYBINDINGS);

    // Multi-key defs go through GTK accels; single-key defs are dispatched by
    // `EventControllerKey` in the window so text widgets keep normal typing.
    for (action, accel) in resolved_audio_application_accels(&custom_str) {
        app.set_accels_for_action(&action, &[&accel]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn about_icon_matches_installed_icon() {
        let icon = crate::config::audio::ICON_NAME;
        let desktop =
            include_str!("../../resources/applications/br.com.biglinux.AudioPlayer.desktop");
        assert!(desktop.lines().any(|line| line == format!("Icon={icon}")));
        let svg = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("resources/icons/hicolor/scalable/apps/{icon}.svg"));
        assert!(svg.is_file(), "{} is missing", svg.display());
    }

    #[test]
    fn dock_actions_run_known_options() {
        let desktop =
            include_str!("../../resources/applications/br.com.biglinux.AudioPlayer.desktop");
        let execs: Vec<&str> = desktop
            .lines()
            .filter_map(|line| line.strip_prefix("Exec=big-audio-player --"))
            .collect();
        assert_eq!(execs.len(), DOCK_CONTROLS.len());
        for option in execs {
            let (_, action, _) = DOCK_CONTROLS
                .iter()
                .find(|(known, _, _)| *known == option)
                .unwrap_or_else(|| panic!("--{option} is not an option of the player"));
            assert!(
                dock_control_message(action).is_some(),
                "{action} does nothing"
            );
        }
    }

    #[test]
    fn open_paths_message_ignores_empty_inputs() {
        assert!(open_paths_message(Vec::new()).is_none());
    }

    #[test]
    fn open_paths_keeps_local_order() {
        match open_paths_message(vec![
            "/tmp/first.ogg".to_string(),
            "/tmp/second.flac".to_string(),
        ]) {
            Some(AudioShellInput::OpenPaths(paths)) => {
                assert_eq!(paths, ["/tmp/first.ogg", "/tmp/second.flac"]);
            }
            other => panic!("expected OpenPaths shell message, got {other:?}"),
        }
    }

    #[test]
    #[cfg(not(miri))]
    fn open_files_skips_empty_and_remote() {
        assert!(open_files_message(&[]).is_none());
        let remote_file = gio::File::for_uri("https://example.invalid/audio.ogg");
        assert!(open_files_message(&[remote_file]).is_none());
    }

    #[test]
    #[cfg(not(miri))]
    fn open_files_keeps_local_order() {
        let first_file = gio::File::for_path("/tmp/first.ogg");
        let second_file = gio::File::for_path("/tmp/second.flac");

        match open_files_message(&[first_file, second_file]) {
            Some(AudioShellInput::OpenPaths(paths)) => {
                assert_eq!(paths, ["/tmp/first.ogg", "/tmp/second.flac"]);
            }
            other => panic!("expected OpenPaths shell message, got {other:?}"),
        }
    }

    #[test]
    fn about_dialog_names_app_and_credits() {
        let config = audio_about_dialog_config();

        assert_eq!(config.app_name, crate::config::audio::APP_NAME);
        assert_eq!(config.app_icon, crate::config::audio::ICON_NAME);
        assert!(config.comments.contains("MusicBrainz"));
        assert_eq!(AUDIO_ABOUT_CREDIT_SECTION_HEADING, "Data Sources");
        assert!(
            AUDIO_ABOUT_CREDIT_LINES
                .iter()
                .any(|source| source.contains("Radio Browser"))
        );
    }

    #[test]
    fn app_accels_skip_single_keys() {
        let actions: std::collections::HashSet<String> = resolved_audio_application_accels("")
            .into_iter()
            .map(|(action, _)| action)
            .collect();

        assert!(actions.contains("app.quit"));
        assert!(actions.contains("win.next-track"));
        assert!(actions.contains("win.prev-track"));
        assert!(!actions.contains("win.play-pause"));
    }

    #[test]
    fn audio_accel_action_name_preserves_app_scope() {
        assert_eq!(audio_accel_action_name("app.quit"), "app.quit");
        assert_eq!(
            audio_accel_action_name("toggle-repeat"),
            "win.toggle-repeat"
        );
    }
}
