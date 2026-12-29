//! Relm4 root component for the video player (`lib.rs::run` launches it).
//!
//! Wires the mpv backend, the GL/DMA-BUF video surface (shared `video_surface`
//! plumbing: offload with GLArea fallback), and the OSD controls bar
//! (`video_controls_bar`). Push-model: the controls emit intents → the shell
//! drives mpv; mpv events flow back into the controls display. The playlist
//! sidebar, IPTV browser, TV card, and filter/info/shortcut dialogs hang
//! off the same shell.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use adw::prelude::*;
use big_media_components::time::playback_time;
use big_media_data::i18n::{i18n, ni18n};
use big_media_data::settings::{Settings, keys};
use big_media_engines::media_files::{PLAYLIST_EXTENSIONS, VIDEO_EXTENSIONS};
use big_media_runtime::converter_handoff;
use big_media_runtime::player::mpv_backend::fast_render::{
    FastRenderContext, SwRenderContext as SoftwareRenderContext,
};
use big_media_runtime::player::mpv_backend::offload_renderer::VideoBackend;
use big_media_runtime::player::mpv_backend::{EndReason, MpvBackend, PlayerEvent, video_surface};
use big_media_widgets::list::navigation_row::{BigNavigationRow, BigNavigationRowSpec};
use gtk::glib;
use log::error;
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};

use crate::video::ui::gl_framebuffer::{GL_FRAMEBUFFER_BINDING, get_gl_get_integerv};
use crate::video::ui::iptv::{VideoIptvBrowser, VideoIptvBrowserOutput};
use crate::video::ui::media_adjust;
use crate::video::ui::media_details_dialog::show_video_media_details_dialog;
use crate::video::ui::video_browser_sidebar::{
    SidebarMode, VideoBrowserSidebar, VideoBrowserSidebarInput, VideoBrowserSidebarOutput,
};
use crate::video::ui::video_controls_bar::{
    VideoControlsBar, VideoControlsBarInit, VideoControlsBarInput, VideoControlsBarOutput,
};

/// OSD auto-hide delay after the last pointer activity.
const OSD_HIDE_DELAY_MS: u64 = 2500;

/// Pointer travel (px) before a button-1 drag over the video begins a window
/// move.
const DRAG_THRESHOLD: f64 = 8.0;

mod actions;
pub(super) mod adjustments;
mod aspect_snap;
mod component;
pub(super) mod cutting;
pub(super) mod dialogs;
pub(super) mod edits;
mod export;
mod idle_background;
mod idle_wallpaper;
mod input;
mod input_gestures;
pub(super) mod keyboard;
pub mod menus;
mod mpris;
mod opened_list;
mod opening;
mod osd;
mod osd_buttons;
mod panel;
mod playlist_edits;
mod subtitle_lift;
pub(crate) use panel::{focus_first, panel_holding};
pub(super) mod playback;
pub(crate) use opened_list::is_remote_uri;
mod playlist_panel;
pub(super) mod render;
mod start_screen;
mod state_access;
mod stored_urls;
mod tv;

pub use input::{VideoShellInput, mark_opening_files, send_to_shell};

use aspect_snap::AspectSnap;
use idle_background::IdleBackground;
use osd::OsdState;
use osd_buttons::OsdButtons;
use start_screen::StartScreen;
use subtitle_lift::SubtitleLift;

pub struct VideoShell {
    /// OSD controls bar (seek row + volume/speed/voice + transport + tracks).
    controls: Controller<VideoControlsBar>,
    /// Folder-browser playlist sidebar (folder scan = the playlist).
    playlist: Controller<VideoBrowserSidebar>,
    /// The playlist and folder browser, floating over the video. Kept in the
    /// model so keyboard/GAction routes can reveal Files/Playlist even while
    /// the OSD header is auto-hidden.
    playlist_panel: playlist_panel::PlaylistPanel,
    /// Last sidebar mode requested by a button, keyboard shortcut, or GAction.
    sidebar_mode: Cell<SidebarMode>,
    /// Header toggle of the panel, mirrored when keyboard/GAction opens it.
    videos_button: gtk::ToggleButton,
    /// Guard shared with the header toggle and the panel's tabs to avoid
    /// re-entrant state changes.
    sidebar_toggle_updating: Rc<Cell<bool>>,
    /// The buttons the Buttons preferences place, re-placed when it changes.
    osd_buttons: OsdButtons,
    /// IPTV browser (providers / channels / favorites). Presented in a dialog
    /// from the header button; emits play intents routed to mpv.
    iptv: Controller<VideoIptvBrowser>,
    /// Main video overlay; owns the welcome screen child.
    main_overlay: gtk::Overlay,
    /// Centered welcome screen, shown while nothing plays.
    start_screen: Rc<StartScreen>,
    /// Paths of the mpv playlist, in load order. Kept to detect when a sidebar
    /// `PlayFromList` reuses the already-loaded list (jump in place) versus a new
    /// folder (reload), and to resolve a `RemoveEntry` path to its mpv index.
    playlist_paths: Vec<String>,
    /// Entries `playlist_paths` lists by another name than mpv's.
    stored_urls: stored_urls::StoredUrls,
    /// Pending load-time shuffle: the chosen start path and the list length,
    /// applied at the `FileLoaded` where mpv holds both.
    shuffle_on_load: Option<(String, usize)>,
    /// Counts open requests: a folder scan that finishes after a newer
    /// request was made is dropped.
    open_generation: u64,
    /// The `open_generation` of the TV channel chosen last: while they are
    /// equal, nothing else was opened since.
    channel_generation: u64,
    /// What is away from normal, and the header pill that says so.
    adjustments: Vec<adjustments::Adjustment>,
    adjustments_pill: gtk::Button,
    /// Header pill offering HDR for a picture that plays grey (this file).
    hdr_hint: gtk::Button,
    /// What "Back to Normal" just undid, for the panel's "Undo".
    last_reset: Option<Vec<adjustments::Adjustment>>,
    /// The settings panel (right-hand card over the video).
    panel: Rc<panel::SettingsPanel>,
    /// This player's line to BigNetScreen: TV page, card and controls.
    tv: Rc<big_media_runtime::cast::tv::TvLink>,
    /// Over the video while a TV plays this player's session.
    tv_card: big_media_runtime::cast::tv::TvCard,
    /// Header button while the TV plays but the player was released; opens
    /// `tv_menu`.
    tv_pill: gtk::MenuButton,
    /// What the TV plays and the ways back, under `tv_pill`.
    tv_menu: big_media_runtime::cast::tv::TvCard,
    tv_session: big_media_runtime::cast::tv::TvSession,
    /// The last whole second told to the playlist (its end time).
    playlist_second: i64,
    /// Video playback backend (system libmpv). `None` until the surface
    /// realizes and the backend initializes; `None` also if init failed.
    mpv: Rc<RefCell<Option<Arc<MpvBackend>>>>,
    /// Why mpv failed to start, said again whenever something is asked to play.
    engine_failure: Option<String>,
    /// Why nothing of what was opened last plays, as the notice says it.
    refusal: Option<String>,
    /// The GL render path, built when the first media loads.
    video_start: render::VideoStart,
    /// Duration of the loaded media (scrub fraction → seconds conversion).
    duration_secs: f64,
    /// Player settings (passed to the on-demand filters/shortcuts dialogs).
    settings: Settings,
    /// Saves the volume once it stays put, not on every slider step.
    volume_save: big_gtk_kit::timer::OnceTimer,
    /// OSD palette and layout CSS, re-applied by the Appearance dialog.
    appearance: crate::video::ui::appearance::Appearance,
    /// Live transform state for values mpv does not expose back directly
    /// (currently flip/crop).
    video_transform: media_adjust::VideoTransformState,
    /// OSD reveal/auto-hide state (shared with the motion controllers).
    osd: Rc<OsdState>,
    /// Static background behind the welcome screen.
    idle_bg: Rc<IdleBackground>,
    /// Centered spinner, shown while an address opens or its data runs out.
    waiting_overlay: gtk::Box,
    opening: bool,
    buffering: bool,
    /// The web page being opened again in another quality, and the point to
    /// go on from.
    reopened_at: Option<(String, f64)>,
    /// Messages for the person, in a row above the content.
    notice: big_media_components::surface::MediaNotice,
    screenshot_owner: Arc<std::sync::atomic::AtomicBool>,
    /// The `win.*` action group, kept so the shell can gate context-dependent
    /// entries (e.g. enable Stream Quality only for online media).
    win_actions: gio::SimpleActionGroup,
    sleep_timer: big_media_runtime::sleep_timer::SleepTimer,
    /// Window aspect-ratio snap (resize to fit the video, no letterbox bars).
    aspect_snap: Rc<AspectSnap>,
    /// Subtitles kept above the controls while they show.
    subtitle_lift: Rc<SubtitleLift>,
    /// The subtitle options' steps by ear, offered while the video plays.
    speech_steps: crate::video::ui::track_options::SpeechSteps,
    /// Leaves the shell input slot on drop, so a closed host module does not
    /// keep the Relm4 component alive.
    _shell_input: big_media_runtime::app::ShellInputRegistration<relm4::Sender<VideoShellInput>>,
    /// The cutting screen: the marks, the tray in the controls' place and
    /// the new video being saved.
    cut: cutting::CutMode,
    /// Set on the cutting screen: the header and the
    /// controls stay, with the video between them.
    bars_pinned: Rc<Cell<bool>>,
    /// MPRIS2 service, inactive without a session bus.
    mpris: big_media_app::mpris::Mpris,
    /// Snapshot the MPRIS service polls, mirrored from mpv events.
    mpris_state: Arc<std::sync::Mutex<big_media_app::mpris::PlayerState>>,
    /// What the TV that has the controls does, shown to the desktop over
    /// `mpris_state`.
    mpris_tv: Arc<std::sync::Mutex<Option<big_media_runtime::cast::tv::TvPlayback>>>,
    /// Counter behind each loaded file's MPRIS track id.
    mpris_track_seq: u64,
    /// True between an unpause and the next pause or end of file.
    playing: bool,
    /// mpv holds the last frame of a file (`eof-reached`): the button offers
    /// Play though mpv is not paused.
    ended: bool,
    /// GTK inhibit cookie keeping the screen awake. mpv cannot do it: its
    /// screensaver control needs a window of its own, which libmpv lacks.
    screen_inhibit: Option<u32>,
}
