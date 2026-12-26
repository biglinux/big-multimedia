//! The queue on screen. Only the rows that show have widgets.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use big_gtk_kit::tooltip::{icon_button, name_control};
use big_media_convert::Error;
use big_media_data::i18n::i18n;
use gtk::{gdk, glib, pango};

use crate::conversion_details::{status, went_well};
use crate::queue::{EntryState, Queue, QueueEntry};

/// The window's actions on one entry, each taking its [`QueueEntry::id`].
pub mod actions {
    /// Take it out of the queue.
    pub const REMOVE: &str = "remove-entry";
    /// Show the source in the file manager.
    pub const SHOW_SOURCE: &str = "show-source";
    /// Show what was made of it in the file manager.
    pub const SHOW_OUTPUT: &str = "show-output";
    /// Tell how its conversion goes, or went.
    pub const SHOW_DETAILS: &str = "show-details";
    /// Tell all about the file.
    pub const DESCRIBE: &str = "describe-entry";
    /// Move the file to the Trash, or delete it.
    pub const DELETE: &str = "delete-entry";
    /// Show its waveform.
    pub const SHOW: &str = "show-entry";
    /// Hear it, or pause.
    pub const PLAY: &str = "play-entry";
}

/// What the rows follow besides their entries.
pub struct Shared {
    /// The queue keeps its order while it is converted.
    pub is_converting: Cell<bool>,
    /// Deleting a file does not go through the Trash.
    pub skips_trash: Cell<bool>,
    /// Put the first entry where the second one is.
    pub moved: Box<dyn Fn(QueueEntry, QueueEntry)>,
}

/// A list of the entries of `queue`.
#[must_use]
pub fn queue_list(queue: &Queue, shared: &Rc<Shared>) -> gtk::ListView {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup({
        let shared = Rc::clone(shared);
        move |_, item| {
            if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
                item.set_child(Some(&QueueRow::new(&shared)));
            }
        }
    });
    let row_of = |item: &glib::Object| {
        let item = item.downcast_ref::<gtk::ListItem>()?.clone();
        Some((item.child().and_downcast::<QueueRow>()?, item))
    };
    factory.connect_bind(move |_, item| {
        if let Some((row, item)) = row_of(item)
            && let Some(entry) = item.item().and_downcast::<QueueEntry>()
        {
            item.set_accessible_label(entry.state().title());
            row.bind(entry);
        }
    });
    factory.connect_unbind(move |_, item| {
        if let Some((row, _)) = row_of(item) {
            row.unbind();
        }
    });
    let list = gtk::ListView::builder()
        .model(&gtk::NoSelection::new(Some(queue.model().clone())))
        .factory(&factory)
        .css_classes(["conversion-queue"])
        .single_click_activate(true)
        .build();
    list.connect_activate(|list, position| {
        let entry = list.model().and_then(|model| model.item(position));
        if let Some(entry) = entry.and_downcast::<QueueEntry>() {
            let name = format!("win.{}", actions::SHOW);
            let _ = list.activate_action(&name, Some(&entry.id().to_variant()));
        }
    });
    list.update_property(&[gtk::accessible::Property::Label(&i18n("Files to convert"))]);
    let keys = gtk::EventControllerKey::new();
    // The list takes the arrow keys for itself.
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let shared = Rc::clone(shared);
    keys.connect_key_pressed(move |controller, key, _, modifiers| {
        let list = controller.widget().and_downcast::<gtk::ListView>();
        let is_alt = modifiers.contains(gdk::ModifierType::ALT_MASK);
        let act = match key {
            gdk::Key::Delete | gdk::Key::KP_Delete => RowKey::Remove,
            gdk::Key::Up if is_alt => RowKey::Up,
            gdk::Key::Down if is_alt => RowKey::Down,
            _ => return glib::Propagation::Proceed,
        };
        if let Some(list) = list.filter(|_| !shared.is_converting.get()) {
            act_on_focused(&list, act, &shared);
        }
        glib::Propagation::Stop
    });
    list.add_controller(keys);
    list
}

#[derive(Clone, Copy)]
enum RowKey {
    Remove,
    Up,
    Down,
}

/// Do what `key` asks of the focused row, and keep the focus in the list.
fn act_on_focused(list: &gtk::ListView, key: RowKey, shared: &Shared) {
    let row = list.focus_child().and_then(|item| item.first_child());
    let Some(entry) = row.and_downcast::<QueueRow>().and_then(|row| row.entry()) else {
        return;
    };
    let Some(model) = list.model() else {
        return;
    };
    let at = |position: u32| model.item(position).and_downcast::<QueueEntry>();
    let Some(position) = (0..model.n_items()).find(|&place| at(place).as_ref() == Some(&entry))
    else {
        return;
    };
    let focused = match key {
        RowKey::Remove => {
            let name = format!("win.{}", actions::REMOVE);
            let _ = list.activate_action(&name, Some(&entry.id().to_variant()));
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
            (shared.moved)(entry, other);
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

mod imp {
    use std::cell::{OnceCell, RefCell};
    use std::rc::Rc;

    use adw::subclass::prelude::*;
    use gtk::glib;

    use super::Shared;
    use crate::queue::QueueEntry;

    #[derive(Default)]
    pub struct QueueRow {
        pub(super) parts: OnceCell<super::Parts>,
        pub(super) shared: OnceCell<Rc<Shared>>,
        pub(super) bound: RefCell<Option<(QueueEntry, glib::SignalHandlerId)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for QueueRow {
        const NAME: &'static str = "BigAudioConverterQueueRow";
        type Type = super::QueueRow;
        type ParentType = gtk::Box;
    }

    impl ObjectImpl for QueueRow {}
    impl WidgetImpl for QueueRow {}
    impl BoxImpl for QueueRow {}
}

glib::wrapper! {
    /// One entry: its name, what it holds, and what may be done with it.
    pub struct QueueRow(ObjectSubclass<imp::QueueRow>)
        @extends gtk::Box, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

struct Parts {
    title: gtk::Label,
    subtitle: gtk::Label,
    progress: gtk::ProgressBar,
    /// Says how its conversion went, and opens the details.
    told: gtk::Button,
    output: gtk::Button,
    delete: gtk::Button,
    play: gtk::Button,
    /// The buttons that act on the entry.
    acting: Vec<gtk::Button>,
}

impl QueueRow {
    fn new(shared: &Rc<Shared>) -> Self {
        let row: Self = glib::Object::builder()
            .property("spacing", 6)
            .property("css-classes", ["queue-row"].as_slice())
            .build();
        let label = |classes: &[&str]| {
            gtk::Label::builder()
                .xalign(0.0)
                .wrap(true)
                .wrap_mode(pango::WrapMode::WordChar)
                .lines(2)
                .ellipsize(pango::EllipsizeMode::End)
                .css_classes(classes)
                .build()
        };
        let acting = |icon: &str, name: &str, action: &str, classes: &[&str]| {
            let button = icon_button(icon, name, classes);
            button.set_valign(gtk::Align::Center);
            button.set_action_name(Some(&format!("win.{action}")));
            button
        };
        let remove = acting(
            "edit-delete-symbolic",
            &i18n("Remove from queue"),
            actions::REMOVE,
            &["flat", "image-button"],
        );
        let play = acting(
            "media-playback-start-symbolic",
            &i18n("Play this file"),
            actions::PLAY,
            &["flat", "image-button"],
        );
        let text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(3)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        let title = label(&[]);
        let subtitle = label(&["caption", "dimmed"]);
        text.append(&title);
        text.append(&subtitle);
        let progress = gtk::ProgressBar::builder()
            .show_text(true)
            .valign(gtk::Align::Center)
            .visible(false)
            .build();
        let told = acting(
            "dialog-information-symbolic",
            &i18n("Details"),
            actions::SHOW_DETAILS,
            &[],
        );
        let output = acting(
            "folder-music-symbolic",
            &i18n("Show output file"),
            actions::SHOW_OUTPUT,
            &["flat", "circular", "image-button"],
        );
        let source = acting(
            "folder-open-symbolic",
            &i18n("Open Containing Folder"),
            actions::SHOW_SOURCE,
            &["flat", "image-button"],
        );
        let describe = acting(
            "help-about-symbolic",
            &i18n("More Information..."),
            actions::DESCRIBE,
            &["flat", "image-button"],
        );
        let delete = acting(
            "user-trash-symbolic",
            &i18n("Move to Trash"),
            actions::DELETE,
            &["flat", "image-button", "error"],
        );
        // Shown under the pointer or the focus, which a click leaves where it
        // was: a dialog that closes would give it back and keep them shown.
        let hidden = gtk::Box::builder().css_classes(["row-actions"]).build();
        for button in [&source, &describe, &delete] {
            button.set_focus_on_click(false);
            hidden.append(button);
        }
        for part in [
            remove.upcast_ref::<gtk::Widget>(),
            play.upcast_ref(),
            text.upcast_ref(),
            progress.upcast_ref(),
            told.upcast_ref(),
            output.upcast_ref(),
            hidden.upcast_ref(),
        ] {
            row.append(part);
        }
        let acting = vec![
            remove,
            play.clone(),
            told.clone(),
            source,
            describe,
            delete.clone(),
            output.clone(),
        ];
        let _ = row.imp().parts.set(Parts {
            title,
            subtitle,
            progress,
            told,
            output,
            delete,
            play,
            acting,
        });
        let _ = row.imp().shared.set(Rc::clone(shared));
        row.let_drag();
        row
    }

    /// The entry it shows.
    #[must_use]
    pub fn entry(&self) -> Option<QueueEntry> {
        let bound = self.imp().bound.borrow();
        bound.as_ref().map(|(entry, _)| entry.clone())
    }

    fn bind(&self, entry: QueueEntry) {
        let Some(parts) = self.imp().parts.get() else {
            return;
        };
        for button in &parts.acting {
            button.set_action_target_value(Some(&entry.id().to_variant()));
        }
        let row = self.downgrade();
        let changed = entry.connect_changed(move |entry| {
            if let Some(row) = row.upgrade() {
                row.show_state(&entry.state());
            }
        });
        self.show_state(&entry.state());
        self.imp().bound.replace(Some((entry, changed)));
    }

    fn unbind(&self) {
        if let Some((entry, changed)) = self.imp().bound.take() {
            entry.disconnect(changed);
        }
    }

    fn show_state(&self, state: &EntryState) {
        let (Some(parts), Some(shared)) = (self.imp().parts.get(), self.imp().shared.get()) else {
            return;
        };
        parts.title.set_label(state.title());
        parts.subtitle.set_label(&state.subtitle());
        if state.is_active {
            self.add_css_class("active-entry");
        } else {
            self.remove_css_class("active-entry");
        }
        parts.play.set_sensitive(state.sound.is_some());
        let (icon, name) = if state.is_playing {
            ("media-playback-pause-symbolic", i18n("Pause"))
        } else {
            ("media-playback-start-symbolic", i18n("Play this file"))
        };
        if parts.play.icon_name().as_deref() != Some(icon) {
            parts.play.set_icon_name(icon);
            name_control(&parts.play, &name);
        }
        parts.progress.set_visible(state.progress.is_some());
        if let Some(progress) = state.progress {
            parts.progress.set_fraction(progress);
            let percent = (progress * 100.0) as u32;
            parts.progress.set_text(Some(&format!("{percent}%")));
        }
        let outcome = state.outcome.as_ref();
        parts
            .told
            .set_visible(outcome.is_some() || state.progress.is_some());
        let (icon, class) = match outcome {
            None => ("dialog-information-symbolic", "dimmed"),
            Some(outcome) if went_well(outcome) => ("object-select-symbolic", "success"),
            Some(Err(Error::Failed { .. })) => ("dialog-error-symbolic", "error"),
            Some(_) => ("dialog-warning-symbolic", "warning"),
        };
        if parts.told.icon_name().as_deref() != Some(icon) || outcome.is_some() {
            parts.told.set_icon_name(icon);
            parts
                .told
                .set_css_classes(&["flat", "circular", "image-button", class]);
            // How far it got is in the bar beside it.
            let name = match outcome {
                Some(_) => i18n("Details: {status}").replace("{status}", &status(state)),
                None => i18n("Details"),
            };
            name_control(&parts.told, &name);
        }
        let has_output = matches!(outcome, Some(Ok(made)) if !made.outputs.is_empty());
        parts.output.set_visible(has_output);
        let deleting = if shared.skips_trash.get() {
            i18n("Delete Permanently")
        } else {
            i18n("Move to Trash")
        };
        name_control(&parts.delete, &deleting);
    }

    /// Rows are put in order by dragging one onto another.
    fn let_drag(&self) {
        let source = gtk::DragSource::builder()
            .actions(gdk::DragAction::MOVE)
            .build();
        source.connect_prepare(|source, _, _| {
            let row = source.widget().and_downcast::<Self>()?;
            let is_converting = row.imp().shared.get()?.is_converting.get();
            let entry = row.entry().filter(|_| !is_converting)?;
            Some(gdk::ContentProvider::for_value(&entry.to_value()))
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
        self.add_controller(source);
        let target = gtk::DropTarget::new(QueueEntry::static_type(), gdk::DragAction::MOVE);
        target.connect_drop(|target, value, _, _| {
            let Some(row) = target.widget().and_downcast::<Self>() else {
                return false;
            };
            let (Ok(entry), Some(other)) = (value.get::<QueueEntry>(), row.entry()) else {
                return false;
            };
            let Some(shared) = row.imp().shared.get() else {
                return false;
            };
            let is_moved = entry != other && !shared.is_converting.get();
            if is_moved {
                (shared.moved)(entry, other);
            }
            is_moved
        });
        self.add_controller(target);
    }
}
