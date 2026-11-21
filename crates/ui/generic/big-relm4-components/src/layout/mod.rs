//! Shared layout widgets.

pub mod column_persist;
pub mod dialog_footer;
pub mod dialog_page;
pub mod hamburger_menu;
pub mod media_window;
pub mod name_prompt;
pub mod preferences;
pub mod secondary_window;
pub mod sidebar_dialog;
pub mod sidebar_header;
pub mod toolbar_pane;
pub mod widget_container;
/// Runtime applier that reparents live controls into their zone containers per
/// a [`zone_layout`](crate::input::zone_layout) value (leak-safe, generic).
pub mod zone_applier;
