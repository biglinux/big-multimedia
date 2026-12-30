//! Reset: the player closes, forgets what the person chose and opens again,
//! as on its first run when they chose everything. The restarted process
//! deletes before it reads anything, because the closing one still has
//! workers that write settings, the library and recent files after its window
//! is gone.

use std::ffi::{OsStr, OsString};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};

use gtk::glib;

use big_media_data::config::audio::{CONFIG_DIR, WATCH_LATER_RELATIVE};
use big_media_data::db::forget::LibraryParts;
use big_media_data::i18n::i18n;

/// Application action that closes the player to reset what its string
/// parameter names. Only the standalone player has it: inside a host
/// application a restart would restart the host.
pub(crate) const RESET_ACTION: &str = "reset-audio-player";

/// Set on the restarted player to what it forgets before it starts.
const RESTART_MARKER: &str = "BIG_AUDIO_PLAYER_RESET";

/// The marker's value for everything the player stored, caches included.
const EVERYTHING: &str = "everything";

/// A reset this process ran at startup left something it was asked to delete.
static INCOMPLETE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the reset run at startup left something behind, for the window to
/// say so.
pub(crate) fn incomplete() -> bool {
    INCOMPLETE.load(std::sync::atomic::Ordering::Relaxed)
}

/// A kind of stored state the person can choose to reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResetPart {
    Settings,
    Library,
    Playlists,
    Stations,
    Podcasts,
    Queue,
    History,
}

impl ResetPart {
    const ALL: [Self; 7] = [
        Self::Settings,
        Self::Library,
        Self::Playlists,
        Self::Stations,
        Self::Podcasts,
        Self::Queue,
        Self::History,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::Settings => "settings",
            Self::Library => "library",
            Self::Playlists => "playlists",
            Self::Stations => "stations",
            Self::Podcasts => "podcasts",
            Self::Queue => "queue",
            Self::History => "history",
        }
    }

    pub(crate) fn title(self) -> String {
        match self {
            Self::Settings => i18n("Settings"),
            Self::Library => i18n("Music Folders and Library"),
            Self::Playlists => i18n("Playlists"),
            Self::Stations => i18n("Saved Stations"),
            Self::Podcasts => i18n("Podcast Subscriptions"),
            Self::Queue => i18n("Queue"),
            Self::History => i18n("History"),
        }
    }

    pub(crate) fn subtitle(self) -> String {
        match self {
            Self::Settings => i18n("Volume, equalizer, appearance and keyboard shortcuts"),
            Self::Library => {
                i18n("The folders you chose and their songs, with ratings and play counts")
            }
            Self::Playlists => i18n("Yours and the smart ones"),
            Self::Stations => i18n("Stations saved from Radio"),
            Self::Podcasts => i18n("Podcasts you follow"),
            Self::Queue => i18n("Songs and episodes waiting to play"),
            Self::History => i18n("Recent files, play counts and where each song stopped"),
        }
    }
}

/// What the restarted player forgets.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ResetChoice {
    /// All it stored: the player opens as on its first run.
    Everything,
    Parts(Vec<ResetPart>),
}

impl ResetChoice {
    /// The choice of `chosen` out of the `stored` parts.
    pub(crate) fn for_chosen(chosen: Vec<ResetPart>, stored: &[ResetPart]) -> Self {
        if stored.iter().all(|part| chosen.contains(part)) {
            Self::Everything
        } else {
            Self::Parts(chosen)
        }
    }

    /// The [`RESET_ACTION`] parameter and the restart marker's value.
    pub(crate) fn to_parameter(&self) -> String {
        match self {
            Self::Everything => EVERYTHING.to_owned(),
            Self::Parts(parts) => parts
                .iter()
                .map(|part| part.id())
                .collect::<Vec<_>>()
                .join(","),
        }
    }

    /// `None` for a value [`Self::to_parameter`] does not make.
    pub(crate) fn from_parameter(value: &str) -> Option<Self> {
        if value == EVERYTHING {
            return Some(Self::Everything);
        }
        let mut parts = Vec::new();
        for id in value.split(',') {
            parts.push(*ResetPart::ALL.iter().find(|part| part.id() == id)?);
        }
        Some(Self::Parts(parts))
    }
}

/// The parts that hold something, in the order the dialog lists them.
/// Blocking: reads the library and the podcast and recent lists.
pub(crate) fn stored_parts() -> Vec<ResetPart> {
    let library = stored_library_parts();
    let settings =
        big_media_data::settings::Settings::file_path(CONFIG_DIR).is_some_and(|p| p.exists());
    let podcasts = match big_media_data::library::podcast::load_subscriptions() {
        Ok(subscriptions) => !subscriptions.urls.is_empty(),
        Err(error) => {
            log::warn!("reset: podcast subscriptions unreadable, offered anyway: {error}");
            true
        }
    };
    let positions = big_os_kit::settings::data_home_checked()
        .is_some_and(|data| has_entries(&data.join(WATCH_LATER_RELATIVE)));
    let history = library.play_history
        || positions
        || !big_media_runtime::recent::load_recent_for("audio").is_empty();
    ResetPart::ALL
        .into_iter()
        .filter(|part| match part {
            ResetPart::Settings => settings,
            ResetPart::Library => library.library,
            ResetPart::Playlists => library.playlists,
            ResetPart::Stations => library.stations,
            ResetPart::Podcasts => podcasts,
            ResetPart::Queue => library.queue,
            ResetPart::History => history,
        })
        .collect()
}

/// A library that cannot be read is offered whole: forgetting an empty kind
/// does no harm, hiding a full one would.
fn stored_library_parts() -> LibraryParts {
    let unreadable = LibraryParts {
        library: true,
        playlists: true,
        stations: true,
        queue: true,
        play_history: true,
    };
    let Ok(path) = big_media_data::db::db_path() else {
        return LibraryParts::default();
    };
    if !path.exists() {
        return LibraryParts::default();
    }
    let contents = big_media_data::db::open_read_connection().and_then(|db| {
        let conn = db
            .lock()
            .map_err(|_| std::io::Error::other("library lock poisoned"))?;
        big_media_data::db::forget::library_contents(&conn)
    });
    contents.unwrap_or_else(|error| {
        log::warn!("reset: library unreadable, offered whole: {error}");
        unreadable
    })
}

fn has_entries(folder: &Path) -> bool {
    std::fs::read_dir(folder).is_ok_and(|mut entries| entries.next().is_some())
}

/// What [`restart`] asked this process to forget, for [`forget_marked`].
/// Clears the marker, so programs the player opens do not inherit it.
pub(crate) fn take_restart_marker() -> Option<OsString> {
    let value = std::env::var_os(RESTART_MARKER)?;
    // SAFETY: `run` calls this first in main(), before any other thread starts.
    unsafe {
        std::env::remove_var(RESTART_MARKER);
    }
    Some(value)
}

/// Delete what the restart marker's `value` names. What cannot be deleted is
/// logged, [`incomplete`] reports it, and the rest still goes.
pub(crate) fn forget_marked(value: &OsStr) {
    let complete = if let Some(choice) = value.to_str().and_then(ResetChoice::from_parameter) {
        forget(&choice)
    } else {
        log::error!("reset: {RESTART_MARKER} names nothing to forget: {value:?}");
        false
    };
    INCOMPLETE.store(!complete, std::sync::atomic::Ordering::Relaxed);
}

/// True when everything `choice` names is gone.
fn forget(choice: &ResetChoice) -> bool {
    let parts = match choice {
        ResetChoice::Everything => return forget_everything(),
        ResetChoice::Parts(parts) => parts,
    };
    let mut complete = true;
    let library = LibraryParts {
        library: parts.contains(&ResetPart::Library),
        playlists: parts.contains(&ResetPart::Playlists),
        stations: parts.contains(&ResetPart::Stations),
        queue: parts.contains(&ResetPart::Queue),
        play_history: parts.contains(&ResetPart::History),
    };
    if library != LibraryParts::default() {
        let forgotten = big_media_data::db::open_database().and_then(|db| {
            let mut conn = db
                .lock()
                .map_err(|_| std::io::Error::other("library lock poisoned"))?;
            big_media_data::db::forget::delete_parts(&mut conn, library)
        });
        if let Err(error) = forgotten {
            log::error!("reset: library not reset: {error}");
            complete = false;
        }
    }
    if parts.contains(&ResetPart::Settings)
        && let Some(path) = big_media_data::settings::Settings::file_path(CONFIG_DIR)
    {
        complete &= delete_file(&path);
    }
    if parts.contains(&ResetPart::Podcasts)
        && let Err(error) = big_media_data::library::podcast::forget_subscriptions()
    {
        log::error!("reset: podcast subscriptions not deleted: {error}");
        complete = false;
    }
    if parts.contains(&ResetPart::History) {
        complete &= forget_recent_files();
        if let Some(data) = big_os_kit::settings::data_home_checked() {
            complete &= delete_folders([data.join(WATCH_LATER_RELATIVE)]);
        }
    }
    complete
}

fn forget_everything() -> bool {
    use big_os_kit::settings::{cache_home_checked, config_home_checked, data_home_checked};
    let folders = [
        config_home_checked(),
        data_home_checked(),
        cache_home_checked(),
    ]
    .into_iter()
    .flatten()
    .map(|home| home.join(CONFIG_DIR));
    let folders_gone = delete_folders(folders);
    // The environment can move the library beside another program's files:
    // only the database itself goes there.
    let library_gone = big_media_data::db::db_path().map_or(true, |library| {
        let mut gone = true;
        for suffix in ["", "-wal", "-shm"] {
            let mut file = library.clone().into_os_string();
            file.push(suffix);
            gone &= delete_file(Path::new(&file));
        }
        gone
    });
    forget_recent_files() && folders_gone && library_gone
}

fn forget_recent_files() -> bool {
    let cleared = big_media_runtime::recent::clear_recent_for("audio");
    if let Err(error) = &cleared {
        log::error!("reset: recent files not cleared: {error}");
    }
    cleared.is_ok()
}

/// False when `path` is still there.
fn delete_file(path: &Path) -> bool {
    match std::fs::remove_file(path) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        Err(error) => {
            log::error!("reset: {} not deleted: {error}", path.display());
            false
        }
    }
}

/// False when one of `folders` is still there.
fn delete_folders(folders: impl IntoIterator<Item = PathBuf>) -> bool {
    let mut complete = true;
    for folder in folders {
        match std::fs::remove_dir_all(&folder) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                log::error!("reset: {} not deleted: {error}", folder.display());
                complete = false;
            }
        }
    }
    complete
}

/// Replace this process with a player that forgets `choice` first, started by
/// the command that started this one, or by the player's beside it when that was
/// the converter's. Returns only when the player could not start again.
pub(crate) fn restart(choice: &ResetChoice) -> glib::ExitCode {
    let Some(program) = std::env::args_os().next() else {
        log::error!("reset: the player's own command is unknown, so it cannot reopen");
        return glib::ExitCode::FAILURE;
    };
    let error = std::process::Command::new(player_command(program))
        .env(RESTART_MARKER, choice.to_parameter())
        .exec();
    log::error!("reset: the player could not reopen: {error}");
    glib::ExitCode::FAILURE
}

/// The player's command where `program` started this process.
fn player_command(program: OsString) -> OsString {
    if big_audio_converter::is_named(&program) {
        Path::new(&program)
            .with_file_name(env!("CARGO_PKG_NAME"))
            .into()
    } else {
        program
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deletes_only_named_folders() {
        let home = tempfile::tempdir().expect("scratch home");
        let player = home.path().join("big-audio-player");
        let sibling = home.path().join("big-video-player");
        std::fs::create_dir_all(player.join("watch_later")).expect("player folder");
        std::fs::write(player.join("settings.conf"), "volume=50\n").expect("settings");
        std::fs::create_dir_all(&sibling).expect("sibling folder");

        assert!(delete_folders([
            player.clone(),
            home.path().join("never-created")
        ]));

        assert!(!player.exists());
        assert!(sibling.is_dir());
    }

    /// Guards: a reset that left a folder behind says so.
    #[test]
    fn folder_left_behind_is_reported() {
        use std::os::unix::fs::PermissionsExt as _;
        let home = tempfile::tempdir().expect("scratch home");
        let locked = home.path().join("locked");
        std::fs::create_dir_all(locked.join("player/watch_later")).expect("player folder");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        let complete = delete_folders([locked.join("player")]);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!complete);
    }

    /// Set in the run of a test that has a scratch home of its own.
    const SCRATCH: &str = "BIG_AUDIO_PLAYER_RESET_TEST_HOME";

    /// Guards: what nobody chose stays, and a step that failed says so.
    #[test]
    fn partial_reset_keeps_rest() {
        use big_media_data::db::queries;
        let Some(home) = std::env::var_os(SCRATCH) else {
            // `forget` deletes where the environment points, so it never runs
            // in the environment of whoever runs the tests.
            let home = tempfile::tempdir().expect("scratch home");
            let mut test = std::process::Command::new(std::env::current_exe().expect("test"));
            test.args(["--exact", "audio::reset::tests::partial_reset_keeps_rest"])
                .env_remove("BIG_MEDIA_DB_APP_ID");
            for name in [
                SCRATCH,
                "HOME",
                "XDG_CONFIG_HOME",
                "XDG_DATA_HOME",
                "XDG_CACHE_HOME",
                "XDG_STATE_HOME",
            ] {
                test.env(name, home.path());
            }
            assert!(test.status().expect("test run").success());
            return;
        };
        let settings =
            big_media_data::settings::Settings::file_path(CONFIG_DIR).expect("settings path");
        assert!(settings.starts_with(&home));
        assert!(
            big_media_data::db::db_path()
                .expect("library path")
                .starts_with(&home)
        );
        let library = big_media_data::db::open_database().expect("library");
        let stored = || {
            let conn = library.lock().expect("library lock");
            let songs = queries::get_library_track_count(&conn, "", None).expect("songs");
            let playlists = queries::get_all_playlists(&conn).expect("playlists");
            (songs, playlists.len(), settings.exists())
        };
        {
            let conn = library.lock().expect("library lock");
            let song = big_media_data::db::models::Track::new_external_path("/music/song.flac");
            queries::insert_track(&conn, &song).expect("song");
            queries::create_playlist_with_tracks(&conn, "Mix", &[]).expect("playlist");
        }
        std::fs::write(&settings, "volume=50\n").expect("settings");
        assert_eq!(stored(), (1, 1, true));

        assert!(forget(&ResetChoice::Parts(vec![ResetPart::Playlists])));
        assert_eq!(stored(), (1, 0, true));
        assert!(forget(&ResetChoice::Parts(vec![ResetPart::Settings])));
        assert_eq!(stored(), (1, 0, false));

        std::fs::create_dir(&settings).expect("a settings path that cannot be deleted");
        forget_marked(OsStr::new("settings,queue"));
        assert!(incomplete());
        forget_marked(OsStr::new("queue"));
        assert!(!incomplete());
    }

    #[test]
    fn player_reopens_after_converter() {
        for (started, reopened) in [
            (
                "/usr/bin/big-audio-converter-gui",
                "/usr/bin/big-audio-player",
            ),
            ("big-audio-converter-gui", "big-audio-player"),
            (
                "target/debug/big-audio-player",
                "target/debug/big-audio-player",
            ),
        ] {
            assert_eq!(player_command(started.into()), reopened);
        }
    }

    #[test]
    fn choice_survives_restart() {
        let some = ResetChoice::Parts(vec![ResetPart::Settings, ResetPart::History]);
        for choice in [ResetChoice::Everything, some] {
            assert_eq!(
                ResetChoice::from_parameter(&choice.to_parameter()),
                Some(choice)
            );
        }
        assert_eq!(ResetChoice::from_parameter("settings,wallpaper"), None);
        assert_eq!(ResetChoice::from_parameter(""), None);
    }

    #[test]
    fn all_stored_means_everything() {
        let stored = [ResetPart::Settings, ResetPart::Queue];
        assert_eq!(
            ResetChoice::for_chosen(vec![ResetPart::Queue, ResetPart::Settings], &stored),
            ResetChoice::Everything
        );
        assert_eq!(
            ResetChoice::for_chosen(vec![ResetPart::Queue], &stored),
            ResetChoice::Parts(vec![ResetPart::Queue])
        );
    }
}
