//! Playing on a TV: the client of BigNetScreen's Chromecast/DLNA daemon,
//! which owns discovery, streaming and any conversion (`daemon`), and the
//! page, dialog and card both players show (`tv`).

pub mod daemon;
pub mod tv;
