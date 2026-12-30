//! Context menu, playing and selection marks on the rows of the list, grid
//! and queue views.

use std::rc::Rc;

use adw::prelude::*;
use big_media_data::i18n::i18n;
use big_media_runtime::media::playlist::{EntryKind, PlaylistEntry};
use big_media_widgets::feedback::context_popover::{
    open_context_menu_on_keys, open_context_menu_on_pointer,
};
use big_media_widgets::theme::set_class;
use gtk::glib;

use super::super::{BrowserState, chrome};

/// Open the per-row context menu on a right-click or a touch long-press.
pub(super) fn attach_context_menu(state: &Rc<BrowserState>, row: &gtk::Box) {
    let state = state.clone();
    open_context_menu_on_pointer(row, move |row, x, y| open_row_menu(&state, row, x, y));
}

/// Open the focused row's context menu on Menu or Shift+F10.
pub(super) fn attach_context_menu_keys(state: &Rc<BrowserState>, list: &impl IsA<gtk::Widget>) {
    let state = state.clone();
    open_context_menu_on_keys(list, move |row| {
        let (x, y) = (f64::from(row.width()) / 2.0, f64::from(row.height()) / 2.0);
        open_row_menu(&state, row, x, y)
    });
}

/// Show the menu of the video `row` shows; folder rows have none.
fn open_row_menu(state: &Rc<BrowserState>, row: &gtk::Widget, x: f64, y: f64) -> bool {
    let Some(path) = row_index(&row.widget_name()).and_then(|index| state.item_at(index)) else {
        return false;
    };
    chrome::show_row_context_menu(state, row, &path, x, y);
    true
}

/// Widget name of a recycled row or card bound to no entry.
pub(super) const UNBOUND_ROW: &str = "unbound";

/// Names each row or card `factory` unbinds [`UNBOUND_ROW`], so a lookup by
/// name never finds a recycled one.
pub(super) fn mark_unbound_rows(factory: &gtk::SignalListItemFactory) {
    factory.connect_unbind(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        if let Some(row) = item.child().and_downcast::<gtk::Box>() {
            row.set_widget_name(UNBOUND_ROW);
        }
    });
}

/// Tells the item `factory` binds before it is in the list whether it plays:
/// [`RowMarks`] tells the others.
pub(super) fn describe_new_items(state: &Rc<BrowserState>, factory: &gtk::SignalListItemFactory) {
    let state = state.clone();
    factory.connect_bind(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let in_list = item.child().is_some_and(|row| row.root().is_some());
        let Some(entry) = item.item().and_downcast::<glib::BoxedAnyObject>() else {
            return;
        };
        let entry = entry.borrow::<PlaylistEntry>();
        if !in_list && entry.kind == EntryKind::Video && RowMarks::playing(&state, &entry) {
            item.set_accessible_description(&i18n("Playing"));
        }
    });
}

/// Widget name of a video row or card in Files; [`row_index`] reads it back.
pub(super) fn video_row_name(index: usize) -> String {
    format!("video:{index}")
}

/// Widget name of a folder row or card in Files.
pub(super) fn folder_row_name(path: &str) -> String {
    format!("folder:{path}")
}

/// Widget name of a playlist row; the path's hash tells a row rebound to
/// another file at the same index from the one it was.
pub(super) fn queue_row_name(index: usize, path_hash: u64) -> String {
    format!("q:{index}:{path_hash:x}")
}

/// The list index in a bound row's widget name: [`video_row_name`] in Files,
/// [`queue_row_name`] in the playlist.
pub(in super::super) fn row_index(name: &str) -> Option<usize> {
    let rest = name
        .strip_prefix("video:")
        .or_else(|| name.strip_prefix("q:"))?;
    rest.split(':').next()?.parse().ok()
}

pub(super) fn centered_icon(name: &str, size: i32) -> gtk::Image {
    let icon = gtk::Image::from_icon_name(name);
    icon.set_pixel_size(size);
    icon.set_halign(gtk::Align::Center);
    icon.set_valign(gtk::Align::Center);
    icon
}

/// Whether `row` still has the name it was bound with: what loaded meanwhile
/// for it is not another file's.
pub(super) fn is_bound(row: &glib::WeakRef<gtk::Box>, name: &str) -> bool {
    row.upgrade().is_some_and(|row| row.widget_name() == name)
}

/// What a bound row shows of playback and select mode; the default (all off)
/// is a folder row's.
#[derive(Clone, Copy, Default)]
pub(super) struct RowMarks {
    pub(super) current: bool,
    pub(super) selecting: bool,
    pub(super) selected: bool,
}

impl RowMarks {
    /// The marks of the video `entry` in the Files views.
    pub(super) fn of(state: &BrowserState, entry: &PlaylistEntry) -> Self {
        let selecting = state.select_mode.get();
        Self {
            current: Self::playing(state, entry),
            selecting,
            selected: selecting && state.is_selected(&entry.path),
        }
    }

    /// The playlist has no select mode: only the playing mark.
    pub(super) fn of_queue(state: &BrowserState, entry: &PlaylistEntry) -> Self {
        Self {
            current: Self::playing(state, entry),
            ..Self::default()
        }
    }

    fn playing(state: &BrowserState, entry: &PlaylistEntry) -> bool {
        entry.index as i64 == state.pos.get()
    }

    pub(super) fn checkbox_icon(self) -> &'static str {
        if self.selected {
            "checkbox-checked-symbolic"
        } else {
            "checkbox-symbolic"
        }
    }

    /// Marks a list or playlist row.
    pub(super) fn apply_to_row(self, row: &gtk::Box) {
        self.apply(row, "playlist-current");
    }

    /// Marks a grid card, whose current style also lights its frame.
    pub(super) fn apply_to_card(self, card: &gtk::Box) {
        self.apply(card, "playlist-card-active");
    }

    // The "selected" class is only drawn, so the accessible state carries the
    // choice to screen readers.
    fn apply(self, widget: &gtk::Box, current_class: &str) {
        set_class(widget, current_class, self.current);
        set_class(widget, "selected", self.selected);
        // The list's own item, not the row in it, is what is read aloud. While
        // it is outside the list only GTK holds it, by a floating reference
        // that `parent` would take and drop; [`describe_new_items`] serves it.
        if let Some(item) = widget.root().and_then(|_| widget.parent()) {
            if self.current {
                let playing = i18n("Playing");
                item.update_property(&[gtk::accessible::Property::Description(&playing)]);
            } else {
                item.reset_property(gtk::AccessibleProperty::Description);
            }
        }
        if self.selecting {
            widget.update_state(&[gtk::accessible::State::Selected(Some(self.selected))]);
        } else {
            widget.reset_state(gtk::AccessibleState::Selected);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{UNBOUND_ROW, folder_row_name, queue_row_name, row_index, video_row_name};

    #[test]
    fn row_index_reads_both_row_names() {
        assert_eq!(row_index(&video_row_name(4)), Some(4));
        assert_eq!(row_index(&queue_row_name(2, 0x009f_3a0c)), Some(2));
        assert_eq!(row_index(&folder_row_name("/home/videos")), None);
        assert_eq!(row_index(UNBOUND_ROW), None);
        for name in ["video:", "video:-1", "video:1.5", "audio:3", "3"] {
            assert_eq!(row_index(name), None, "{name}");
        }
    }
}
