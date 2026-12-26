//! `big-audio-player` library crate.
//!
//! The audio player UI built on top of the shared `big-media-runtime`
//! modules, in one program with the audio converter: the name it is started
//! with chooses the window it opens. The thin [`main`](../big_audio_player/index.html) binary calls
//! [`run`]; multicall hosts (big-host, big-modules) embed the player through
//! [`open_in_application`] and [`open_paths`].
//!
//! - `resources`: the player shell's GTK resource bundle.
//! - [`audio`]: the player shell, its dialogs and panels.

// Linked for the C allocation functions it defines; nothing calls it by name.
use big_media_allocator as _;

pub use big_media_runtime::{cast, config, db, i18n, library, media, player, recent, settings};

pub mod audio;
mod resources;

static EMBED_BOOT: std::sync::Once = std::sync::Once::new();

/// Wrap the player content (the shell's window-agnostic `gtk::Box` Root)
/// in an application window with the standard player geometry + title. Each mount point supplies its own window.
// kept: the video player's differs in title, geometry and class, and has a
// minimum size where this one hides on close while the tray icon is on.
fn build_player_window(
    app: &impl gtk::prelude::IsA<gtk::Application>,
    content: &gtk::Box,
) -> adw::ApplicationWindow {
    use gtk::prelude::*;
    // The frosted glass shows through the theme's window colors; custom
    // colors and the album art paint over it.
    let window = big_media_runtime::app::player_window(
        app,
        content,
        &i18n::i18n("Big Audio Player"),
        (1200, 720),
        "big-audio-player",
    );
    // With the tray icon on, closing hides the window and playback goes on;
    // the icon brings it back, and its Quit (or Ctrl+Q) ends the player.
    // Connected here, before any other close handler, so it decides first.
    window.connect_close_request(|window| {
        if audio::ui::audio_shell::close_hides_window(crate::settings::saving::quitting(
            window.upcast_ref(),
        )) {
            window.set_visible(false);
            return gtk::glib::Propagation::Stop;
        }
        gtk::glib::Propagation::Proceed
    });
    window
}

/// Owner handle for an embedded audio player: the window hosting the player
/// content + the shell controller (the keepalive). The host keeps it alive for
/// the module's lifetime; dropping the controller shuts the component tree down.
pub struct AudioEmbed {
    /// The window mounting the player content (for the host's module handle).
    // this handle is the owner the host
    // keeps alive for the module's lifetime; a weak ref would drop the window.
    pub window: gtk::Window,
    /// The shell controller. Drives the component; dropping it tears it down.
    pub controller: relm4::Controller<audio::ui::audio_shell::AudioShell>,
}

/// App-specific boot done exactly once for the embed/pane paths (gettext shared
/// media domain, component translator, favicon namespace, GResource bundles).
fn embed_boot() {
    EMBED_BOOT.call_once(|| {
        big_media_runtime::app::boot_player(&[
            big_media_runtime::resources::AUDIO,
            resources::AUDIO_PLAYER_SHELL,
        ]);
        big_player_ui::favicon_cache::set_cache_namespace("big-audio-player");
        audio::app::install_audio_accels(&relm4::main_application());
    });
}

/// Open the audio-player shell as a window of the host's running application
/// (multicall hosts: big-host); the host keeps the returned controller alive
/// while the module is open.
///
/// The host owns process-wide setup ([`run`] steps this skips), done before its
/// threads start: logging, allocator tuning,
/// [`big_media_runtime::app::init_process_locale`], without which mpv does not start,
/// and the `gtk::Application`.
pub fn open_in_application() -> AudioEmbed {
    use gtk::prelude::*;
    use relm4::{Component, ComponentController};

    embed_boot();
    let controller = audio::ui::audio_shell::AudioShell::builder()
        .launch(())
        .detach();
    // The host's application is the registered default (it boots via RelmApp).
    let window = build_player_window(&relm4::main_application(), controller.widget());
    window.present();
    AudioEmbed {
        window: window.upcast(),
        controller,
    }
}

/// Deliver file paths to the running shell through the same thread-local broker
/// `Application::open` uses in standalone mode. No-op when `paths` is empty.
/// Multicall hosts call this right after [`open_in_application`] (or on
/// re-invocation with files while the module is already open).
pub fn open_paths(paths: Vec<String>) {
    if let Some(message) = audio::app::open_paths_message(paths) {
        audio::ui::audio_shell::send_to_shell(message);
    }
}

/// Initialize logging, gettext, locale, and GResources, then run the GTK
/// application. Returns the process exit code.
#[must_use]
pub fn run() -> gtk::glib::ExitCode {
    let reset = audio::reset::take_restart_marker();
    big_media_runtime::app::init_logging(
        "big_media_runtime=info,big_media_data=warn,big_audio_player=info,big_audio_converter=info,lofty=error,glycin=error",
    );
    if let Some(value) = reset {
        audio::reset::forget_marked(&value);
    }
    // GL instead of GTK's default Vulkan: less memory at startup for the same
    // CPU while scrolling the library. A renderer the session exports still wins.
    big_media_runtime::app::use_gl_renderer(false);
    big_media_runtime::app::init_process_locale();
    big_media_runtime::app::boot_player(&[
        big_media_runtime::resources::AUDIO,
        resources::AUDIO_PLAYER_SHELL,
    ]);
    // Name the shared radio/favicon disk cache after this app (generic in the
    // framework; the app supplies its own id).
    big_player_ui::favicon_cache::set_cache_namespace("big-audio-player");

    // The `AudioShell` Root is mountable content (a `gtk::Box`), not a
    // window, so we boot manually instead of `RelmApp::run`
    // (which requires a window Root): on activate, launch the shell and wrap its
    // content in the application window. The app subclass still owns the
    // app-level actions, accels, and the file-open broker.
    use relm4::{Component, ComponentController};

    let app = audio::app::Application::new();
    big_media_runtime::app::open_window_once(&app, |app| {
        let controller = audio::ui::audio_shell::AudioShell::builder()
            .launch(())
            .detach();
        (build_player_window(app, controller.widget()), controller)
    });
    let exit_code = app.run();
    if let Some(choice) = app.take_reset_choice() {
        return audio::reset::restart(&choice);
    }
    exit_code
}
