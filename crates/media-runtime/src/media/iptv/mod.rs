//! IPTV playlist modeling and parsing.
//!
//! `m3u` reads channel lists and bounds every playlist text; the entries of a
//! plain playlist are read by `playlist_scan`.

mod channel;
pub mod keyring;
mod m3u;
mod provider;

pub use channel::IptvChannel;
pub(crate) use m3u::extract_display_name;
pub use m3u::{
    MAX_PLAYLIST_BYTES, MAX_PLAYLIST_ENTRIES, PlaylistEntries, decode_playlist, left_out_notice,
    parse_channel_list, parse_m3u_content, read_playlist_text,
};
pub use provider::{IptvKind, IptvProvider, IptvProviderStore};
