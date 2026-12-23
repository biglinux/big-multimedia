// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Desktop integration contracts.

use std::path::Path;

use gtk::gio;
use relm4::gtk;

pub use crate::actions::{install_action, install_action_enabled};

/// Opens the folder holding `path` in the file manager. Best effort: a
/// missing parent or a launch failure is ignored.
pub fn open_containing_folder(path: &Path) {
    if let Some(parent) = path.parent() {
        open_file(parent);
    }
}

/// Opens `path` with the desktop's default handler without blocking the main
/// loop. Best effort: the caller has no recovery for a launch failure.
pub fn open_file(path: &Path) {
    let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(path)));
    launcher.launch(gtk::Window::NONE, gio::Cancellable::NONE, |_| {});
}

/// Opens the folder holding `path` with `path` selected.
pub fn reveal_in_file_manager(path: &Path) {
    let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(path)));
    launcher.open_containing_folder(gtk::Window::NONE, gio::Cancellable::NONE, |_| {});
}

/// Time for a person to answer a password prompt.
const SYSTEM_POWER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// System power transition reachable from in-app UI flows; resolved to
/// a `systemctl` subcommand by [`BigSystemPowerAction::command_args`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BigSystemPowerAction {
    /// Put the machine into S3/S0ix suspend (`systemctl suspend`).
    Suspend,
    /// Power the machine off (`systemctl poweroff`).
    PowerOff,
}

impl BigSystemPowerAction {
    /// Return the static `systemctl` argument slice for this action.
    #[must_use]
    pub fn command_args(self) -> &'static [&'static str] {
        match self {
            Self::Suspend => &["suspend"],
            Self::PowerOff => &["poweroff"],
        }
    }

    /// Ask the system for the action and wait for its answer, so never on the
    /// main thread: a password prompt can hold it.
    ///
    /// # Errors
    ///
    /// Returns what `systemctl` said when it refused, or why it did not run.
    pub fn run(self) -> Result<(), String> {
        let output = big_os_kit::subprocess::BigSubprocessSpec::builder()
            .program("systemctl")
            .args(self.command_args())
            .timeout(SYSTEM_POWER_TIMEOUT)
            .build()
            .run()
            .map_err(|error| error.to_string())?;
        if output.status.success() {
            return Ok(());
        }
        let said = output.stderr_lossy();
        Err(match said.trim() {
            "" => format!("systemctl: {:?}", output.status),
            said => said.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests;
