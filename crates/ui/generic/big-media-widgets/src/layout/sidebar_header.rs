// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Shared header bar for sidebar and utility-pane surfaces.

use adw::prelude::*;
use relm4::gtk;

/// Display-free spec for [`BigSidebarHeader`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigSidebarHeaderSpec {
    /// Header title.
    pub title: String,
    /// Whether libadwaita shows title controls.
    pub show_title: bool,
    /// CSS classes applied to the header bar.
    pub css_classes: Vec<String>,
}

impl BigSidebarHeaderSpec {
    /// Create a sidebar header spec with the standard title label.
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            show_title: true,
            css_classes: Vec::new(),
        }
    }

    /// Add one CSS class to the header.
    #[must_use]
    pub fn css_class(mut self, css_class: impl Into<String>) -> Self {
        self.css_classes.push(css_class.into());
        self
    }
}

/// Header bar with BigLinux sidebar title styling and action slots.
#[derive(Debug, Clone)]
pub struct BigSidebarHeader {
    root: adw::HeaderBar,
}

impl BigSidebarHeader {
    /// Build a sidebar header from `spec`.
    #[must_use]
    pub fn new(spec: BigSidebarHeaderSpec) -> Self {
        let title = gtk::Label::builder()
            .label(&spec.title)
            .css_classes(["heading"])
            .build();
        let root = big_relm4_components::layout::window_handle::header_bar(
            adw::HeaderBar::builder()
                .show_title(spec.show_title)
                .title_widget(&title),
        );
        for css_class in spec.css_classes {
            root.add_css_class(&css_class);
        }
        Self { root }
    }

    /// Borrow the root header bar.
    #[must_use]
    pub fn root(&self) -> &adw::HeaderBar {
        &self.root
    }

    /// Add a widget to the start slot.
    pub fn pack_start(&self, widget: &impl IsA<gtk::Widget>) {
        self.root.pack_start(widget);
    }

    /// Add a widget to the end slot.
    pub fn pack_end(&self, widget: &impl IsA<gtk::Widget>) {
        self.root.pack_end(widget);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_defaults_to_plain_title() {
        let spec = BigSidebarHeaderSpec::new("Files");

        assert_eq!(spec.title, "Files");
        assert!(spec.show_title);
        assert!(spec.css_classes.is_empty());
    }
}
