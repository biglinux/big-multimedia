// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Row that says something and does nothing.

use super::row_core::action_row;

/// Inputs for building a detail row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigDetailRowSpec {
    /// Title, shown as plain text.
    pub title: String,
    /// Subtitle, shown as plain text.
    pub subtitle: Option<String>,
    /// Decorative icon before the title.
    pub prefix_icon_name: Option<String>,
}

impl BigDetailRowSpec {
    /// A row with a title alone.
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            subtitle: None,
            prefix_icon_name: None,
        }
    }

    /// Add a subtitle.
    #[must_use]
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// Add an icon before the title.
    #[must_use]
    pub fn prefix_icon_name(mut self, icon_name: impl Into<String>) -> Self {
        self.prefix_icon_name = Some(icon_name.into());
        self
    }
}

/// Built detail row.
#[derive(Debug, Clone)]
pub struct BigDetailRow {
    root: adw::ActionRow,
}

impl BigDetailRow {
    /// Build the row of `spec`.
    #[must_use]
    pub fn new(spec: BigDetailRowSpec) -> Self {
        let root = action_row(
            &spec.title,
            spec.subtitle.as_deref(),
            spec.prefix_icon_name.as_deref(),
            None,
        );
        Self { root }
    }

    /// The row.
    #[must_use]
    pub fn root(&self) -> &adw::ActionRow {
        &self.root
    }

    /// The row, taken out of the wrapper.
    #[must_use]
    pub fn into_root(self) -> adw::ActionRow {
        self.root
    }
}
