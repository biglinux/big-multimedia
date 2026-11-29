//! Appearance of the video player window: the rows of the Appearance and Bar
//! Buttons preferences, and the CSS that applies them.

pub(crate) mod layout;
mod theming;

pub(in crate::video) use theming::{GRADIENT_FADE_PX, apply_appearance};
