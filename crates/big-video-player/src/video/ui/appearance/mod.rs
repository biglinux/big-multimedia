//! Appearance of the video player window: the rows of the Appearance and Bar
//! Buttons preferences, and the CSS that applies them.

pub(crate) mod layout;
mod theming;

pub(in crate::video) use theming::{Appearance, OSD_BUTTON, fade_height, is_floating, load_style};
