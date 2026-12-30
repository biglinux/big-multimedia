//! Library services: cover art retrieval, MusicBrainz
//! metadata, LRC lyrics, podcast RSS parsing, and filesystem scanning.

pub mod coverart;
pub mod lrclib;
#[cfg(feature = "db")]
pub mod metadata;
pub mod musicbrainz;
pub mod podcast;
#[cfg(feature = "db")]
pub mod scanner;
#[cfg(feature = "db")]
pub mod tags;

/// How the lyrics, MusicBrainz and cover requests name the program. MusicBrainz
/// throttles clients that give no name, version and contact.
const USER_AGENT: &str = concat!(
    "BigLinuxMultimedia/",
    env!("CARGO_PKG_VERSION"),
    " ( https://github.com/biglinux/big-multimedia )"
);
