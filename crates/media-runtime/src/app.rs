//! Bootstrap helpers shared by all binaries: env, gettext, locale,
//! GResource registration, decoration-icon strip, About dialog builder,
//! and the slot that delivers opened files to the open shell.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::thread::LocalKey;

use gtk::gio;
use gtk::glib;

use big_media_data::config;

/// Set an environment variable only when it is currently unset.
fn set_default_env(name: &str, value: &str) {
    if std::env::var_os(name).is_none() {
        // SAFETY: callers run this from main() before any other thread starts.
        unsafe {
            std::env::set_var(name, value);
        }
    }
}

/// Set an environment variable during bootstrap regardless of previous value.
fn set_bootstrap_env(name: &str, value: &str) {
    // SAFETY: callers run this from main() before any other thread starts.
    unsafe {
        std::env::set_var(name, value);
    }
}

/// Settle, before any driver loads, how the GPU that draws also decodes.
///
/// CUDA holds the card at its highest clocks while it decodes unless told not
/// to. A session's `LIBVA_DRIVER_NAME=nvidia` would load NVIDIA's VA-API
/// wrapper on a Mesa card, and NVIDIA cards decode through NVDEC here.
pub fn prepare_hardware_decoding() {
    set_default_env("CUDA_DISABLE_PERF_BOOST", "1");
    if std::env::var_os("LIBVA_DRIVER_NAME").is_some_and(|driver| driver == "nvidia") {
        // SAFETY: callers run this from main() before any other thread starts.
        unsafe {
            std::env::remove_var("LIBVA_DRIVER_NAME");
        }
    }
}

/// Render with GTK's GL renderer and keep GDK from opening Vulkan. Where no
/// [graphics card draws](crate::graphics_card::draws), Cairo costs the
/// processor less than GL does.
///
/// GDK creates a Vulkan instance to probe dmabuf formats even when GSK renders
/// with GL, and on NVIDIA that instance alone holds tens of MiB. GL imports
/// dmabufs through EGL instead, so nothing is lost. `force` overrides a `GSK_RENDERER`
/// the session exported; otherwise it is respected, and Vulkan stays available
/// if that is the renderer it asked for.
pub fn choose_renderer(force: bool) {
    let renderer = if crate::graphics_card::draws() {
        "opengl"
    } else {
        "cairo"
    };
    if force {
        set_bootstrap_env("GSK_RENDERER", renderer);
    } else {
        set_default_env("GSK_RENDERER", renderer);
    }
    if std::env::var("GSK_RENDERER").is_ok_and(|renderer| renderer == "vulkan") {
        return;
    }
    let disabled = std::env::var("GDK_DISABLE").unwrap_or_default();
    if !disabled
        .split(',')
        .any(|feature| feature.trim() == "vulkan")
    {
        let value = if disabled.is_empty() {
            "vulkan".to_owned()
        } else {
            format!("{disabled},vulkan")
        };
        set_bootstrap_env("GDK_DISABLE", &value);
    }
}

/// The window a player's content is mounted in, standalone or in a host. It
/// carries the player's class, which Big Gnome Center frosts (GNOME 51,
/// "Windows" under Frosted glass), and drops repeated pointer motion.
pub fn player_window(
    app: &impl glib::object::IsA<gtk::Application>,
    content: &gtk::Box,
    title: &str,
    (width, height): (i32, i32),
    css_class: &str,
) -> adw::ApplicationWindow {
    use gtk::prelude::*;

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .default_width(width)
        .default_height(height)
        .title(title)
        .content(content)
        .build();
    window.add_css_class(css_class);
    ignore_repeated_pointer_motion(&window);
    PLAYER_WINDOW.with(|open| open.set(Some(window.upcast_ref())));
    window
}

thread_local! {
    /// The window [`player_window`] made last.
    static PLAYER_WINDOW: glib::WeakRef<gtk::Window> = glib::WeakRef::new();
}

/// The player's window while it is open, hidden in the tray or not. The active
/// window may be the converter's, which shares the application.
#[must_use]
pub fn open_player_window() -> Option<gtk::Window> {
    use gtk::prelude::*;

    PLAYER_WINDOW
        .with(glib::WeakRef::upgrade)
        .filter(|window| window.application().is_some())
}

/// Have the desktop take `window` for a window of the program whose desktop
/// entry is `app_id`, with its icon and its place in the task bar, instead of
/// one of the application's. Outside Wayland it stays the application's.
pub fn name_window(window: &impl glib::object::IsA<gtk::Window>, app_id: &'static std::ffi::CStr) {
    use glib::translate::{FromGlib, ToGlibPtr};
    use gtk::prelude::*;

    window.as_ref().connect_map(move |window| {
        let Some(surface) = window.surface() else {
            return;
        };
        // SAFETY: a type getter without arguments.
        let wayland_toplevel =
            unsafe { glib::Type::from_glib(gdk_wayland_sys::gdk_wayland_toplevel_get_type()) };
        if !surface.type_().is_a(wayland_toplevel) {
            return;
        }
        let surface: *mut gdk::ffi::GdkSurface = surface.to_glib_none().0;
        // SAFETY: the type check above makes this a GdkWaylandToplevel, and GDK
        // copies the text.
        unsafe {
            gdk_wayland_sys::gdk_wayland_toplevel_set_application_id(
                surface.cast(),
                app_id.as_ptr(),
            );
        }
    });
}

/// Drop pointer motion that repeats the last position in `window`.
///
/// After every layout GTK re-delivers the pointer position as a motion event
/// so hover can follow moved widgets. A moving seek knob relayouts about once
/// a second, and each repeat reaches the list under a resting pointer, whose
/// overlay scrollbar then fades in and out: the window redraws continuously
/// while music plays. Hover itself is set by crossing events, which GTK computes before this
/// capture-phase controller sees the motion, so nothing stops following it.
fn ignore_repeated_pointer_motion(window: &impl glib::object::IsA<gtk::Window>) {
    use gtk::prelude::*;

    let last = std::cell::Cell::new(None::<(f64, f64)>);
    let filter = gtk::EventControllerLegacy::new();
    filter.set_propagation_phase(gtk::PropagationPhase::Capture);
    filter.connect_event(move |_, event| {
        match event.event_type() {
            gtk::gdk::EventType::MotionNotify => {
                let position = event.position();
                if position.is_some() && position == last.get() {
                    return glib::Propagation::Stop;
                }
                last.set(position);
            }
            gtk::gdk::EventType::EnterNotify | gtk::gdk::EventType::LeaveNotify => last.set(None),
            _ => {}
        }
        glib::Propagation::Proceed
    });
    window.as_ref().add_controller(filter);
}

pub fn init_logging(default_rust_log: &str) {
    set_default_env("RUST_LOG", default_rust_log);
    env_logger::init();
}

/// Falls back to `<repo>/locale` so `cargo run` works without an install step.
fn bind_text_domain() {
    let locale_dir = resolve_locale_dir();
    gettextrs::bindtextdomain(config::GETTEXT_PACKAGE, locale_dir)
        .expect("Failed to bind textdomain");
    gettextrs::textdomain(config::GETTEXT_PACKAGE).expect("Failed to set textdomain");
}

/// Probe pt_BR (maintainer locale): `/usr/share/locale` exists on Linux even
/// when our `.mo` files are not installed there.
fn resolve_locale_dir() -> String {
    // Each player packages its own copy of the shared catalog under a private
    // dir (`/usr/share/<exe>/locale`) so the two co-installable packages never
    // fight over one file in the system locale tree. Prefer it when present.
    if let Some(private) = private_locale_dir() {
        return private;
    }
    if has_catalog(std::path::Path::new(config::LOCALEDIR)) {
        return config::LOCALEDIR.to_string();
    }
    if let Some(dev) = dev_locale_dir() {
        return dev;
    }
    config::LOCALEDIR.to_string()
}

/// `/usr/share/<exe-stem>/locale`, if it holds our installed catalog.
fn private_locale_dir() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let stem = exe.file_stem()?.to_str()?;
    let dir = format!("/usr/share/{stem}/locale");
    has_catalog(std::path::Path::new(&dir)).then_some(dir)
}

/// Whether `dir` holds our compiled catalog; pt_BR always ships, so it stands
/// for the rest.
fn has_catalog(dir: &std::path::Path) -> bool {
    dir.join("pt_BR/LC_MESSAGES")
        .join(format!("{}.mo", config::GETTEXT_PACKAGE))
        .exists()
}

fn dev_locale_dir() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let exe_dir = exe.parent()?;
    for rel in ["../../locale", "../locale", "locale"] {
        let candidate = exe_dir.join(rel);
        if has_catalog(&candidate) {
            return Some(candidate.to_string_lossy().into_owned());
        }
    }
    None
}

/// Take the session's locale, with C for numbers: libmpv parses numbers through
/// libc and refuses to start under another `LC_NUMERIC`.
///
/// Process-wide, so it runs from main() before any other thread starts: in a
/// standalone player, and in a host before it embeds one.
pub fn init_process_locale() {
    // GTK must keep these categories, including when LC_ALL overrides
    // LC_NUMERIC in the inherited environment.
    if !gtk::is_initialized() {
        gtk::disable_setlocale();
    }
    // SAFETY: called from main() before any other thread starts.
    unsafe { big_os_kit::init_c_numeric_locale() };
    if let Err(error) = big_os_kit::set_locale_from_environment() {
        log::warn!("the locale is not set: {error}");
    }
}

/// Boot steps every player entry point (standalone and embedded) shares, none
/// of them process-wide: bind the shared gettext domain, route the components'
/// strings through it, and register the player's GResource bundles.
pub fn boot_player(resource_bundles: &[&'static [u8]]) {
    bind_text_domain();
    big_media_components::install_media_components_translator(big_media_data::i18n::i18n);
    for bundle in resource_bundles {
        register_resource_bytes(bundle);
    }
}

/// Register a GResource bundle compiled into the program.
///
/// # Panics
///
/// `resource_bytes` is not a compiled GResource bundle.
pub fn register_resource_bytes(resource_bytes: &'static [u8]) {
    let resource_blob = glib::Bytes::from_static(resource_bytes);
    let resource = gio::Resource::from_data(&resource_blob).expect("Failed to load resources");
    gio::resources_register(&resource);
}

/// What a player's `GApplication::startup` does after the parent's: GTK
/// workarounds, and the window controls without the app icon.
pub fn player_startup() {
    big_gtk_kit::install();
    strip_decoration_icon();
}

/// End `window`. The last one of its program goes once what is being written
/// is; with others open the program goes on, and with it the writing.
pub fn close_after_writes(window: &impl glib::object::IsA<gtk::Window>) {
    use gtk::prelude::*;
    let window = window.as_ref().clone();
    let is_last = window.application().is_none_or(|app| {
        app.windows()
            .iter()
            .all(|other| *other == window || other.transient_for().is_some())
    });
    if is_last {
        crate::saving::after_writes(move || window.destroy());
    } else {
        window.destroy();
    }
}

/// Open the player's window on `app`'s first activation; a later one, as from
/// a second launch, presents that window instead. `open` builds the window and
/// returns it with what keeps its content alive, which is dropped once the
/// window is gone: another window can keep the program running.
pub fn open_window_once<K: 'static>(
    app: &impl glib::object::IsA<gtk::Application>,
    open: impl Fn(&gtk::Application) -> (adw::ApplicationWindow, K) + 'static,
) {
    use gtk::prelude::*;
    let content = Rc::new(RefCell::new(None::<(glib::WeakRef<gtk::Window>, K)>));
    app.upcast_ref::<gtk::Application>()
        .connect_activate(move |app| {
            if let Some(window) = open_player_window() {
                window.present();
                return;
            }
            let (window, kept) = open(app);
            window.connect_unrealize({
                let content = Rc::downgrade(&content);
                move |window| {
                    let (content, ended) = (
                        content.clone(),
                        window.upcast_ref::<gtk::Window>().downgrade(),
                    );
                    glib::idle_add_local_once(move || {
                        let Some(content) = content.upgrade() else {
                            return;
                        };
                        let kept = content
                            .borrow_mut()
                            .take_if(|(window, _)| window.upgrade() == ended.upgrade());
                        drop(kept);
                    });
                }
            });
            window.present();
            content.replace(Some((window.upcast_ref::<gtk::Window>().downgrade(), kept)));
        });
}

/// Bring the player forward for files opened from outside: present its
/// window while the open request is being handled, when GTK still holds the
/// activation token that came with it (from the file manager, say), so the
/// desktop gives it focus. `activate()` would emit this process's own platform
/// data first, swapping in the token the player was started with, long
/// spent: the window then stayed behind. Without a window yet, `activate()`
/// builds and shows it.
pub fn present_for_open(app: &gtk::Application) {
    use gtk::prelude::*;
    match open_player_window() {
        Some(window) => window.present(),
        None => app.activate(),
    }
}

/// The open shell that files from the desktop or a host are delivered to.
///
/// A shell registers through [`ShellInputSlot::bind`] and leaves when its
/// content unrealizes or its registration drops, so a closed shell receives
/// nothing; an older shell leaving never removes a newer one.
pub struct ShellInputSlot<S> {
    current: RefCell<Option<(u64, S)>>,
    next_token: Cell<u64>,
}

impl<S> Default for ShellInputSlot<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S> ShellInputSlot<S> {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            current: RefCell::new(None),
            next_token: Cell::new(0),
        }
    }

    fn register(&self, sender: S) -> u64 {
        let token = self.next_token.get();
        self.next_token.set(token.wrapping_add(1));
        *self.current.borrow_mut() = Some((token, sender));
        token
    }

    fn clear(&self, token: u64) {
        let mut current = self.current.borrow_mut();
        if current
            .as_ref()
            .is_some_and(|(registered, _)| *registered == token)
        {
            current.take();
        }
    }
}

impl<S: Clone + 'static> ShellInputSlot<S> {
    /// The open shell's input, or `None` when no shell is open.
    pub fn sender(&self) -> Option<S> {
        self.current
            .borrow()
            .as_ref()
            .map(|(_, sender)| sender.clone())
    }

    /// Register `sender` now and again each time `root` is realized after an
    /// unrealize, as when the content moves to another window.
    pub fn bind(
        slot: &'static LocalKey<Self>,
        root: &impl glib::object::IsA<gtk::Widget>,
        sender: S,
    ) -> ShellInputRegistration<S> {
        use gtk::prelude::*;
        let token = Rc::new(Cell::new(Some(
            slot.with(|slot| slot.register(sender.clone())),
        )));
        root.connect_realize({
            let token = token.clone();
            move |_| {
                if token.get().is_none() {
                    token.set(Some(slot.with(|slot| slot.register(sender.clone()))));
                }
            }
        });
        root.connect_unrealize({
            let token = token.clone();
            move |_| {
                if let Some(token) = token.take() {
                    slot.with(|slot| slot.clear(token));
                }
            }
        });
        ShellInputRegistration { slot, token }
    }
}

/// Run `hook` once, on the first realize of `root` that finds it inside a
/// window. A realize outside a window leaves the hook for the next one.
pub fn on_first_window(
    root: &impl glib::object::IsA<gtk::Widget>,
    hook: impl FnOnce(&gtk::Window) + 'static,
) {
    use gtk::prelude::*;
    let hook = RefCell::new(Some(hook));
    root.connect_realize(move |root| {
        let Some(window) = root.root().and_downcast::<gtk::Window>() else {
            return;
        };
        if let Some(hook) = hook.borrow_mut().take() {
            hook(&window);
        }
    });
}

/// Removes its shell from a [`ShellInputSlot`] when dropped.
pub struct ShellInputRegistration<S: 'static> {
    slot: &'static LocalKey<ShellInputSlot<S>>,
    token: Rc<Cell<Option<u64>>>,
}

impl<S: 'static> Drop for ShellInputRegistration<S> {
    fn drop(&mut self) {
        if let Some(token) = self.token.take() {
            // At thread exit the slot may already be destroyed, leaving nothing to clear.
            let _ = self.slot.try_with(|slot| slot.clear(token));
        }
    }
}

/// KDE Plasma's `icon:minimize,maximize,close` makes AdwHeaderBar render
/// the app icon, which libadwaita apps never show. Strip the token.
fn strip_decoration_icon() {
    let Some(settings) = gtk::Settings::default() else {
        return;
    };
    let Some(layout) = settings.gtk_decoration_layout() else {
        return;
    };
    if layout.contains("icon") {
        settings.set_gtk_decoration_layout(Some(&strip_icon_from_layout(&layout)));
    }
}

pub struct AboutDialogConfig {
    pub app_name: &'static str,
    pub app_icon: &'static str,
    /// Empty `""` to omit the comments line; mark it with `gettext_noop`, the
    /// dialog translates it.
    pub comments: &'static str,
    /// A credits section: its heading, marked with `gettext_noop`, and its lines.
    pub credits: Option<(&'static str, &'static [&'static str])>,
}

/// Show `message` in `notice`, under what it already shows, so that no problem
/// found while the player starts hides another.
pub fn show_start_problem(
    notice: &big_media_widgets::layout::media_window::MediaNotice,
    message: &str,
) {
    let banner = notice.widget();
    let shown = banner.title();
    if !banner.is_revealed() {
        notice.show(message);
    } else if !shown.contains(message) {
        notice.show(&format!("{shown}\n{message}"));
    }
}

/// Add a player's application actions: `app.about`, which presents `about`
/// over the active window, and `app.quit`, which closes the player's window.
pub fn install_app_actions(
    app: &impl glib::object::IsA<gtk::Application>,
    about: AboutDialogConfig,
) {
    use adw::prelude::*;

    let app = app.upcast_ref::<gtk::Application>();
    let about = gio::ActionEntry::builder("about")
        .activate(move |app: &gtk::Application, _, _| {
            if let Some(window) = app.active_window() {
                about_dialog(&about).present(Some(&window));
            }
        })
        .build();
    let quit = gio::ActionEntry::builder("quit")
        .activate(|app: &gtk::Application, _, _| crate::saving::quit(app))
        .build();
    app.add_action_entries([about, quit]);
}

/// The About dialog of the program `about` describes.
#[must_use]
pub fn about_dialog(about: &AboutDialogConfig) -> adw::AboutDialog {
    let mut builder = adw::AboutDialog::builder()
        .application_name(about.app_name)
        .application_icon(about.app_icon)
        .developer_name("BigLinux")
        .version(big_media_data::config::APP_VERSION)
        .website("https://biglinux.com.br")
        .license_type(gtk::License::Gpl30);

    if !about.comments.is_empty() {
        builder = builder.comments(big_media_data::i18n::i18n(about.comments));
    }
    let dialog = builder.build();
    if let Some((heading, lines)) = about.credits {
        dialog.add_credit_section(Some(&big_media_data::i18n::i18n(heading)), lines);
    }
    dialog
}

fn strip_icon_from_layout(raw: &str) -> String {
    raw.split(':')
        .map(|side| {
            side.split(',')
                .filter(|tok| *tok != "icon")
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect::<Vec<_>>()
        .join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_shell_keeps_newer_registration() {
        let slot = ShellInputSlot::new();
        let older = slot.register("older");
        let newer = slot.register("newer");
        slot.clear(older);
        assert_eq!(slot.sender(), Some("newer"));
        slot.clear(newer);
        assert_eq!(slot.sender(), None);
    }

    #[test]
    fn application_actions_are_installed() {
        use gtk::prelude::*;

        let app = gtk::Application::new(
            Some("br.com.biglinux.ActionsTest"),
            gio::ApplicationFlags::default(),
        );
        let about = AboutDialogConfig {
            app_name: "Player",
            app_icon: "player",
            comments: "",
            credits: None,
        };
        install_app_actions(&app, about);
        assert!(app.lookup_action("quit").is_some());
        assert!(app.lookup_action("about").is_some());
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn start_problems_show_together() {
        adw::init().unwrap();
        let notice = big_media_widgets::layout::media_window::MediaNotice::new();
        for problem in ["no engine", "refused settings", "no engine"] {
            show_start_problem(&notice, problem);
        }
        assert_eq!(notice.widget().title(), "no engine\nrefused settings");
    }

    #[test]
    fn strip_icon_kde_layout() {
        assert_eq!(
            strip_icon_from_layout("icon:minimize,maximize,close"),
            ":minimize,maximize,close"
        );
    }

    #[test]
    fn strip_icon_no_icon_present() {
        let layout = "minimize,maximize:close";
        assert_eq!(strip_icon_from_layout(layout), layout);
    }

    #[test]
    fn strip_icon_icon_only_left() {
        assert_eq!(strip_icon_from_layout("icon:close"), ":close");
    }

    #[test]
    fn strip_icon_icon_in_middle() {
        assert_eq!(
            strip_icon_from_layout("icon,minimize:maximize,close"),
            "minimize:maximize,close"
        );
    }

    #[test]
    fn strip_icon_empty_layout() {
        assert_eq!(strip_icon_from_layout(""), "");
    }

    #[test]
    fn strip_icon_no_colon() {
        assert_eq!(
            strip_icon_from_layout("icon,minimize,close"),
            "minimize,close"
        );
    }

    /// The hook runs in a plain window, not only an application window, and
    /// once: moving the content to a second window does not run it again.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn window_hook_runs_once() {
        use gtk::prelude::*;
        gtk::init().expect("isolated GTK session");
        let settle = || {
            let context = glib::MainContext::default();
            while context.iteration(false) {}
        };
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let hooked = Rc::new(RefCell::new(Vec::new()));
        on_first_window(&content, {
            let hooked = hooked.clone();
            move |window| hooked.borrow_mut().push(window.clone())
        });
        let first = gtk::Window::builder().child(&content).build();
        first.present();
        settle();
        assert_eq!(*hooked.borrow(), std::slice::from_ref(&first));

        first.set_child(gtk::Widget::NONE);
        let second = gtk::Window::builder().child(&content).build();
        second.present();
        settle();
        assert_eq!(*hooked.borrow(), std::slice::from_ref(&first));
        first.destroy();
        second.destroy();
    }
}
