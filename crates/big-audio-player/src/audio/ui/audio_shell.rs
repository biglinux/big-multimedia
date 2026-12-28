//! Relm4 root component for the audio player.
//!
//! `AudioShell` owns the engine-side state, database handles, queue, and child
//! panel controllers. Child panels emit typed outputs; the shell resolves them
//! into queue, engine, persistence, and dialog work, then pushes state back into
//! panels as typed inputs.

mod chrome;
mod component;
mod engine;
mod export;
mod input;
mod keyboard;
mod library_generation;
mod library_store;
use library_generation::LibraryGeneration;
mod metadata;
mod mpris;
mod panel_intents;
mod playback;
mod playlist_library_dialog_actions;
mod queue_persistence;
mod queue_state;
mod song_mix;
mod sources;
mod tray;
mod tv;
mod update;

#[cfg(test)]
mod journey_tests;

/// The player opens the library and settings its home holds, and saves them.
#[cfg(test)]
fn assert_isolated_home() {
    assert_eq!(
        std::env::var("BIG_MEDIA_TEST_HOME_ISOLATED").as_deref(),
        Ok("1")
    );
}

pub use input::{AudioShellInput, send_to_shell};
pub(crate) use keyboard::shortcut_message;
pub(crate) use tray::close_hides_window;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};

use crate::audio::library_grouping::{AgeFilter, LibraryGrouping};
use crate::audio::library_query;
use crate::audio::library_scan_engine;
use crate::audio::lyrics_fetch_engine;
use crate::audio::mpris_state::{SharedMprisState, save_mpris_art};
use crate::audio::queue_undo::QueueHistory;
use crate::audio::ui::library_panel::{LibraryPanel, LibraryPanelInput, LibraryPanelOutput};
use crate::audio::ui::library_tree::{LibraryTreeSelection, LibraryTreeSnapshot};
use crate::audio::ui::playlist_library_dialog::{
    PlaylistLibraryDialog, PlaylistLibraryDialogInput, PlaylistLibraryDialogOutput, SmartPlaylist,
    prompt_playlist_name, save_queue_prompt_spec,
};
use crate::audio::ui::playlist_panel::{
    PlaylistPanel, PlaylistPanelInit, PlaylistPanelInput, PlaylistPanelOutput, QUEUE_LIST_CLASS,
};
use crate::db::models::{RadioStation, Track, WatchFolder};
use crate::db::queries_advanced::{TrackMetadataUpdate, update_track_metadata};
use crate::db::{self, DbHandle, queries};
use crate::i18n::{i18n, ni18n};
use crate::library::podcast::{FeedError, PodcastFeed};
use crate::library::tags::TagField;
use crate::media::iptv::left_out_notice;
use crate::media::playlist::PlaylistItem;
use crate::player::mpv_backend::{
    AudioCacheProfile, EndReason, MpvBackend, PlayerEvent, TargetSource,
};
use crate::player::queue::{PlayQueue, RepeatMode};
use crate::settings::{Settings, keys};
use big_gtk_kit::file_dialog::{self, FileRequest};
use big_media_app::mpris::{
    CommandCallback, Mpris, MprisCommand, PlaybackStatus, PlayerState, StateCallback,
};
use big_media_components::key_answer::KeyAnswer;
use big_media_components::media::file_metadata_dialog::{
    BigMediaFileMetadataDialogLabels, BigMediaFileMetadataDialogSpec, BigMediaFileReport,
    show_media_file_metadata_dialog,
};
use big_media_components::media::files::PLAYLIST_EXTENSIONS;
use big_media_components::playback::audio_transport::{
    BigAudioTransportLabels, BigAudioTransportSpec,
};
use big_media_components::player_chrome::spawn_blocking_result;
use big_media_components::time;
use big_media_engines::url::{ListOrigin, is_stream_uri};
use big_media_runtime::db_query::spawn_db_query;
use big_player_ui::download::filename_from_url;
use big_player_ui::download_panel::{DownloadQueueInput, DownloadQueuePanel};
use big_player_ui::file_browser::{FileBrowser, FileBrowserConfig, FileBrowserOutput};
use big_player_ui::lyrics_panel::{LyricsPanel, LyricsPanelInput, LyricsPanelOutput, LyricsState};
use big_player_ui::playback_bar::{
    AudioPlaybackBar, AudioPlaybackBarInit, AudioPlaybackBarInput, AudioPlaybackBarOutput,
};
use big_player_ui::podcast_panel::{PodcastPanel, PodcastPanelInput, PodcastPanelOutput};
use big_player_ui::radio_panel::{RadioPanel, RadioPanelInput, RadioPanelOutput};
use big_player_ui::trim_bar::{TrimBar, TrimBarInit, TrimBarInput, TrimBarOutput};
use big_relm4_components::feedback::announce::announce_from_window;

/// Relm4 root component: the audio window + its child component tree + the
/// shell-owned play queue.
pub struct AudioShell {
    library: Controller<LibraryPanel>,
    /// Playlist library dialog (save/load/rename/export/import/delete).
    playlist_library_dialog: Controller<PlaylistLibraryDialog>,
    playlist: Controller<PlaylistPanel>,
    /// Bottom transport bar (play/seek/volume/repeat/shuffle).
    playback_bar: Controller<AudioPlaybackBar>,
    /// This player's line to BigNetScreen: TV dialog, strip and controls.
    tv: std::rc::Rc<big_media_runtime::cast::tv::TvLink>,
    /// Above the transport while a TV plays this player's session.
    tv_card: big_media_runtime::cast::tv::TvCard,
    tv_session: big_media_runtime::cast::tv::TvSession,
    /// Visual trim controls shown above the bottom transport in trim mode.
    trim: Controller<TrimBar>,
    /// Files browser tab, held for its lifetime (Output forwarding); the shell
    /// sends it no inputs, so it is never read after construction.
    _files: Controller<FileBrowser>,
    /// Radio tab.
    radio: Controller<RadioPanel>,
    /// Lyrics panel; shares the Queue tab's vertical space with the playlist.
    lyrics: Controller<LyricsPanel>,
    /// Vertical split holding the lyrics panel (start) over the queue's list (end);
    /// the shell drives its position on show/expand.
    lyrics_paned: gtk::Paned,
    /// Whether the lyrics panel is shown (gates the on-demand fetch).
    lyrics_visible: bool,
    /// Slide-up download-queue panel (podcast episode downloads); self-driven
    /// once fed an `Enqueue`.
    downloads: Controller<DownloadQueuePanel>,
    /// Podcast tab (subscriptions + search); self-renders + emits `LoadFeed`,
    /// and is told the title of each feed the shell loads.
    podcast: Controller<PodcastPanel>,
    /// Messages for the person, in a row above the transport.
    notice: big_media_components::surface::MediaNotice,
    /// Whether the queue currently holds podcast episodes (suppresses the music
    /// queue + toggles the stash/restore on tab switches).
    podcast_mode: bool,
    /// The latest feed asked for; an older fetch that lands later is dropped.
    podcast_feed_request: u64,
    /// Music queue stashed on entering podcast mode (tracks + current index).
    saved_music_queue: Option<(Vec<Track>, Option<usize>)>,
    /// Podcast queue stashed on leaving the podcast tab (restored on return).
    saved_podcast_queue: Option<(Vec<Track>, Option<usize>)>,
    /// Set while the loaded track is not the queue's current entry.
    beside_queue: Option<queue_state::BesideQueue>,
    queue: PlayQueue,
    /// Moves by the keyboard the queue includes, as the queue panel counts them.
    queue_moves: u64,
    queue_persistence: queue_persistence::QueuePersistence,
    /// Set by the first `QueueRestored`, which also brings the database handles.
    queue_ready: bool,
    pending_opens: std::collections::VecDeque<Vec<String>>,
    open_generation: u64,
    /// Undo and redo of the person's edits, apart for each queue.
    music_history: QueueHistory,
    podcast_history: QueueHistory,
    /// Bumped on every track load; async art/lyrics results carry the
    /// generation they were fetched for and are dropped if it has advanced
    /// (the user skipped to another track before the fetch returned).
    now_playing_gen: u64,
    /// Sidebar-bottom now-playing card (hidden until playback): box + art +
    /// title/artist/album labels.
    np_box: gtk::Box,
    np_art: gtk::Image,
    np_title: gtk::Label,
    np_artist: gtk::Label,
    np_album: gtk::Label,
    /// Whether voice-enhancement (noise reduction) is active (NR pipeline toggle
    /// crosses on this).
    voice_active: std::rc::Rc<big_media_runtime::audio_effects::VoiceStrength>,
    /// Name of the currently-playing radio station (for recording filenames).
    radio_station_name: String,
    /// The song the station says it plays; empty when it says none.
    radio_song: String,
    /// The speed the person chose; a station plays at 1× and files at this.
    chosen_speed: f64,
    /// The playback bar's status line. While it says something the bar shows,
    /// with nothing to play too.
    bar_status: std::cell::RefCell<String>,
    key_answer: KeyAnswer,
    /// The playing station's icon once fetched; the radio icon stands in.
    radio_station_icon: Option<gtk::gdk::Texture>,
    /// Destination of the in-progress radio recording (None = not recording),
    /// shared with the window's end.
    recording_path: Rc<RefCell<Option<PathBuf>>>,
    recording_generation: u64,
    radio_retry: sources::RadioRetry,
    /// MPRIS2 D-Bus service, inactive if the session bus is unavailable.
    mpris: Mpris,
    /// Playback-state snapshot read by the MPRIS `StateCallback` (D-Bus thread).
    mpris_state: Arc<SharedMprisState>,
    /// System tray icon (None while the setting is off).
    tray: Option<big_media_app::tray::Tray>,
    /// Duration of the loaded track (seek-percent → seconds conversion).
    duration_secs: f64,
    /// Whether the loaded song has counted as a play yet.
    play_count: engine::PlayCount,
    /// Whether visual trim mode is active.
    trim_active: bool,
    /// Sorted display ranges currently selected in trim mode.
    trim_ranges: Vec<(f64, f64)>,
    /// Whether playback should skip/loop through only selected cuts.
    trim_play_selection: bool,
    /// Audio playback backend (system libmpv). Built once at init; `None` only
    /// if the engine failed to initialize.
    mpv: Option<Arc<MpvBackend>>,
    /// Why the engine failed to start, said again whenever something is asked
    /// to play; set exactly when `mpv` is `None`.
    engine_failure: Option<String>,
    shutdown_handler: Option<(glib::WeakRef<gio::Application>, glib::SignalHandlerId)>,
    _shell_input: big_media_runtime::app::ShellInputRegistration<relm4::Sender<AudioShellInput>>,
    /// Writer DB handle (queue persistence, ratings, playlists, deletes); read
    /// through [`Self::writer`], which explains its absence.
    db: Option<DbHandle>,
    /// Read-only DB handle (library/detail queries; avoids writer contention).
    db_read: Option<DbHandle>,
    /// Persisted settings (audio config, column widths).
    settings: Settings,
    /// Saves the volume once it stays put, not on every slider step.
    volume_save: big_gtk_kit::timer::OnceTimer,
    sleep_timer: big_media_runtime::sleep_timer::SleepTimer,
    /// Current library grouping preset (drives tree + node resolution).
    library_grouping: LibraryGrouping,
    /// Current library search filter text.
    library_filter: String,
    /// Current age-filter dropdown index.
    library_age: u32,
    /// Discards superseded library queries before work and before presentation.
    library_generation: LibraryGeneration,
    /// The sidebar's pages (Music, Files, Radio, Podcasts); its tab buttons
    /// follow the page shown.
    view_stack: gtk::Stack,
    /// The first-run look for the music folder ran in this session.
    music_folder_read: bool,
    /// At most one import owned by this shell; dropping the shell cancels it.
    scan_slot: library_scan_engine::ScanSlot,
    /// Folders added while a scan ran, scanned when it ends.
    folders_waiting: Vec<String>,
    library_queries: library_generation::LatestMailbox<library_store::TreeRequest>,
    /// Path of the loaded track (empty = nothing loaded).
    current_file: String,
    /// The current cover decoded at 16 px, kept so the blurred background can be
    /// toggled on/off (Appearance setting) without re-resolving the art.
    last_blur_art: Option<gtk::gdk::Texture>,
    /// The palette and the high-contrast sheet the Appearance preferences write.
    theme_slot: big_media_widgets::theme::CssSlot,
    high_contrast_slot: big_media_widgets::theme::CssSlot,
    /// Whether playback is active (drives play-if-idle on enqueue).
    is_playing: bool,
    /// What the transport shows, from mpv or from the TV that has it.
    transport_paused: std::cell::Cell<bool>,
    /// Whether the current playback is a radio stream (suppresses queue
    /// auto-advance on end-of-file).
    is_stream: bool,
    /// The person asked for the next song, which the loaded one ends in.
    skip_mixes: bool,
    /// Queue tracks that failed to open in a row; bounds skipping past them.
    failed_loads: usize,
    /// Active saved-playlist name (empty = ad-hoc queue); shown in the queue
    /// toolbar header. Set when a saved playlist is loaded (later commit).
    current_playlist_name: String,
}

impl Drop for AudioShell {
    fn drop(&mut self) {
        if let Some((app, handler)) = self.shutdown_handler.take()
            && let Some(app) = app.upgrade()
        {
            app.disconnect(handler);
        }
    }
}
