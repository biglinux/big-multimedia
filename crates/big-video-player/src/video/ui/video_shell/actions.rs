use big_media_widgets::input::button_content::{BigButtonContentSpec, build_button};

use super::panel::PanelPage;
use super::*;
use crate::video::ui::track_options::{AudioPage, SubtitlePage};

pub(super) fn install_window_actions(
    // The `win.*` actions are inserted on the content Root so they
    // travel with the content into whatever window hosts it.
    content: &gtk::Box,
    sender: &ComponentSender<VideoShell>,
) -> gio::SimpleActionGroup {
    let actions = gio::SimpleActionGroup::new();
    let pairs: &[(&str, fn() -> VideoShellInput)] = &[
        ("play-pause", || VideoShellInput::TogglePlayback),
        ("fullscreen", || VideoShellInput::ToggleFullscreen),
        ("open-file", || VideoShellInput::ShowOpenFile),
        ("open-url", || VideoShellInput::ShowOpenUrl),
        ("open-recent", || {
            VideoShellInput::ShowPanel(super::panel::PanelPage::Recent)
        }),
        ("open-disc", || VideoShellInput::ShowOpenDisc),
        ("toggle-files-sidebar", || {
            VideoShellInput::ToggleFilesSidebar
        }),
        ("toggle-playlist-sidebar", || {
            VideoShellInput::TogglePlaylistSidebar
        }),
        ("preferences", || VideoShellInput::ShowPreferences),
        ("restore-defaults", || VideoShellInput::ShowRestoreDefaults),
        ("settings", || VideoShellInput::TogglePanel),
        ("filters", || VideoShellInput::ShowPanel(PanelPage::Effects)),
        ("show-image-adjust", || {
            VideoShellInput::ShowPanel(PanelPage::Picture)
        }),
        ("show-hdr", || VideoShellInput::ShowPanel(PanelPage::Hdr)),
        ("cast", || VideoShellInput::ShowPanel(PanelPage::Tv)),
        ("show-framing", || {
            VideoShellInput::ShowPanel(PanelPage::Framing)
        }),
        ("audio-options", || {
            VideoShellInput::ShowAudioOptions(AudioPage::Equalizer)
        }),
        ("audio-sync", || {
            VideoShellInput::ShowAudioOptions(AudioPage::Sync)
        }),
        ("subtitle-options", || {
            VideoShellInput::ShowSubtitleOptions(SubtitlePage::Style)
        }),
        ("subtitle-sync", || {
            VideoShellInput::ShowSubtitleOptions(SubtitlePage::Sync)
        }),
        ("preferences-subtitle-style", || {
            VideoShellInput::ShowSubtitleStyleFromPreferences
        }),
        ("ytdl-quality", || VideoShellInput::ShowYtdlQuality),
        ("media-info", || VideoShellInput::ShowMediaInfo),
        ("iptv", || VideoShellInput::ShowIptvBrowser),
        ("keyboard-shortcuts", || {
            VideoShellInput::ShowKeyboardShortcuts
        }),
        ("goto-time", || VideoShellInput::ShowGotoTime),
        ("screenshot", || VideoShellInput::Screenshot),
        ("chapters", || {
            VideoShellInput::ShowPanel(PanelPage::Chapters)
        }),
        ("sleep-timer", || {
            VideoShellInput::ShowPanel(PanelPage::SleepTimer)
        }),
        ("edit", || VideoShellInput::EditPlaying),
        ("save-sound", || VideoShellInput::SaveSound),
        ("cut", || {
            VideoShellInput::Cut(super::cutting::CutAction::Toggle)
        }),
        ("convert", || VideoShellInput::ConvertPlaying),
    ];
    for (name, message) in pairs {
        let sender = sender.clone();
        let message = *message;
        big_media_app::actions::install_action(&actions, name, move || {
            let _ = sender.input_sender().send(message());
        });
    }
    // Stream Quality (yt-dlp format picker) only applies to online/streamed
    // media: start disabled; the shell enables it on a remote `FileLoaded` and
    // disables it again for local files (see playback.rs). Grays the menu entry.
    set_action_enabled(&actions, "ytdl-quality", false);

    content.insert_action_group("win", Some(&actions));
    actions
}

/// `win.keep-above`: its state is whether the window was asked to stay over the
/// others. Disabled, which hides its menu item, until the session is known to
/// have a way. `changed` gets the state then, and each new one.
pub(super) fn install_keep_above(
    actions: &gio::SimpleActionGroup,
    display: &gtk::gdk::Display,
    changed: impl Fn(bool) + 'static,
) {
    let action = gio::SimpleAction::new_stateful("keep-above", None, &false.to_variant());
    action.set_enabled(false);
    actions.add_action(&action);
    let display = display.clone();
    glib::spawn_future_local(async move {
        let Some(support) = keep_above_support(&display).await else {
            return;
        };
        changed(false);
        action.connect_change_state(move |action, state| {
            let Some(state) = state else {
                return;
            };
            toggle_keep_above(support);
            action.set_state(state);
            changed(state.get() == Some(true));
        });
        action.set_enabled(true);
    });
}

/// Enable/disable a `win.*` action by name (no-op if absent or not a
/// `SimpleAction`). Gates context-dependent entries (e.g. Stream Quality
/// for online media only).
pub(super) fn set_action_enabled(actions: &gio::SimpleActionGroup, name: &str, enabled: bool) {
    use gtk::prelude::ActionMapExt;
    if let Some(action) = actions
        .lookup_action(name)
        .and_downcast::<gio::SimpleAction>()
    {
        action.set_enabled(enabled);
    }
}

/// Build the centered welcome screen (a line + Open File / Open Recent /
/// Open URL; the name is on the title bar already); buttons
/// fire the `win.*` actions installed by [`install_window_actions`].
pub(super) fn build_welcome_screen(sender: &ComponentSender<VideoShell>) -> gtk::Box {
    let container = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .spacing(4)
        .css_classes(["welcome-container"])
        .build();

    let subtitle = gtk::Label::builder()
        .label(i18n("Drop a file or open one to start"))
        .halign(gtk::Align::Center)
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes(["welcome-subtitle"])
        .build();
    container.append(&subtitle);

    let welcome_button_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .halign(gtk::Align::Center)
        .spacing(10)
        .margin_top(24)
        .build();
    let open_file = welcome_button("folder-open-symbolic", &i18n("Open File"), sender, || {
        VideoShellInput::ShowOpenFile
    });
    welcome_button_row.append(&open_file);
    welcome_button_row.append(&welcome_button(
        "document-open-recent-symbolic",
        &i18n("Open Recent"),
        sender,
        || VideoShellInput::ShowPanel(super::panel::PanelPage::Recent),
    ));
    welcome_button_row.append(&welcome_button(
        "web-browser-symbolic",
        &i18n("Open URL"),
        sender,
        || VideoShellInput::ShowOpenUrl,
    ));
    container.append(&welcome_button_row);

    container
}

/// A welcome-screen action button (icon + label) that fires `message()`.
fn welcome_button(
    icon_name: &str,
    label: &str,
    sender: &ComponentSender<VideoShell>,
    message: fn() -> VideoShellInput,
) -> gtk::Button {
    let button = build_button(
        &BigButtonContentSpec::new(icon_name, label)
            .css_classes(["welcome-btn", "welcome-btn-primary"]),
    );
    button.set_halign(gtk::Align::Center);
    let sender = sender.clone();
    button.connect_clicked(move |_| {
        let _ = sender.input_sender().send(message());
    });
    button
}

/// How this session keeps the active window above the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeepAbove {
    /// KWin's global shortcut, which big-compositor answers too.
    KWinShortcut,
    /// wmctrl, which reaches only X11 windows.
    Wmctrl,
}

const KGLOBALACCEL: &str = "org.kde.kglobalaccel";
const KWIN_COMPONENT: &str = "/component/kwin";
const KWIN_COMPONENT_INTERFACE: &str = "org.kde.kglobalaccel.Component";
const KWIN_KEEP_ABOVE: &str = "Window Above Other Windows";

/// The way this session keeps a window above the others, or `None` where it
/// has none. Asks the running kglobalaccel only: starting one outside KDE
/// would offer a shortcut no window manager answers.
async fn keep_above_support(display: &gtk::gdk::Display) -> Option<KeepAbove> {
    let introspected = match gio::bus_get_future(gio::BusType::Session).await {
        Ok(bus) => bus
            .call_future(
                Some(KGLOBALACCEL),
                KWIN_COMPONENT,
                "org.freedesktop.DBus.Introspectable",
                "Introspect",
                None,
                Some(glib::VariantTy::new("(s)").expect("valid type string")),
                gio::DBusCallFlags::NO_AUTO_START,
                2000,
            )
            .await
            .ok(),
        Err(_) => None,
    };
    let kwin = introspected.is_some_and(|reply| {
        reply
            .child_value(0)
            .str()
            .is_some_and(|xml| xml.contains("invokeShortcut"))
    });
    if kwin {
        return Some(KeepAbove::KWinShortcut);
    }
    let x11 = display.type_().name() == "GdkX11Display";
    (x11 && big_os_kit::subprocess::program_on_path("wmctrl")).then_some(KeepAbove::Wmctrl)
}

/// Toggle the active window's keep-above state the way `support` found.
fn toggle_keep_above(support: KeepAbove) {
    match support {
        KeepAbove::KWinShortcut => {
            glib::spawn_future_local(async {
                let bus = match gio::bus_get_future(gio::BusType::Session).await {
                    Ok(bus) => bus,
                    Err(error) => {
                        log::warn!("keep above: no session bus: {error}");
                        return;
                    }
                };
                let invoked = bus
                    .call_future(
                        Some(KGLOBALACCEL),
                        KWIN_COMPONENT,
                        KWIN_COMPONENT_INTERFACE,
                        "invokeShortcut",
                        Some(&(KWIN_KEEP_ABOVE,).to_variant()),
                        None,
                        gio::DBusCallFlags::NO_AUTO_START,
                        2000,
                    )
                    .await;
                if let Err(error) = invoked {
                    log::warn!("keep above was refused: {error}");
                }
            });
        }
        KeepAbove::Wmctrl => {
            use big_os_kit::subprocess::BigSubprocessSpec;
            big_media_components::player_chrome::spawn_blocking_result(
                move || {
                    let toggled = BigSubprocessSpec::builder()
                        .program("wmctrl")
                        .args(["-r", ":ACTIVE:", "-b", "toggle,above"])
                        .build()
                        .run();
                    match toggled {
                        Ok(output) if output.status.success() => {}
                        Ok(output) => {
                            log::warn!("keep above: wmctrl exited with {:?}", output.status.code());
                        }
                        Err(error) => log::warn!("keep above: wmctrl did not run: {error}"),
                    }
                },
                |()| {},
            );
        }
    }
}
