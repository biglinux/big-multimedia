//! `big-video-player` library crate.
//!
//! The video player UI built on the shared `big-media-runtime` modules, in one
//! program with the video converter: the name it is started with chooses the
//! window it opens. The thin binary (`src/main.rs`) calls [`run`]; multicall hosts (big-host,
//! big-modules) embed the player through [`open_in_application`] and
//! [`open_paths`].
//!
//! - `resources`: the player shell's GTK resource bundle.
//! - [`video`]: the player shell, its dialogs and panels.

// Linked for the C allocation functions it defines; nothing calls it by name.
use big_media_allocator as _;

/// The application's name on D-Bus and Wayland, which a host program shows its
/// window with.
pub use big_media_data::config::video::APP_ID;

mod resources;
pub mod video;

static EMBED_BOOT: std::sync::Once = std::sync::Once::new();

/// Wrap the player content (the shell's window-agnostic `gtk::Box` Root)
/// in an application window with the standard geometry.
// kept: the audio player's differs in title, geometry and class, and hides on
// close while its tray icon is on where this one has a minimum size.
fn build_player_window(
    app: &impl gtk::prelude::IsA<gtk::Application>,
    content: &gtk::Box,
) -> adw::ApplicationWindow {
    use gtk::prelude::*;
    // Nothing here paints the window: the frosted glass shows through the
    // area behind the video, the theme's window background.
    let window = big_media_runtime::app::player_window(
        app,
        content,
        &big_media_data::i18n::i18n("Big Video Player"),
        (1100, 680),
        "big-video-player",
    );
    window.set_size_request(640, 400);
    window
}

/// App-specific boot done exactly once for the embed/pane paths.
fn embed_boot() {
    EMBED_BOOT.call_once(|| {
        big_media_runtime::app::boot_player(&[resources::VIDEO_PLAYER_SHELL]);
    });
}

/// Owner handle for an embedded video player: the window hosting the content +
/// the shell controller (the keepalive). Dropping the controller tears the
/// component tree down.
pub struct VideoEmbed {
    /// The window mounting the player content (for the host's module handle).
    pub window: gtk::Window,
    /// The shell controller: drives the component; dropping it tears it down.
    pub controller: relm4::Controller<video::ui::video_shell::VideoShell>,
}

/// Open the video-player shell as a window of the host's running
/// application (multicall hosts: big-host). Performs the app-specific boot
/// exactly once (the shared media gettext domain, GResource bundles) and
/// launches a detached [`video::ui::video_shell::VideoShell`]. The host keeps
/// the returned controller alive for as long as the module is open; dropping it
/// shuts the component tree down. The caller owns process-wide concerns ([`run`]
/// steps this skips), set before its threads start: logging, allocator tuning,
/// the GSK renderer, [`big_media_runtime::app::init_process_locale`], without which
/// mpv does not start, and the `gtk::Application` itself.
pub fn open_in_application() -> VideoEmbed {
    use gtk::prelude::*;
    use relm4::{Component, ComponentController};

    embed_boot();
    let controller = video::ui::video_shell::VideoShell::builder()
        .launch(())
        .detach();
    // The host's application is the registered default (it boots via RelmApp).
    let window = build_player_window(&relm4::main_application(), controller.widget());
    window.present();
    VideoEmbed {
        window: window.upcast(),
        controller,
    }
}

/// Deliver file paths to the running shell through the thread-local broker
/// `Application::open` uses in standalone mode. No-op when `paths` is empty.
/// Multicall hosts call this right after [`open_in_application`] (or on
/// re-invocation with files while the module is already open).
pub fn open_paths(paths: Vec<String>) {
    if paths.is_empty() {
        return;
    }
    video::ui::video_shell::send_to_shell(video::ui::video_shell::VideoShellInput::OpenFiles(
        paths,
    ));
}

/// Initialize logging, gettext, locale, GSK renderer, and GResources,
/// then run the GTK application. Returns the process exit code.
#[must_use]
pub fn run() -> gtk::glib::ExitCode {
    big_media_runtime::app::init_logging(
        "big_media_runtime=info,big_media_data=warn,big_video_player=info,big_video_converter=info,lofty=error,glycin=error",
    );
    // mpv renders through GL where a card draws, so the GSK renderer has to be
    // the OpenGL one there. Override it, since the session often exports
    // GSK_RENDERER=cairo, which would copy every frame to memory. "opengl" is the name
    // GTK 4.18+ accepts without a warning: it ignores "ngl" and falls back to
    // its own default, which may be Vulkan.
    big_media_runtime::app::choose_renderer(true);
    big_media_runtime::app::prepare_hardware_decoding();
    big_media_runtime::app::init_process_locale();
    big_media_runtime::app::boot_player(&[resources::VIDEO_PLAYER_SHELL]);

    // The `VideoShell` Root is mountable content (a `gtk::Box`), not a
    // window, so we boot manually instead of `RelmApp::run` (which
    // requires a window Root): on activate, launch the shell and wrap its content
    // in the app window. The app subclass still owns the app-level actions,
    // accels, and the file-open broker.
    use gtk::prelude::*;
    use relm4::{Component, ComponentController};

    let app = video::app::Application::new();
    let maximized = video::app::launched_with(std::env::args_os(), "--maximized");
    big_media_runtime::app::open_window_once(&app, move |app| {
        let controller = video::ui::video_shell::VideoShell::builder()
            .launch(())
            .detach();
        let window = build_player_window(app, controller.widget());
        big_relm4_components::renderer::log_active_renderer_once(&window);
        if maximized {
            window.maximize();
        }
        (window, controller)
    });
    app.run()
}

#[cfg(test)]
mod lifetime_tests {
    use adw::prelude::*;
    use relm4::ComponentController;
    use std::{
        cell::Cell,
        rc::Rc,
        time::{Duration, Instant},
    };

    /// A host's application, registered as `id`.
    fn host(id: &str) -> relm4::RelmApp<()> {
        // A host sets the process locale before its threads start; the test
        // keeps the C locale mpv needs instead of taking the session's.
        gtk::disable_setlocale();
        gtk::init().unwrap();
        adw::init().unwrap();
        let app = adw::Application::builder().application_id(id).build();
        app.register(gtk::gio::Cancellable::NONE).unwrap();
        relm4::RelmApp::from_app(app)
    }

    /// The player in a host's application, its engine started. The caller runs
    /// in an isolated home.
    fn open_player(id: &str) -> (relm4::RelmApp<()>, super::VideoEmbed) {
        let relm = host(id);
        big_media_data::settings::Settings::for_video()
            .put_string(big_media_data::settings::keys::AUDIO_OUTPUT, "null");
        let player = super::open_in_application();
        iterate_until(|| player.controller.model().mpv_handle().borrow().is_some());
        (relm, player)
    }

    /// Run the main loop until `done`; false after ten seconds.
    fn iterate_until(done: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            if Instant::now() > deadline {
                return false;
            }
            while gtk::glib::MainContext::default().iteration(false) {}
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    }

    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn embedded_video_finalizes_after_close() {
        let _relm = host("br.com.biglinux.VideoLifetimeTest");
        let context = gtk::glib::MainContext::default();
        let finalized = Rc::new(Cell::new(0));
        struct Finalized(Rc<Cell<usize>>);
        impl Drop for Finalized {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }
        for cycle in 1..=25 {
            let player = super::open_in_application();
            for widget in [
                player.window.upcast_ref::<gtk::Widget>(),
                player.controller.widget().upcast_ref(),
            ] {
                // SAFETY: this test owns the key and never reads its value.
                unsafe {
                    widget.set_qdata(
                        gtk::glib::Quark::from_str("video-finalized"),
                        Finalized(finalized.clone()),
                    );
                }
            }
            while context.pending() {
                context.iteration(false);
            }
            player.window.destroy();
            drop(player);
            for _ in 0..100 {
                while context.pending() {
                    context.iteration(false);
                }
                if finalized.get() == cycle * 2 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert_eq!(
                finalized.get(),
                cycle * 2,
                "window and content must finalize"
            );
        }
    }

    /// Refusing a close leaves the engine and its event thread running.
    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn refused_close_keeps_playing() {
        let (_relm, player) = open_player("br.com.biglinux.VideoRefusedCloseTest");
        player
            .window
            .connect_close_request(|_| gtk::glib::Propagation::Stop);
        player.window.close();
        assert!(player.window.is_visible());
        let mpv = player.controller.model().mpv_handle().borrow().clone();
        let mpv = mpv.expect("video engine");
        mpv.set_speed(1.5);
        let applied = || (mpv.get_speed() - 1.5).abs() < 1e-6;
        assert!(iterate_until(applied), "{}", mpv.get_speed());
        player.window.destroy();
    }

    /// Settings that cannot be saved are asked about, however long each failing
    /// save takes.
    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn slow_failing_save_is_asked_about() {
        use big_media_data::settings::{Settings, keys};

        let (_relm, player) = open_player("br.com.biglinux.VideoSlowSaveTest");
        let saved = || big_media_data::background::pending() == 0;
        assert!(iterate_until(saved));
        let config = std::env::var_os("XDG_CONFIG_HOME").expect("an isolated home");
        let file = std::path::Path::new(&config).join("big-video-player/settings.conf");
        let unknown: Vec<_> = (0..20_000).map(|n| format!("later-{n}=1\n")).collect();
        let damaged = unknown.concat() + "no value\n";
        std::fs::write(&file, damaged).unwrap();
        Settings::for_video().put_bool(keys::KEEP_OPEN_PAUSE, true);
        assert!(iterate_until(saved));

        player.window.close();
        let window = player.window.downcast_ref::<adw::ApplicationWindow>();
        let window = window.expect("the player's window");
        assert!(iterate_until(|| window.visible_dialog().is_some()));
        assert!(window.is_visible());
        player.window.destroy();
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn turn_shown_is_of_open_video() {
        let (_relm, player) = open_player("br.com.biglinux.VideoTurnTest");
        let mpv = player.controller.model().mpv_handle().borrow().clone();
        let mpv = mpv.expect("video engine");
        let folder = tempfile::tempdir().unwrap();
        let open = |name: &str| {
            let file = folder.path().join(name);
            let made = std::process::Command::new("ffmpeg")
                .args(["-v", "error", "-f", "lavfi", "-i", "testsrc=s=160x90:d=60"])
                .arg(&file)
                .status();
            assert!(made.unwrap().success());
            super::open_paths(vec![file.to_str().unwrap().to_owned()]);
            let is_open = || {
                mpv.source_frame().is_some()
                    && mpv
                        .get_current_file()
                        .is_some_and(|open| open.ends_with(name))
            };
            assert!(iterate_until(is_open), "{name} not opened");
        };
        let content = player.controller.widget().upcast_ref::<gtk::Widget>();
        let shows = |text: &str| {
            big_gtk_kit::widget_tree::descendants(content)
                .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
                .any(|label| label.label() == text)
        };

        open("first.mkv");
        content.activate_action("win.show-framing", None).unwrap();
        assert!(iterate_until(|| shows("No rotation")));
        let turn = big_gtk_kit::widget_tree::descendants(content)
            .filter_map(|widget| widget.downcast::<gtk::Image>().ok())
            .find(|image| image.icon_name().as_deref() == Some("object-rotate-right-symbolic"))
            .and_then(|image| image.ancestor(gtk::Button::static_type()))
            .and_downcast::<gtk::Button>();
        turn.expect("the turn button").emit_clicked();
        assert!(shows("90°"));
        assert!(iterate_until(|| shows("● Rotated 90°")), "no chip");

        open("second.mkv");
        assert!(iterate_until(|| !shows("90°") && shows("No rotation")));
        player.window.destroy();
    }

    /// A host that still holds the window after its close hears no more sound.
    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn closed_window_ends_playback() {
        let (_relm, player) = open_player("br.com.biglinux.VideoClosedTest");
        let mpv = player.controller.model().mpv_handle().borrow().clone();
        let mpv = mpv.expect("video engine");
        // mpv answers these in its own time: a late one would undo the close.
        mpv.pause();
        assert!(iterate_until(|| mpv.is_paused()), "never paused");
        mpv.play();
        assert!(iterate_until(|| !mpv.is_paused()), "never played");
        let window = &player.window;
        window.close();
        assert!(iterate_until(|| !window.is_visible()));
        assert!(mpv.is_paused(), "still playing");
    }
}
