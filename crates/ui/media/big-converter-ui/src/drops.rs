//! Files dropped on a converter's window.

use adw::prelude::*;
use big_media_data::i18n::i18n;
use gtk::{gdk, gio, glib};

/// Take the files dropped anywhere on `root`, while `takes` says so, and say it
/// on `layer`, which covers it, while they are over it.
pub fn take_drops(
    root: &impl IsA<gtk::Widget>,
    layer: &gtk::Overlay,
    takes: impl Fn() -> bool + Clone + 'static,
    dropped: impl Fn(Vec<gio::File>) + 'static,
) {
    let shown = adw::StatusPage::builder()
        .icon_name("list-add-symbolic")
        .title(i18n("Drop to Add"))
        .css_classes(["drop-overlay"])
        .can_target(false)
        .visible(false)
        .build();
    layer.add_overlay(&shown);
    let target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    let show = |shown: &glib::WeakRef<adw::StatusPage>, is_over| {
        if let Some(shown) = shown.upgrade() {
            shown.set_visible(is_over);
        }
    };
    target.connect_enter({
        let shown = shown.downgrade();
        let takes = takes.clone();
        move |_, _, _| {
            if !takes() {
                return gdk::DragAction::empty();
            }
            show(&shown, true);
            gdk::DragAction::COPY
        }
    });
    target.connect_leave({
        let shown = shown.downgrade();
        move |_| show(&shown, false)
    });
    target.connect_drop({
        let shown = shown.downgrade();
        move |_, value, _, _| {
            show(&shown, false);
            match value.get::<gdk::FileList>() {
                Ok(files) if takes() => {
                    dropped(files.files());
                    true
                }
                _ => false,
            }
        }
    });
    root.add_controller(target);
}
