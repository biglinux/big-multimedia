//! A queue on screen, whose rows are put in order with the pointer and the
//! keyboard. Only the rows that show have widgets.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::order::{Ordering, entry_of, order_by_dragging, order_with_keys};
use crate::queue::{Entries, QueueEntry};

/// What a converter puts in a row. It never holds the row nor its list item
/// strongly, as the row holds it.
pub trait RowContent: 'static {
    /// What there is to show of an entry.
    type State: 'static;

    /// The buttons whose action is about the entry, and takes its id.
    fn acting(&self) -> &[gtk::Button];

    /// Show `state`, of the entry it is given or as that changed.
    fn show(self: &Rc<Self>, state: &Self::State);

    /// The row shows no entry for now.
    fn clear(&self) {}
}

mod imp {
    use std::cell::OnceCell;

    use gtk::glib;
    use gtk::subclass::prelude::*;

    /// Shows the entry of a list item, or none.
    type Follow = Box<dyn Fn(Option<&glib::Object>)>;

    #[derive(Default)]
    pub struct QueueRow {
        /// What a screen reader stops at.
        pub(super) item: glib::WeakRef<gtk::ListItem>,
        pub(super) follow: OnceCell<Follow>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for QueueRow {
        const NAME: &'static str = "BigConverterQueueRow";
        type Type = super::QueueRow;
        type ParentType = gtk::Box;
    }

    impl ObjectImpl for QueueRow {}
    impl WidgetImpl for QueueRow {}
    impl BoxImpl for QueueRow {}
}

glib::wrapper! {
    /// The box of one entry.
    pub struct QueueRow(ObjectSubclass<imp::QueueRow>)
        @extends gtk::Box, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

impl QueueRow {
    /// The entry it shows.
    #[must_use]
    pub fn entry<State: 'static>(&self) -> Option<QueueEntry<State>> {
        QueueEntry::of(&self.imp().item.upgrade()?.item()?)
    }

    fn follow(&self, item: Option<&glib::Object>) {
        if let Some(follow) = self.imp().follow.get() {
            follow(item);
        }
    }
}

/// A list of `entries` with the accessible name `name`. `make` fills the empty
/// box of a row, which is in the list item it is given.
pub fn queue_list<Content: RowContent>(
    entries: &Entries<Content::State>,
    ordering: &Rc<Ordering<QueueEntry<Content::State>>>,
    name: &str,
    make: impl Fn(&QueueRow, &gtk::ListItem) -> Content + 'static,
) -> gtk::ListView {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup({
        let ordering = Rc::clone(ordering);
        move |_, item| {
            if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
                let row: QueueRow = glib::Object::builder()
                    .property("css-classes", ["queue-row"].as_slice())
                    .build();
                row.imp().item.set(Some(item));
                let content = Rc::new(make(&row, item));
                let _ = row.imp().follow.set(Box::new(following(content)));
                order_by_dragging(&row, &ordering, entry_of);
                item.set_child(Some(&row));
            }
        }
    });
    let row_of = |item: &glib::Object| {
        let item = item.downcast_ref::<gtk::ListItem>()?.clone();
        Some((item.child().and_downcast::<QueueRow>()?, item))
    };
    factory.connect_bind(move |_, item| {
        if let Some((row, item)) = row_of(item) {
            row.follow(item.item().as_ref());
        }
    });
    factory.connect_unbind(move |_, item| {
        if let Some((row, _)) = row_of(item) {
            row.follow(None);
        }
    });
    let list = gtk::ListView::builder()
        .model(&gtk::NoSelection::new(Some(entries.model().clone())))
        .factory(&factory)
        .css_classes(["conversion-queue"])
        .build();
    list.update_property(&[gtk::accessible::Property::Label(name)]);
    order_with_keys(&list, ordering);
    list
}

/// Keeps `content` on the entry of the item it was last given.
fn following<Content: RowContent>(content: Rc<Content>) -> impl Fn(Option<&glib::Object>) {
    let shown = RefCell::new(None::<(QueueEntry<Content::State>, glib::SignalHandlerId)>);
    move |item| {
        if let Some((entry, changed)) = shown.take() {
            entry.disconnect(changed);
        }
        let Some(entry) = item.and_then(QueueEntry::of) else {
            content.clear();
            return;
        };
        for button in content.acting() {
            button.set_action_target_value(Some(&entry.id().to_variant()));
        }
        content.show(&entry.state());
        let changed = entry.connect_changed({
            let content = Rc::downgrade(&content);
            move |entry| {
                if let Some(content) = content.upgrade() {
                    content.show(&entry.state());
                }
            }
        });
        shown.replace(Some((entry, changed)));
    }
}
