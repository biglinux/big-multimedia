//! Reset: the player closes, forgets what the person chose and opens again,
//! as on its first run when they chose everything. The restarted process
//! deletes before it reads anything, because the closing one still has
//! workers that write settings, the library and recent files after its window
//! is gone.

use std::ffi::{OsStr, OsString};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};

use gtk::glib;

use crate::config::audio::{CONFIG_DIR, WATCH_LATER_RELATIVE};
use crate::db::forget::LibraryParts;
use crate::i18n::i18n;

/// Application action that closes the player to reset what its string
/// parameter names. Only the standalone player has it: inside a host
/// application a restart would restart the host.
pub(crate) const RESET_ACTION: &str = "reset-audio-player";

/// Set on the restarted player to what it forgets before it starts.
const RESTART_MARKER: &str = "BIG_AUDIO_PLAYER_RESET";

/// The marker's value for everything the player stored, caches included.
const EVERYTHING: &str = "everything";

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
    let settings = crate::settings::Settings::file_path(CONFIG_DIR).is_some_and(|p| p.exists());
    let podcasts = match crate::library::podcast::load_subscriptions() {
        Ok(subscriptions) => !subscriptions.urls.is_empty(),
        Err(error) => {
            log::warn!("reset: podcast subscriptions unreadable, offered anyway: {error}");
            true
        }
    };
    let positions = big_os_kit::settings::data_home_checked()
        .is_some_and(|data| has_entries(&data.join(WATCH_LATER_RELATIVE)));
    let history =
        library.play_history || positions || !crate::recent::load_recent_for("audio").is_empty();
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
    let Ok(path) = crate::db::db_path_for(CONFIG_DIR) else {
        return LibraryParts::default();
    };
    if !path.exists() {
        return LibraryParts::default();
    }
    let contents = crate::db::open_read_connection().and_then(|db| {
        let conn = db
            .lock()
            .map_err(|_| std::io::Error::other("library lock poisoned"))?;
        crate::db::forget::library_contents(&conn)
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
/// logged and the rest still goes.
pub(crate) fn forget_marked(value: &OsStr) {
    match value.to_str().and_then(ResetChoice::from_parameter) {
        Some(choice) => forget(&choice),
        None => log::error!("reset: {RESTART_MARKER} names nothing to forget: {value:?}"),
    }
}

fn forget(choice: &ResetChoice) {
    let parts = match choice {
        ResetChoice::Everything => {
            forget_everything();
            return;
        }
        ResetChoice::Parts(parts) => parts,
    };
    let library = LibraryParts {
        library: parts.contains(&ResetPart::Library),
        playlists: parts.contains(&ResetPart::Playlists),
        stations: parts.contains(&ResetPart::Stations),
        queue: parts.contains(&ResetPart::Queue),
        play_history: parts.contains(&ResetPart::History),
    };
    if library != LibraryParts::default() {
        let forgotten = crate::db::open_database().and_then(|db| {
            let mut conn = db
                .lock()
                .map_err(|_| std::io::Error::other("library lock poisoned"))?;
            crate::db::forget::delete_parts(&mut conn, library)
        });
        if let Err(error) = forgotten {
            log::error!("reset: library not reset: {error}");
        }
    }
    if parts.contains(&ResetPart::Settings)
        && let Some(path) = crate::settings::Settings::file_path(CONFIG_DIR)
    {
        delete_file(&path);
    }
    if parts.contains(&ResetPart::Podcasts)
        && let Err(error) = crate::library::podcast::forget_subscriptions()
    {
        log::error!("reset: podcast subscriptions not deleted: {error}");
    }
    if parts.contains(&ResetPart::History) {
        forget_recent_files();
        if let Some(data) = big_os_kit::settings::data_home_checked() {
            delete_folders([data.join(WATCH_LATER_RELATIVE)]);
        }
    }
}

fn forget_everything() {
    use big_os_kit::settings::{cache_home_checked, config_home_checked, data_home_checked};
    let folders = [
        config_home_checked(),
        data_home_checked(),
        cache_home_checked(),
    ]
    .into_iter()
    .flatten()
    .map(|home| home.join(CONFIG_DIR));
    delete_folders(folders);
    forget_recent_files();
}

fn forget_recent_files() {
    if let Err(error) = crate::recent::clear_recent_for("audio") {
        log::error!("reset: recent files not cleared: {error}");
    }
}

fn delete_file(path: &Path) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => log::error!("reset: {} not deleted: {error}", path.display()),
    }
}

fn delete_folders(folders: impl IntoIterator<Item = PathBuf>) {
    for folder in folders {
        match std::fs::remove_dir_all(&folder) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => log::error!("reset: {} not deleted: {error}", folder.display()),
        }
    }
}

/// Replace this process with a player that forgets `choice` first, started by
/// the command that started this one. Returns only when the player could not
/// start again.
pub(crate) fn restart(choice: &ResetChoice) -> glib::ExitCode {
    let Some(program) = std::env::args_os().next() else {
        log::error!("reset: the player's own command is unknown, so it cannot reopen");
        return glib::ExitCode::FAILURE;
    };
    let error = std::process::Command::new(&program)
        .env(RESTART_MARKER, choice.to_parameter())
        .exec();
    log::error!("reset: the player could not reopen: {error}");
    glib::ExitCode::FAILURE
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

        delete_folders([player.clone(), home.path().join("never-created")]);

        assert!(!player.exists());
        assert!(sibling.is_dir());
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
