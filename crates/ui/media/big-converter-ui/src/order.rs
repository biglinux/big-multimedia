//! Putting the rows of a queue in order, and taking them out, with the pointer
//! and the keyboard.

use std::cell::Cell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib};

use crate::queue::QueueEntry;
use crate::queue_list::QueueRow;

/// What may be done with the entries of a queue.
pub struct Ordering<Entry> {
    /// The queue may change now: not while it is converted.
    pub is_open: Cell<bool>,
    /// Put the first entry where the second one is.
    pub moved: Box<dyn Fn(Entry, Entry)>,
    /// Take the entry out.
    pub removed: Box<dyn Fn(Entry)>,
}

/// The entry `row` shows.
pub(crate) fn entry_of<State: 'static>(row: &gtk::Widget) -> Option<QueueEntry<State>> {
    row.downcast_ref::<QueueRow>()?.entry()
}

#[derive(Clone, Copy)]
enum RowKey {
    Remove,
    Up,
    Down,
}

/// Let Delete take the focused row of `list` out, and Alt with the arrows move
/// it.
pub(crate) fn order_with_keys<State: 'static>(
    list: &gtk::ListView,
    ordering: &Rc<Ordering<QueueEntry<State>>>,
) {
    let keys = gtk::EventControllerKey::new();
    // The list takes the arrow keys for itself.
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let ordering = Rc::clone(ordering);
    keys.connect_key_pressed(move |controller, key, _, modifiers| {
        let list = controller.widget().and_downcast::<gtk::ListView>();
        let is_alt = modifiers.contains(gdk::ModifierType::ALT_MASK);
        let act = match key {
            gdk::Key::Delete | gdk::Key::KP_Delete => RowKey::Remove,
            gdk::Key::Up if is_alt => RowKey::Up,
            gdk::Key::Down if is_alt => RowKey::Down,
            _ => return glib::Propagation::Proceed,
        };
        if let Some(list) = list.filter(|_| ordering.is_open.get()) {
            let row = list.focus_child().and_then(|item| item.first_child());
            if let Some(entry) = row.as_ref().and_then(entry_of) {
                act_on_focused(&list, entry, act, &ordering);
            }
        }
        glib::Propagation::Stop
    });
    list.add_controller(keys);
}

/// Do what `key` asks of `entry`, the focused one, and keep the focus in the
/// list.
fn act_on_focused<State: 'static>(
    list: &gtk::ListView,
    entry: QueueEntry<State>,
    key: RowKey,
    ordering: &Ordering<QueueEntry<State>>,
) {
    let Some(model) = list.model() else {
        return;
    };
    let at = |position: u32| QueueEntry::<State>::of(&model.item(position)?);
    let Some(position) = (0..model.n_items()).find(|&place| at(place).as_ref() == Some(&entry))
    else {
        return;
    };
    let focused = match key {
        RowKey::Remove => {
            (ordering.removed)(entry);
            position
        }
        RowKey::Up | RowKey::Down => {
            let step = if matches!(key, RowKey::Up) { -1 } else { 1 };
            let Some(target) = position.checked_add_signed(step) else {
                return;
            };
            let Some(other) = at(target) else {
                return;
            };
            (ordering.moved)(entry, other);
            target
        }
    };
    let list = list.clone();
    // The window acts once this key is over.
    glib::idle_add_local_once(move || {
        let count = list.model().map_or(0, |model| model.n_items());
        if count > 0 {
            list.scroll_to(focused.min(count - 1), gtk::ListScrollFlags::FOCUS, None);
        }
    });
}

/// Let `row` be dragged onto another of its queue, to take its place.
pub fn order_by_dragging<Entry: Clone + PartialEq + 'static>(
    row: &impl IsA<gtk::Widget>,
    ordering: &Rc<Ordering<Entry>>,
    entry_of: fn(&gtk::Widget) -> Option<Entry>,
) {
    let source = gtk::DragSource::builder()
        .actions(gdk::DragAction::MOVE)
        .build();
    source.connect_prepare({
        let ordering = Rc::clone(ordering);
        move |source, _, _| {
            let entry = entry_of(&source.widget()?).filter(|_| ordering.is_open.get())?;
            Some(gdk::ContentProvider::for_value(
                &glib::BoxedAnyObject::new(entry).to_value(),
            ))
        }
    });
    source.connect_drag_begin(|source, _| {
        if let Some(row) = source.widget() {
            source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&row))), 0, 0);
            row.add_css_class("dragged");
        }
    });
    source.connect_drag_end(|source, _, _| {
        source.set_icon(gdk::Paintable::NONE, 0, 0);
        if let Some(row) = source.widget() {
            row.remove_css_class("dragged");
        }
    });
    row.add_controller(source);
    let target = gtk::DropTarget::new(glib::BoxedAnyObject::static_type(), gdk::DragAction::MOVE);
    let ordering = Rc::clone(ordering);
    target.connect_drop(move |target, value, _, _| {
        let carried = value.get::<glib::BoxedAnyObject>().ok();
        let entry = carried.and_then(|carried| Some(carried.try_borrow::<Entry>().ok()?.clone()));
        let other = target.widget().as_ref().and_then(entry_of);
        let (Some(entry), Some(other)) = (entry, other) else {
            return false;
        };
        let is_moved = entry != other && ordering.is_open.get();
        if is_moved {
            (ordering.moved)(entry, other);
        }
        is_moved
    });
    row.add_controller(target);
}
