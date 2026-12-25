//! Input widgets shared by BigLinux Relm4/libadwaita apps.

pub mod button_content;
pub mod debounce;
pub mod dropdown_row;
pub mod entry_refusal;
pub mod preference_cards;
pub mod radio_group;
pub mod scale_trough;
pub mod shortcut_capture;
pub mod shortcut_dialog;
pub mod slider_row;
pub mod spin_button;
/// Display-free zone-layout model, re-exported from `big-media-app-core` so the
/// spec layer owns it GTK-free while every `big_media_widgets::input::zone_layout::*`
/// consumer path keeps working. The GTK editor ([`zone_layout_editor`]) and the
/// runtime applier ([`crate::layout::zone_applier`]) build on it.
#[doc(inline)]
pub use big_media_app_core::zone_layout;
pub mod zone_layout_editor;
