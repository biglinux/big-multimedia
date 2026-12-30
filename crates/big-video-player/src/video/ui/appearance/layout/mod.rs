//! Layout rows of the Appearance preferences: the Buttons group, with the shared
//! `BigZoneLayoutEditor`, and the shape groups.

mod bar_layout;
mod buttons_group;
mod layout_page;

pub(crate) use bar_layout::BarLayout;
pub(crate) use buttons_group::{CONTROLS, ZONE_KEYS};
pub(in crate::video) use layout_page::add_layout_groups;
