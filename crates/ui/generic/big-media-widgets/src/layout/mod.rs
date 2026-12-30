//! Shared layout widgets.

pub mod action_popover;
pub mod dialog_footer;
pub mod media_window;
pub mod menu;
pub mod name_prompt;
pub mod secondary_window;
pub mod sidebar_dialog;
/// Runtime applier that reparents live controls into their zone containers per
/// a [`zone_layout`](crate::input::zone_layout) value (leak-safe, generic).
pub mod zone_applier;
