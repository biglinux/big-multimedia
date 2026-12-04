//! Layout rows of the appearance preferences: the Bar Buttons page (the shared
//! `BigZoneLayoutEditor`) and the shape groups of the Appearance page.

mod buttons_page;
mod layout_page;

pub(in crate::video) use buttons_page::create_buttons_page;
pub(crate) use buttons_page::{CONTROLS, OsdControl, ZONE_KEYS};
pub(in crate::video) use layout_page::add_layout_groups;
