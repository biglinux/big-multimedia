//! The messages the audio player's window answers; `update.rs` has the answer
//! to each.

use big_media_runtime::app::ShellInputSlot;

use super::*;

/// What the window is asked to do and told about. Most of these are the
/// `Output` of a panel, and the others the answer of a worker thread.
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
    /// From the library.
    Library(LibraryPanelOutput),
    /// From the queue.
    Playlist(QueuePanelOutput),
    /// From mpv: the position, the end of a song, a pause.
    Player(PlayerEvent),
    /// From the playback bar.
    Playback(AudioPlaybackBarOutput),
    /// The noise reduction's model, mono or voice-only setting changed.
    NoiseSettingsChanged,
    /// From the bar that marks stretches of the song.
    Trim(TrimBarOutput),
    /// From the folder browser.
    Files(FileBrowserOutput),
    /// From the radio tab.
    Radio(RadioPanelOutput),
    /// The icon of the station streaming from `url` was fetched.
    StationIconLoaded {
        url: String,
        icon: gtk::gdk::Texture,
    },
    /// The folder of a recording is ready. The answer to an older request is
    /// dropped.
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
    /// From the lyrics panel.
    Lyrics(LyricsPanelOutput),
    /// The lyrics of a song were looked for.
    LyricsResolved {
        /// Track generation this fetch was started for.
        r#gen: u64,
        /// Plain-text lyrics, or `None` if not found.
        text: Option<String>,
    },
    /// From the podcasts tab.
    Podcast(PodcastPanelOutput),
    /// The episodes of a podcast arrived: they become the queue.
    PodcastFeedResolved {
        /// The `podcast_feed_request` it answers.
        request: u64,
        /// The feed, or why none was loaded.
        feed: Result<PodcastFeed, FeedError>,
    },
    /// Another tab shows: the podcast queue comes with its tab.
    ViewTabChanged(String),
    /// The saved radio stations were read.
    RadioStationsResolved(Vec<RadioStation>),
    /// The folder a person chose was added to the watched ones, or could not be.
    FolderWatched {
        /// Folder path.
        folder: String,
        /// Whether the library holds it.
        saved: bool,
    },
    /// A scan of the music folders ended. The songs it added before a failure
    /// stay.
    LibraryScanFinished(Arc<library_scan_engine::ScanControl>),
    /// The songs of dropped or opened files, for the queue at `insert_pos`.
    DroppedResolved {
        /// Queue index to insert at.
        insert_pos: usize,
        /// Library tracks, and external tracks for audio files outside it.
        tracks: Vec<Track>,
    },
    /// The songs of the rows chosen in the library, for the end of the queue.
    /// They play when nothing does, or at once with `play_now`.
    NodeTracksResolved {
        tracks: Vec<Track>,
        play_now: bool,
    },
    /// Read the library again for the tree, under the grouping, age and search
    /// now set.
    RebuildLibraryTree,
    /// The first-run look for the music folder ended: the folder and its
    /// count of audio files, `None` when it holds none or does not exist.
    MusicFolderRead(Option<crate::audio::ui::queue_panel::FoundMusic>),
    LibraryTreeFailed {
        generation: u64,
    },
    /// The library was read for the tree.
    LibraryTreeResolved {
        /// The `LibraryGeneration` number of the
        /// read.
        generation: u64,
        /// The rows of the tree.
        data: LibraryTreeSnapshot,
        /// The library holds tracks, whatever the search and age filters hide.
        has_items: bool,
    },
    /// Save the queue as a new playlist of this name.
    SaveQueueAs(String),
    /// Work on the playlists ended: reload them and say this, or clear what
    /// the last one said.
    PlaylistChanged(Option<String>),
    /// The playlist picker could not read its data.
    PlaylistReadFailed,
    /// Edited tags were written to the file and the library: what the file
    /// holds now.
    TagsWritten(Box<Track>),
    /// MusicBrainz answered for the song open in the tag editor.
    MusicBrainzLookupResolved {
        /// Track DB id the lookup was requested for.
        track_id: i64,
        /// The fields found, `None` without a confident match.
        found: big_media_data::Result<Option<big_media_data::library::musicbrainz::MbMetadata>>,
    },
    /// Files opened from the desktop or the command line, with their playlists
    /// already read: they join the queue and the first plays.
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
    /// Read the music folders, then show their dialog.
    ShowManageFolders,
    /// The music folders were read, for their dialog.
    ManageFoldersResolved(Vec<WatchFolder>),
    /// Open the "Listen on a TV" picker (main menu).
    ShowCast,
    /// BigNetScreen reported a change (session, position, receivers).
    TvChanged,
    /// A button of the TV strip.
    Tv(big_media_runtime::cast::tv::TvCardAction),
    /// An Appearance preference changed: apply the palette and re-evaluate the
    /// album-art background.
    AppearanceChanged,
    /// Read the playlists, then show the Playlists dialog.
    ShowManagePlaylists,
    /// The playlists were read, for their dialog.
    ManagePlaylistsResolved(Vec<(i64, String, i64, f64)>),
    /// From the Playlists dialog.
    PlaylistLibraryDialog(crate::audio::ui::playlist_library_dialog::PlaylistLibraryDialogOutput),
    /// The songs of a saved playlist, which take the place of the queue and
    /// play.
    PlaylistTracksForQueue(Vec<Track>),
    /// A playlist file was chosen, to become a new playlist.
    ImportPlaylistFile {
        /// Absolute path to the `.m3u`/`.pls` file.
        path: PathBuf,
        /// Suggested playlist name (file stem).
        name: String,
    },
    /// A folder was chosen, whose playlist files become playlists.
    ImportPlaylistFolder(PathBuf),
    /// Open the sleep-timer dialog (main menu).
    ShowSleepTimer,
    /// Open the Settings window.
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
    /// Undo the last change of the queue.
    Undo,
    /// Redo what was undone.
    Redo,
    /// Turn shuffle on or off.
    ToggleShuffleShortcut,
    /// Go to the next way of repeating.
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
    /// From the desktop's media controls, with the song it was meant for.
    MprisCommand(MprisCommand),
    /// The cover of a song was read, for the background, the card and the
    /// desktop's media controls.
    ArtResolved {
        /// Track generation this fetch was started for.
        r#gen: u64,
        /// The track's art, or `None` when it has none.
        art: Option<super::metadata::ResolvedArt>,
    },
    /// The playlists were read, for the "Add to Playlist" menu.
    AddToPlaylistResolved {
        /// DB ids of the tracks to add.
        track_ids: Vec<i64>,
        /// `(id, name)` of existing playlists.
        playlists: Vec<(i64, String)>,
    },
    /// Open the current track in the audio converter.
    ConvertTrack,
    /// Mark stretches of the song that plays.
    ShowTrimExport,
}

thread_local! {
    /// Kept per thread because the messages hold GTK objects, which a
    /// `MessageBroker` in a static may not.
    pub(super) static SHELL_INPUT: ShellInputSlot<relm4::Sender<AudioShellInput>> =
        const { ShellInputSlot::new() };
}

/// Send a message to the open window, if there is one. `app.rs` does it with
/// files opened from the desktop.
pub fn send_to_shell(message: AudioShellInput) {
    if let Some(sender) = SHELL_INPUT.with(ShellInputSlot::sender) {
        let _ = sender.send(message);
    }
}
