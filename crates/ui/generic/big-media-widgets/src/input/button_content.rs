// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Icon+label button content with BigLinux accessibility defaults.

use adw::prelude::*;
use relm4::gtk;

/// Inputs for building an icon+label Adwaita button content widget.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigButtonContentSpec {
    /// Symbolic icon name shown before the label.
    pub icon_name: String,
    /// Visible label.
    pub label: String,
    /// Accessible label for the parent button. Defaults to [`Self::label`].
    pub accessible_label: Option<String>,
    /// Accessible description for the parent button.
    pub accessible_description: Option<String>,
    /// BigLinux tooltip text for the parent button.
    pub tooltip: Option<String>,
    /// CSS classes applied to the parent button.
    pub css_classes: Vec<String>,
    /// Whether the Adwaita content may shrink.
    pub can_shrink: bool,
    /// Whether mnemonic underlines are used.
    pub use_underline: bool,
}

impl BigButtonContentSpec {
    /// Create a new button content spec from a symbolic icon and visible label.
    #[must_use]
    pub fn new(icon_name: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            icon_name: icon_name.into(),
            label: label.into(),
            accessible_label: None,
            accessible_description: None,
            tooltip: None,
            css_classes: Vec::new(),
            can_shrink: false,
            use_underline: false,
        }
    }

    /// Configure the accessible label.
    #[must_use]
    pub fn accessible_label(mut self, label: impl Into<String>) -> Self {
        self.accessible_label = Some(label.into());
        self
    }

    /// Configure the accessible description.
    #[must_use]
    pub fn accessible_description(mut self, description: impl Into<String>) -> Self {
        self.accessible_description = Some(description.into());
        self
    }

    /// Configure the BigLinux tooltip text.
    #[must_use]
    pub fn tooltip(mut self, tooltip: impl Into<String>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    /// Add one CSS class for the parent button.
    #[must_use]
    pub fn css_class(mut self, css_class: impl Into<String>) -> Self {
        self.css_classes.push(css_class.into());
        self
    }

    /// Add several CSS classes for the parent button.
    #[must_use]
    pub fn css_classes<I, S>(mut self, css_classes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.css_classes
            .extend(css_classes.into_iter().map(Into::into));
        self
    }
}

/// Build the underlying Adwaita content widget.
#[must_use]
pub fn build_button_content(spec: &BigButtonContentSpec) -> adw::ButtonContent {
    adw::ButtonContent::builder()
        .icon_name(&spec.icon_name)
        .label(&spec.label)
        .can_shrink(spec.can_shrink)
        .use_underline(spec.use_underline)
        .build()
}

/// Build a GTK button using [`BigButtonContentSpec`] for content, a11y, and tooltip.
#[must_use]
pub fn build_button(spec: &BigButtonContentSpec) -> gtk::Button {
    let content = build_button_content(spec);
    let button = gtk::Button::builder().child(&content).build();

    for css_class in &spec.css_classes {
        button.add_css_class(css_class);
    }
    button.set_tooltip_text(spec.tooltip.as_deref());

    let name = spec.accessible_label.as_deref().unwrap_or(&spec.label);
    content.update_property(&[gtk::accessible::Property::Label(name)]);
    let mut properties = vec![gtk::accessible::Property::Label(name)];
    let described = spec.accessible_description.as_deref();
    if let Some(description) = described.or(spec.tooltip.as_deref())
        && description != name
    {
        properties.push(gtk::accessible::Property::Description(description));
    }
    button.update_property(&properties);

    button
}
