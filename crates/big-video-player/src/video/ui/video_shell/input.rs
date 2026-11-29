use super::*;

use std::sync::atomic::{AtomicBool, Ordering};

use big_media_runtime::app::ShellInputSlot;

use big_player_ui::trim_bar::TrimBarOutput;

#[derive(Debug)]
pub enum VideoShellInput {
    /// An mpv backend event (position, duration, pause, EOF, …).
    Player(PlayerEvent),
    /// mpv could not start; the message says why and what to do.
    EngineFailed(String),
    /// An intent emitted by the OSD controls bar.
    Controls(VideoControlsBarOutput),
    /// An intent emitted by the folder-browser sidebar.
    Playlist(VideoBrowserSidebarOutput),
    /// An intent emitted by the IPTV browser (play a channel URL).
    Iptv(VideoIptvBrowserOutput),
    /// Open the IPTV browser dialog (header button).
    ShowIptvBrowser,
    /// BigNetScreen reported a change (session, position, receivers).
    TvChanged,
    /// A button of the TV card over the video or of the TV pill's menu.
    Tv(big_media_runtime::cast::tv::TvCardAction),
    /// The header's settings button: open the panel home, or close it.
    TogglePanel,
    /// Add these files to the end of the playlist (dropped on the panel).
    EnqueueFiles(Vec<String>),
    /// Escape or a click on the video: put the playlist panel away.
    HidePlaylistPanel,
    /// A shortcut, chip or menu entry: open the panel straight at a section
    /// (Esc then closes the panel).
    ShowPanel(super::panel::PanelPage),
    /// A block or link inside the panel: switch to that page.
    PanelNavigate(super::panel::PanelPage),
    /// The panel's Back button.
    PanelBack,
    /// Esc inside the panel.
    PanelEscape,
    /// Close the settings panel.
    ClosePanel,
    /// Open the subtitle options at a page (the Subtitles menu, a chip).
    ShowSubtitleOptions(crate::video::ui::track_options::SubtitlePage),
    /// Open the audio options at a page (the Audio menu, a chip, the panel).
    ShowAudioOptions(crate::video::ui::track_options::AudioPage),
    /// Open yt-dlp stream-quality selector (Media menu).
    ShowYtdlQuality,
    /// Open the live media-information dialog (header button).
    ShowMediaInfo,
    /// Open the keyboard-shortcuts dialog (header button).
    ShowKeyboardShortcuts,
    /// Present the open-file picker (Open menu / welcome screen).
    ShowOpenFile,
    /// Present the open-URL entry dialog (Open menu / welcome screen).
    ShowOpenUrl,
    /// Present the recent-files chooser (Open menu / welcome screen).
    ShowRecent,
    /// Present the open-disc entry dialog (Open menu).
    ShowOpenDisc,
    /// Toggle the Files sidebar, reachable without the auto-hidden OSD header.
    ToggleFilesSidebar,
    /// Toggle the Playlist sidebar, reachable without the auto-hidden OSD header.
    TogglePlaylistSidebar,
    /// Open the categorized preferences window (Settings menu).
    ShowPreferences,
    /// Open the appearance (palette + layout) dialog (Settings menu).
    ShowAppearance,
    /// The preferences dialog closed: re-read settings the shell applies
    /// itself (the screen-awake inhibitor).
    PreferencesClosed,
    /// The Maximum Volume preference changed while the player runs.
    VolumeMaxChanged,
    /// Confirm + reset all settings to defaults (Settings menu).
    ShowRestoreDefaults,
    /// Restore-defaults confirmed in the alert dialog: reset the store.
    RestoreDefaultsConfirmed,
    /// Files opened from the desktop / CLI / picker / drop: replace the
    /// playlist with these paths and start playing the first.
    OpenFiles(Vec<String>),
    /// Internal: an `OpenFiles` request whose folder-scan / playlist-file parse
    /// has been resolved off the main thread. Dispatched by `open_files` so the
    /// blocking disk I/O never runs on the GTK main loop.
    PlaylistResolved {
        list: super::playback::OpenedList,
        /// The request's `open_generation`; an older one is stale.
        generation: u64,
    },
    /// Open the go-to-time entry dialog (Playback menu).
    ShowGotoTime,
    /// Capture the current frame to the Pictures dir (Playback menu).
    Screenshot,
    /// A screenshot never reached mpv; the message says why and what to do.
    ScreenshotFailed(String),
    /// Jump to chapter `idx` (chapter list dialog).
    SetChapter(i64),
    /// Arm the sleep timer for `minutes`, running `action` on expiry.
    SleepTimerStart { minutes: u32, action: String },
    /// Disarm the sleep timer.
    SleepTimerCancel,
    /// Re-read which settings are away from normal (controls shown, a
    /// dialog closed, speed changed).
    RefreshAdjustments,
    /// mpv applied a new speed: the header pill and the panel's home page
    /// list it.
    SpeedChanged,
    /// Seek to an absolute time, on the TV while it has the controls.
    SeekTo(f64),
    /// A chip's × or a notice's button: put these back to normal, with an
    /// Undo in the settings panel.
    ResetAdjustments(Vec<super::adjustments::Adjustment>),
    /// "Back to Normal": every chip but the sleep timer at once.
    ResetAllAdjustments,
    /// A second after `path` loaded: offer HDR when it looks like
    /// undescribed HDR.
    SuggestHdr(String),
    /// The panel's Undo: put these settings back as they were.
    RestoreAdjustments(Vec<super::adjustments::Adjustment>),
    /// One sleep-timer countdown tick (1 s).
    SleepTick,
    /// Toggle play/pause on the live mpv backend (right-click context menu /
    /// keyboard). No-op before mpv is up.
    TogglePlayback,
    /// Toggle the window's fullscreen state (double-click on the video /
    /// right-click context menu / fullscreen button).
    ToggleFullscreen,
    /// Escape outside a text field: put an open panel away, else leave
    /// fullscreen. It never enters fullscreen.
    Escape,
    /// Play the DVD (or Blu-ray) in `device`: a drive, an ISO or a folder.
    OpenDisc { bluray: bool, device: String },
    /// These files went to the trash.
    Trashed(Vec<String>),
    /// Keyboard: shuffle the playlist, or put it back in order.
    ToggleShuffle,
    /// Keyboard: repeat nothing → the playlist → the file → nothing.
    CycleRepeat,
    /// Keyboard: play the URL or file path on the clipboard.
    PastePlay,
    /// Open the current file in the audio converter to keep only its audio.
    ExtractAudio,
    /// Open the current file in the video converter.
    Convert,
    /// Enter the interactive trim mode (mark cuts, hand them to the converter).
    EnterTrimMode,
    /// Leave the interactive trim mode.
    ExitTrimMode,
    /// A typed effect emitted by the trim bar (seek preview / export / exit).
    TrimBar(TrimBarOutput),
    /// Mark a cut point at the live playback position (keyboard `M`). Two marks
    /// (in any order) make a cut.
    TrimMark,
    /// A command from the MPRIS2 D-Bus service (media keys, desktop widgets).
    Mpris(big_media_app::mpris::MprisCommand),
}

/// Set when the process starts in order to open files, read once by the
/// shell's init: it then starts on the video area instead of the welcome
/// screen and wallpaper, which stood for about a second before the first frame.
static OPENING_FILES: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The inputs carry GTK objects (not `Send`), so the slot is thread-local
    /// instead of a `MessageBroker` static.
    pub(super) static SHELL_INPUT: ShellInputSlot<relm4::Sender<VideoShellInput>> =
        const { ShellInputSlot::new() };
}

/// Deliver a message to the open shell from the main thread (used by the
/// application `open` handler). No-op when no shell is open.
pub fn send_to_shell(message: VideoShellInput) {
    if let Some(sender) = shell_input_sender() {
        let _ = sender.send(message);
    }
}

/// Tell the shell about to be created that files are on their way. A shell
/// already running keeps its screen: its files replace the playing ones.
pub fn mark_opening_files() {
    if shell_input_sender().is_none() {
        OPENING_FILES.store(true, Ordering::Relaxed);
    }
}

pub(super) fn take_opening_files() -> bool {
    OPENING_FILES.swap(false, Ordering::Relaxed)
}

pub(super) fn shell_input_sender() -> Option<relm4::Sender<VideoShellInput>> {
    SHELL_INPUT.with(ShellInputSlot::sender)
}
