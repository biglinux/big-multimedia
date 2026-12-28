// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Component-owned user-visible strings (shared preference rows, page titles).
//!
//! They live in the one `big-media-runtime` textdomain with every other UI
//! string, so a single catalog translates the whole suite. The program binds it
//! once at boot (`big_media_runtime::app::boot_player`); [`t`] names the domain
//! itself, so it never reads or changes the process default. Without a bound
//! catalog (tests) it returns the msgid unchanged.

const DOMAIN: &str = "big-media-runtime";

/// Translate a component-owned msgid through the shared `big-media-runtime`
/// domain. Returns the msgid itself when no catalog is bound.
#[must_use]
pub fn t(msgid: &str) -> String {
    gettextrs::dgettext(DOMAIN, msgid)
}
