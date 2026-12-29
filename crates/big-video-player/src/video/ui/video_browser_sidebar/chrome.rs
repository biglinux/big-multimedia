//! What stands around the list of the panel at the left: the search, the
//! buttons, the menus, the path of the folder and the pages shown for an empty
//! list.

mod context_menu;
mod empty_state;
mod header;
mod keyboard;
mod menu_actions;
mod metadata;

pub(super) use context_menu::{remove_from_queue, show_row_context_menu};
pub(super) use empty_state::{build_playlist_empty_state, build_reorder_hint};
pub(super) use header::build_tools_row;
pub(super) use keyboard::add_key_controller;
pub(super) use metadata::{
    build_breadcrumb, build_chips, build_count_summary, build_search, folder_count_text,
};
