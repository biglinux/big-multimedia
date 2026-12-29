//! The files of a converter, in order, each with what is known of it.

use std::any::Any;
use std::cell::{Ref, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gio, glib};

/// Files one queue may hold.
pub const MOST_FILES: usize = 10_000;

mod imp {
    use std::any::Any;
    use std::cell::OnceCell;
    use std::rc::Rc;
    use std::sync::OnceLock;

    use super::{ObjectImpl, ObjectSubclass, glib};

    #[derive(Debug, Default)]
    pub struct QueueItem {
        /// The [`super::Known`] of the converter's own state.
        pub(super) known: OnceCell<Rc<dyn Any>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for QueueItem {
        const NAME: &'static str = "BigConverterQueueItem";
        type Type = super::QueueItem;
    }

    impl ObjectImpl for QueueItem {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: OnceLock<Vec<glib::subclass::Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| vec![glib::subclass::Signal::builder("changed").build()])
        }
    }
}

glib::wrapper! {
    /// A [`QueueEntry`] as GTK's lists hold it.
    pub struct QueueItem(ObjectSubclass<imp::QueueItem>);
}

struct Known<State> {
    id: u64,
    state: RefCell<State>,
}

/// A file in the queue of a converter, whose rows show a `State`. Its copies
/// are the same entry.
pub struct QueueEntry<State> {
    item: QueueItem,
    known: Rc<Known<State>>,
}

impl<State> Clone for QueueEntry<State> {
    fn clone(&self) -> Self {
        Self {
            item: self.item.clone(),
            known: Rc::clone(&self.known),
        }
    }
}

impl<State> PartialEq for QueueEntry<State> {
    fn eq(&self, other: &Self) -> bool {
        self.item == other.item
    }
}

impl<State> std::fmt::Debug for QueueEntry<State> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "QueueEntry({})", self.known.id)
    }
}

impl<State: 'static> QueueEntry<State> {
    fn new(id: u64, state: State) -> Self {
        let known = Rc::new(Known {
            id,
            state: RefCell::new(state),
        });
        let item: QueueItem = glib::Object::new();
        let _ = item.imp().known.set(Rc::clone(&known) as Rc<dyn Any>);
        Self { item, known }
    }

    /// The entry behind `item`, one of [`Entries::model`].
    #[must_use]
    pub fn of(item: &impl IsA<glib::Object>) -> Option<Self> {
        let item = item.upcast_ref().downcast_ref::<QueueItem>()?;
        let known = Rc::clone(item.imp().known.get()?);
        Some(Self {
            item: item.clone(),
            known: known.downcast().ok()?,
        })
    }

    pub(crate) fn item(&self) -> &QueueItem {
        &self.item
    }

    /// Names the entry to the reading of its file and to the window's actions.
    #[must_use]
    pub fn id(&self) -> u64 {
        self.known.id
    }

    /// What the row shows.
    #[must_use]
    pub fn state(&self) -> Ref<'_, State> {
        self.known.state.borrow()
    }

    /// Change what the row shows, and tell the row.
    pub fn update(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.known.state.borrow_mut());
        self.item.emit_by_name::<()>("changed", &[]);
    }

    /// Run `changed` after each [`Self::update`], until [`Self::disconnect`].
    pub fn connect_changed(&self, changed: impl Fn(&Self) + 'static) -> glib::SignalHandlerId {
        self.item.connect_local("changed", false, move |values| {
            let item = values.first().and_then(|value| value.get().ok());
            if let Some(entry) = item.and_then(|item: QueueItem| Self::of(&item)) {
                changed(&entry);
            }
            None
        })
    }

    /// End what [`Self::connect_changed`] began.
    pub fn disconnect(&self, changed: glib::SignalHandlerId) {
        self.item.disconnect(changed);
    }
}

/// The entries of a queue, and which of them wait for their file to be read.
pub struct Entries<State> {
    list: gio::ListStore,
    /// By [`QueueEntry::id`].
    unread: HashMap<u64, QueueEntry<State>>,
    last_id: u64,
}

impl<State> Default for Entries<State> {
    fn default() -> Self {
        Self {
            list: gio::ListStore::new::<QueueItem>(),
            unread: HashMap::new(),
            last_id: 0,
        }
    }
}

impl<State: 'static> Entries<State> {
    /// The entries, for a list to show.
    #[must_use]
    pub fn model(&self) -> &gio::ListStore {
        &self.list
    }

    /// The entries, in order.
    pub fn iter(&self) -> impl Iterator<Item = QueueEntry<State>> + '_ {
        let items = self.list.iter::<QueueItem>();
        items.filter_map(|item| QueueEntry::of(&item.ok()?))
    }

    /// How many there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.list.n_items() as usize
    }

    /// Whether there is none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The one with this [`QueueEntry::id`].
    #[must_use]
    pub fn find(&self, id: u64) -> Option<QueueEntry<State>> {
        self.iter().find(|entry| entry.id() == id)
    }

    /// Where `entry` is, from 0.
    #[must_use]
    pub fn position(&self, entry: &QueueEntry<State>) -> Option<u32> {
        self.list.find(entry.item())
    }

    /// The one at `position`.
    #[must_use]
    pub fn at(&self, position: u32) -> Option<QueueEntry<State>> {
        QueueEntry::of(&self.list.item(position)?)
    }

    /// An entry that is not in the queue yet.
    pub fn make(&mut self, state: State) -> QueueEntry<State> {
        self.last_id += 1;
        QueueEntry::new(self.last_id, state)
    }

    /// Put `added` at the end, once, however many they are.
    pub fn append(&self, added: &[QueueEntry<State>]) {
        let items: Vec<_> = added.iter().map(|entry| entry.item().clone()).collect();
        self.list.extend_from_slice(&items);
    }

    /// Put `entries` in the place of the one at `position`.
    pub fn replace(&self, position: u32, entries: &[QueueEntry<State>]) {
        let items: Vec<_> = entries.iter().map(|entry| entry.item().clone()).collect();
        self.list.splice(position, 1, &items);
    }

    /// Whether some file is still being read.
    #[must_use]
    pub fn is_reading(&self) -> bool {
        !self.unread.is_empty()
    }

    /// The file of `entry` is being read.
    pub fn await_reading(&mut self, entry: QueueEntry<State>) {
        self.unread.insert(entry.id(), entry);
    }

    /// The entry `id`, while its file is being read.
    #[must_use]
    pub fn unread(&self, id: u64) -> Option<&QueueEntry<State>> {
        self.unread.get(&id)
    }

    /// The entry `id`, whose file was read; nothing where it left before.
    pub fn take_read(&mut self, id: u64) -> Option<QueueEntry<State>> {
        self.unread.remove(&id)
    }

    /// Take `entry` out. Tells whether it was here.
    pub fn remove(&mut self, entry: &QueueEntry<State>) -> bool {
        let Some(position) = self.position(entry) else {
            return false;
        };
        self.list.remove(position);
        self.unread.remove(&entry.id());
        true
    }

    /// Take everything out.
    pub fn clear(&mut self) {
        self.list.remove_all();
        self.unread.clear();
    }

    /// Move `entry` to where `target` is.
    pub fn move_to(&self, entry: &QueueEntry<State>, target: &QueueEntry<State>) {
        let (Some(from), Some(to)) = (self.position(entry), self.position(target)) else {
            return;
        };
        if from != to {
            self.list.remove(from);
            self.list.insert(to, entry.item());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(names: &[&'static str]) -> Entries<&'static str> {
        let mut entries = Entries::default();
        let made: Vec<_> = names.iter().map(|name| entries.make(*name)).collect();
        entries.append(&made);
        entries
    }

    fn names(entries: &Entries<&'static str>) -> Vec<&'static str> {
        entries.iter().map(|entry| *entry.state()).collect()
    }

    #[test]
    fn an_entry_moves_to_where_it_is_dropped() {
        let entries = with(&["a", "b", "c"]);
        let all: Vec<_> = entries.iter().collect();
        entries.move_to(&all[0], &all[2]);
        assert_eq!(names(&entries), ["b", "c", "a"]);
        entries.move_to(&all[0], &all[1]);
        assert_eq!(names(&entries), ["a", "b", "c"]);
    }

    #[test]
    fn an_answer_for_a_removed_file_is_dropped() {
        let mut entries = with(&["a", "b"]);
        let first = entries.at(0).unwrap();
        entries.await_reading(first.clone());
        assert!(entries.remove(&first));
        assert!(!entries.remove(&first));
        assert!(!entries.is_reading());
        assert_eq!(entries.take_read(first.id()), None);
        assert_eq!(names(&entries), ["b"]);
    }

    #[test]
    fn a_change_is_told_until_disconnected() {
        let entries = with(&["a"]);
        let entry = entries.at(0).unwrap();
        let told = Rc::new(RefCell::new(Vec::new()));
        let changed = entry.connect_changed({
            let told = Rc::clone(&told);
            move |entry| told.borrow_mut().push(*entry.state())
        });
        entry.update(|name| *name = "b");
        entry.disconnect(changed);
        entry.update(|name| *name = "c");
        assert_eq!(*told.borrow(), ["b"]);
    }
}
