// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

#![deny(missing_docs)]
#![forbid(unsafe_code)]

//! GTK/libadwaita app helpers shared by `big-audio-player` and `big-video-player`.
//!
//! - [`actions`]: application and window action contracts.
//! - [`desktop`]: desktop integration: action installers, file manager, power actions.
//! - [`files`]: file-name sanitizing and display names.
//! - [`keybindings`]: keyboard shortcut parsing, overrides and accelerator labels.
//! - [`mpris`]: MPRIS D-Bus service for media players.
//! - [`recent_files`]: recent-files tracking, persisted between sessions.
//! - [`tray`]: system tray icon (StatusNotifierItem) with a menu.
//! - [`widgets`]: file drag-and-drop helpers.
//! - [`zone_layout`]: which controls sit in which zone of a bar.

pub mod actions;
pub mod desktop;
pub mod files;
pub mod keybindings;
pub mod mpris;
pub mod recent_files;
pub mod tray;
pub mod widgets;
pub mod zone_layout;
