//! The video player: its command line and start (`app`), its shortcuts
//! (`keybindings`), addresses without their passwords for the log
//! (`redaction`), where each file stopped (`resume`) and its windows ([`ui`]).

pub mod app;
pub mod keybindings;
pub mod redaction;
mod resume;
pub mod ui;
