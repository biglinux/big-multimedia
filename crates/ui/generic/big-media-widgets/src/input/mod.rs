//! Input widgets shared by BigLinux Relm4/libadwaita apps.

pub mod button_content;
pub mod debounce;
pub mod dropdown_row;
pub mod entry_refusal;
pub mod radio_group;
pub mod scale_trough;
pub mod shortcut_capture;
pub mod shortcut_dialog;
pub mod slider_keys;
pub mod spin_button;
/// The layout that the editor ([`zone_layout_editor`]) changes and the applier
/// ([`crate::layout::zone_applier`]) puts on screen.
#[doc(inline)]
pub use big_media_app::zone_layout;
pub mod zone_layout_editor;
