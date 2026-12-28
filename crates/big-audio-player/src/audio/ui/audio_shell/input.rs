use super::*;
use big_media_runtime::app::ShellInputSlot;

/// Messages into the shell. Almost all are child-panel `Output`s forwarded by
/// the Controllers' `forward` maps.
#[derive(Debug)]
pub enum AudioShellInput {
    /// The library database opened and the saved queue was read, or the
    /// database could not be opened for the reason given.
    QueueRestored(Result<super::queue_persistence::RestoredQueue, String>),
    /// The person gave up the saved queue that could not be read.
    StartNewQueue,
    /// The library's records of songs queued before a scan found them.
    QueuedSongsImported(Vec<Track>),
    /// The library no longer holds the records with these ids.
    RecordsRemoved(std::collections::HashSet<i64>),
    RetryQueueSave,
    /// The library id (0 for an external file) and path of each file deleted or
    /// trashed off the main loop.
    TracksDeletedFromStorage(Vec<(i64, String)>),
    /// An intent emitted by the library panel.
    Library(LibraryPanelOutput),
    /// An intent emitted by the queue panel.
    Playlist(PlaylistPanelOutput),
    /// An mpv backend event (position, EOF, pause, …) from the player loop.
    Player(PlayerEvent),
    /// An intent emitted by the playback bar (transport controls).
    Playback(AudioPlaybackBarOutput),
    /// The noise reduction's model, mono or voice-only setting changed.
    NoiseSettingsChanged,
    /// An intent emitted by the visual trim bar.
    Trim(TrimBarOutput),
    /// An intent emitted by the files browser.
    Files(FileBrowserOutput),
    /// An intent emitted by the radio panel.
    Radio(RadioPanelOutput),
    /// The icon of the station streaming from `url` was fetched.
    StationIconLoaded {
        url: String,
        icon: gtk::gdk::Texture,
    },
    /// Recording directory prepared off the GTK thread; stale requests are ignored.
    RadioRecordingPrepared {
        generation: u64,
        source: String,
        path: PathBuf,
        result: Result<(), String>,
    },
    /// mpv never opened the file it was to record to.
    RadioRecordingFailed {
        generation: u64,
    },
    /// Time for another try at the radio station that dropped; stale when the
    /// station or the transport changed since.
    RadioReconnect {
        generation: u64,
    },
    /// An intent emitted by the lyrics panel (expand toggle).
    Lyrics(LyricsPanelOutput),
    /// Lyrics resolved for a track (async fetch); `gen` guards against a stale
    /// result from a track the user already skipped past.
    LyricsResolved {
        /// Track generation this fetch was started for.
        r#gen: u64,
        /// Plain-text lyrics, or `None` if not found.
        text: Option<String>,
    },
    /// An intent emitted by the podcast panel (load feed / notify).
    Podcast(PodcastPanelOutput),
    /// A podcast feed fetched (async) → enter podcast mode, queue episodes, play.
    PodcastFeedResolved {
        /// The `podcast_feed_request` it answers.
        request: u64,
        /// The feed, or why none was loaded.
        feed: Result<PodcastFeed, FeedError>,
    },
    /// The visible view-stack tab changed → enter/leave podcast mode.
    ViewTabChanged(String),
    /// Saved radio stations resolved (async DB result) → push to the radio panel.
    RadioStationsResolved(Vec<RadioStation>),
    /// The folder a person chose was added to the watched ones, or could not be.
    FolderWatched {
        /// Folder path.
        folder: String,
        /// Whether the library holds it.
        saved: bool,
    },
    /// A bounded, cancellable import finished (earlier commits are preserved).
    LibraryScanFinished(Arc<library_scan_engine::ScanControl>),
    /// Dropped/opened paths resolved to tracks (async DB result) → insert
    /// into the queue at `insert_pos`.
    DroppedResolved {
        /// Queue index to insert at.
        insert_pos: usize,
        /// Library tracks, and external tracks for audio files outside it.
        tracks: Vec<Track>,
    },
    /// Browse-tree nodes resolved to their tracks (async DB result) → append to
    /// the queue and start playback when idle, or at once with `play_now`.
    NodeTracksResolved {
        tracks: Vec<Track>,
        play_now: bool,
    },
    /// Rebuild the library tree from the current grouping/filter/age (boot +
    /// after a grouping/search/age change).
    RebuildLibraryTree,
    /// The first-run look for the music folder ended: the folder and its
    /// count of audio files, `None` when it holds none or does not exist.
    MusicFolderRead(Option<crate::audio::ui::playlist_panel::FoundMusic>),
    LibraryTreeFailed {
        generation: u64,
    },
    /// The rebuilt library tree (async DB result) → push to the library panel.
    LibraryTreeResolved {
        /// Current search/grouping/age generation.
        generation: u64,
        /// Snapshot built off the main thread.
        data: LibraryTreeSnapshot,
        /// The library holds tracks, whatever the search and age filters hide.
        has_items: bool,
    },
    /// Work on the playlists ended: reload them and say this, or clear what
    /// the last one said.
    PlaylistChanged(Option<String>),
    /// The playlist picker could not read its data.
    PlaylistReadFailed,
    /// Edited tags were written to the file and the library: what the file
    /// holds now.
    TagsWritten(Box<Track>),
    /// MusicBrainz metadata resolved for the currently open tag editor.
    MusicBrainzLookupResolved {
        /// Track DB id the lookup was requested for.
        track_id: i64,
        /// The fields found, `None` without a confident match.
        found: big_media_runtime::Result<Option<crate::library::musicbrainz::MbMetadata>>,
    },
    /// Imported playlist file parsed to paths → resolve + append to the queue.
    ImportPaths(Vec<String>),
    /// Files opened from the desktop / CLI (app `open` handler): expand
    /// playlists, append as external tracks, and play from the first.
    OpenPaths(Vec<String>),
    OpenPathsResolved {
        generation: u64,
        items: Vec<PlaylistItem>,
        failed: bool,
        /// A playlist address among them gave no list.
        unreachable: bool,
        /// A playlist among them was cut at its entry cap.
        truncated: bool,
        /// Playlist entries left out because the player does not open them.
        skipped: usize,
    },
    ExternalMetadataResolved(Vec<Track>),
    /// Open the equalizer dialog (main menu).
    ShowEqualizer,
    /// Resolve watched music folders, then open the folder manager.
    ShowManageFolders,
    /// Watched music folders resolved → push into the library dialog.
    ManageFoldersResolved(Vec<WatchFolder>),
    /// Open the "Play on a TV" picker (main menu).
    ShowCast,
    /// BigNetScreen reported a change (session, position, receivers).
    TvChanged,
    /// A button of the TV strip.
    Tv(big_media_runtime::cast::tv::TvCardAction),
    /// An Appearance preference changed: apply the palette and re-evaluate the
    /// album-art background.
    AppearanceChanged,
    /// Open the playlist library dialog (main menu): resolves + presents.
    ShowManagePlaylists,
    /// Custom playlists resolved → push into the playlist library dialog.
    ManagePlaylistsResolved(Vec<(i64, String, i64, f64)>),
    /// An action intent from the playlist library dialog.
    PlaylistLibraryDialog(crate::audio::ui::playlist_library_dialog::PlaylistLibraryDialogOutput),
    /// A saved playlist's tracks resolved → replace the queue and play.
    PlaylistTracksForQueue(Vec<Track>),
    /// An imported playlist file was chosen → parse + save as a new playlist.
    ImportPlaylistFile {
        /// Absolute path to the `.m3u`/`.pls` file.
        path: PathBuf,
        /// Suggested playlist name (file stem).
        name: String,
    },
    /// A folder was chosen for batch import → parse every playlist file in it.
    ImportPlaylistFolder(PathBuf),
    /// Open the sleep-timer dialog (main menu).
    ShowSleepTimer,
    /// Open preferences bound to this shell's actual playback engine.
    ShowPreferences,
    /// Apply the persisted taskbar-progress choice without a restart.
    TaskbarProgressChanged(bool),
    /// Show or remove the tray icon, as Preferences now says.
    TrayIconChanged(bool),
    /// The Maximum Volume preference changed: the volume slider follows it.
    VolumeMaxChanged,
    /// A click on the tray icon or its menu.
    Tray(big_media_app::tray::TrayCommand),
    /// Arm the sleep timer for `minutes`, then perform `action` on expiry.
    SleepTimerStart {
        /// Countdown length in minutes.
        minutes: u32,
        /// `"pause"` | `"quit"` | `"suspend"` | `"poweroff"`.
        action: String,
    },
    /// Cancel an armed sleep timer.
    SleepTimerCancel,
    /// One-second sleep-timer countdown tick.
    SleepTick,
    /// Tell the person something. Used by workers that must report a failure
    /// without leaving the previous result on screen as if it had succeeded.
    Notify(String),
    /// Undo the last queue edit (Ctrl+Z).
    Undo,
    /// Redo the last undone queue edit (Ctrl+Shift+Z / Ctrl+Y).
    Redo,
    /// Toggle shuffle from a keyboard/action shortcut.
    ToggleShuffleShortcut,
    /// Go to the next way of repeating from a keyboard/action shortcut.
    CycleRepeatShortcut,
    /// Keyboard: scroll the queue to the playing track.
    ScrollToPlaying,
    /// Keyboard: select every track of the queue.
    SelectAllInQueue,
    /// Keyboard: move the queue's selected songs one place.
    MoveSelectedInQueue {
        /// Towards the end of the queue.
        down: bool,
    },
    /// Keyboard seek by this many seconds from the current position.
    SeekBy(f64),
    /// Typed MPRIS command, with track identity preserved across thread dispatch.
    MprisCommand(MprisCommand),
    /// Album art resolved, decoded and cached for MPRIS off the main thread;
    /// `gen` guards against a stale result → blur bg, card and `artUrl`.
    ArtResolved {
        /// Track generation this fetch was started for.
        r#gen: u64,
        /// The track's art, or `None` when it has none.
        art: Option<super::metadata::ResolvedArt>,
    },
    /// Existing playlists resolved for the add-to-playlist picker (async DB
    /// result) → open the picker in the library panel.
    AddToPlaylistResolved {
        /// DB ids of the tracks to add.
        track_ids: Vec<i64>,
        /// `(id, name)` of existing playlists.
        playlists: Vec<(i64, String)>,
    },
    /// Open the current track in the audio converter.
    ConvertTrack,
    /// Enter visual Trim & Export mode for the current track.
    ShowTrimExport,
}

thread_local! {
    /// The inputs carry GTK objects (not `Send`), so the slot is thread-local
    /// instead of a `MessageBroker` static.
    pub(super) static SHELL_INPUT: ShellInputSlot<relm4::Sender<AudioShellInput>> =
        const { ShellInputSlot::new() };
}

/// Deliver a message to the open shell from the main thread (used by the
/// application `open` handler). No-op when no shell is open.
pub fn send_to_shell(message: AudioShellInput) {
    if let Some(sender) = SHELL_INPUT.with(ShellInputSlot::sender) {
        let _ = sender.send(message);
    }
}
