// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! BigLinux row that opens another view/dialog.

use adw::prelude::*;
use relm4::gtk;

use big_gtk_kit::tooltip;

use super::row_core::action_row;

const DEFAULT_TRAILING_ICON: &str = "go-next-symbolic";

/// Inputs for building a navigation row.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigNavigationRowSpec {
    /// Title, shown as plain text.
    pub title: String,
    /// Subtitle, shown as plain text.
    pub subtitle: Option<String>,
    /// Decorative icon before the title.
    pub prefix_icon_name: Option<String>,
    /// Size of that icon, in place of its natural one.
    pub prefix_icon_pixel_size: Option<i32>,
    /// Icon of the button at the end.
    pub trailing_icon_name: String,
    /// Name of that button, in place of the title.
    pub action_label: Option<String>,
}

impl BigNavigationRowSpec {
    /// A row with a title and the arrow that says it opens something.
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            subtitle: None,
            prefix_icon_name: None,
            prefix_icon_pixel_size: None,
            trailing_icon_name: DEFAULT_TRAILING_ICON.to_string(),
            action_label: None,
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

    /// Name the button at the end after what it does.
    #[must_use]
    pub fn action_label(mut self, label: impl Into<String>) -> Self {
        self.action_label = Some(label.into());
        self
    }
}

/// Built navigation row plus explicit action button.
#[derive(Debug, Clone)]
pub struct BigNavigationRow {
    root: adw::ActionRow,
    action_button: gtk::Button,
}

impl BigNavigationRow {
    /// Build the row of `spec`.
    #[must_use]
    pub fn new(spec: BigNavigationRowSpec) -> Self {
        let root = action_row(
            &spec.title,
            spec.subtitle.as_deref(),
            spec.prefix_icon_name.as_deref(),
            spec.prefix_icon_pixel_size,
        );
        root.set_activatable(true);
        big_gtk_kit::list::offer_activation(&root);

        let action_button = tooltip::icon_button(
            &spec.trailing_icon_name,
            spec.action_label.as_deref().unwrap_or(&spec.title),
            &["flat", "circular"],
        );
        // The row does the same with the keyboard, in one stop.
        action_button.set_focusable(false);
        let root_weak = root.downgrade();
        action_button.connect_clicked(move |_| {
            if let Some(root) = root_weak.upgrade() {
                ActionRowExt::activate(&root);
            }
        });
        root.add_suffix(&action_button);

        Self {
            root,
            action_button,
        }
    }

    /// The row.
    #[must_use]
    pub fn root(&self) -> &adw::ActionRow {
        &self.root
    }

    /// The row and its button, taken out of the wrapper.
    #[must_use]
    pub fn into_parts(self) -> (adw::ActionRow, gtk::Button) {
        (self.root, self.action_button)
    }

    /// The row, taken out of the wrapper.
    #[must_use]
    pub fn into_root(self) -> adw::ActionRow {
        self.root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn button_is_named_after_its_action() {
        adw::init().expect("isolated GTK session");
        // The kit sets the tooltip and the name a screen reader says as one.
        let name = |spec| BigNavigationRow::new(spec).into_parts().1.tooltip_text();

        let row = BigNavigationRowSpec::new("Rock & Roll");
        assert_eq!(name(row.clone()).as_deref(), Some("Rock & Roll"));
        assert_eq!(name(row.action_label("Load")).as_deref(), Some("Load"));
    }
}
