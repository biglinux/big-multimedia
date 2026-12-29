//! Internet radio: [`api`] asks the Radio Browser directory for stations. The
//! radio tab is `radio_panel` in `big-player-ui`.

/// A station found: name, address, country, tags and icon address.
pub type RadioExploreEntry = (String, String, String, String, String);

pub mod api;
