// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Action row with a dropdown suffix.

use adw::prelude::*;
use relm4::gtk;

use crate::list::row_core::plain;

/// Inputs for building a dropdown row.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigDropdownRowSpec {
    /// Title, shown as plain text; it also names the dropdown.
    pub title: String,
    /// Subtitle, shown as plain text; it also describes the dropdown.
    pub subtitle: Option<String>,
    /// The choices, in order.
    pub labels: Vec<String>,
    /// Index of the choice taken at first; one past the end reads as the last.
    pub selected: u32,
}

impl BigDropdownRowSpec {
    /// A row with the first of `labels` selected.
    #[must_use]
    pub fn new(
        title: impl Into<String>,
        labels: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            title: title.into(),
            subtitle: None,
            labels: labels.into_iter().map(Into::into).collect(),
            selected: 0,
        }
    }

    /// Add a subtitle.
    #[must_use]
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// Select the choice at index `selected`.
    #[must_use]
    pub fn selected(mut self, selected: u32) -> Self {
        self.selected = selected;
        self
    }
}

/// Built row plus its dropdown.
#[derive(Debug, Clone)]
pub struct BigDropdownRow {
    root: adw::ActionRow,
    dropdown: gtk::DropDown,
}

impl BigDropdownRow {
    /// Build the row of `spec`.
    #[must_use]
    pub fn new(spec: BigDropdownRowSpec) -> Self {
        let root = adw::ActionRow::builder().title(plain(&spec.title)).build();
        let labels: Vec<&str> = spec.labels.iter().map(String::as_str).collect();
        let dropdown = big_relm4_components::input::dropdown::from_strings(&labels);
        let last = labels.len().saturating_sub(1) as u32;
        dropdown.set_selected(spec.selected.min(last));
        dropdown.set_valign(gtk::Align::Center);
        // The suffix is independently focusable; the row title alone does not
        // give the focused dropdown a reliable accessible name.
        dropdown.update_property(&[gtk::accessible::Property::Label(&spec.title)]);
        if let Some(subtitle) = &spec.subtitle {
            root.set_subtitle(&plain(subtitle));
            dropdown.update_property(&[gtk::accessible::Property::Description(subtitle)]);
        }
        dropdown.set_sensitive(!labels.is_empty());
        root.add_suffix(&dropdown);
        root.set_activatable_widget(Some(&dropdown));

        Self { root, dropdown }
    }

    /// The row.
    #[must_use]
    pub fn root(&self) -> &adw::ActionRow {
        &self.root
    }

    /// The dropdown at its end.
    #[must_use]
    pub fn dropdown(&self) -> &gtk::DropDown {
        &self.dropdown
    }

    /// The row and its dropdown, taken out of the wrapper.
    #[must_use]
    pub fn into_parts(self) -> (adw::ActionRow, gtk::DropDown) {
        (self.root, self.dropdown)
    }
}
