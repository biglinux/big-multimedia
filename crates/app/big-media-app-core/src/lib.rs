// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

#![deny(missing_docs)]
#![forbid(unsafe_code)]

//! GTK-free app helpers behind `big-media-app` (re-exported there unchanged).
//!
//! - [`files`]: filename sanitizing and display-name helpers.
//! - [`keybindings`]: keyboard shortcut definitions and override parsing.
//! - [`recent_files`]: recent-files tracking, persisted between sessions.
//! - [`zone_layout`]: display-free zone-layout model behind the button-zone editor and applier.

pub mod files;
pub mod keybindings;
pub mod recent_files;
pub mod zone_layout;
