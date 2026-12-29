//! The Review Unavailable Files dialog: songs of the library whose files are
//! gone, a page at a time. It removes records and never files, chooses none by
//! itself, and does not take a disk that is off for a missing file.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use adw::prelude::*;
use big_media_data::db::DbHandle;
use big_media_data::db::unavailable::{self, Availability, ReviewItem};
use big_media_data::i18n::{i18n, ni18n};
use big_relm4_components::layout::dialog_page::BigDialogPage;
use gtk::{glib, pango};

#[derive(Default)]
struct PageState {
    cursor: i64,
    upper: Option<i64>,
    next: Option<i64>,
    entries: Vec<(ReviewItem, gtk::CheckButton)>,
}

#[derive(Clone)]
struct View {
    state: Rc<RefCell<PageState>>,
    busy: Rc<Cell<bool>>,
    cancel: Arc<AtomicBool>,
    db: DbHandle,
    status: glib::WeakRef<gtk::Label>,
    list: glib::WeakRef<gtk::ListBox>,
    refresh: glib::WeakRef<gtk::Button>,
    next: glib::WeakRef<gtk::Button>,
    remove: glib::WeakRef<gtk::Button>,
    parent: glib::WeakRef<gtk::Window>,
    /// Gets the ids of the records removed.
    removed: Rc<dyn Fn(HashSet<i64>)>,
    queue_unsaved: Rc<dyn Fn() -> bool>,
}

/// `queue_unsaved` says whether the queue in use differs from the saved one, the
/// only one a review reads.
pub(super) fn show(
    parent: &gtk::Window,
    db: DbHandle,
    on_removed: impl Fn(HashSet<i64>) + 'static,
    queue_unsaved: impl Fn() -> bool + 'static,
) {
    let dialog = big_gtk_kit::dialog::Dialog::builder(Some(parent))
        .title(i18n("Review Unavailable Files"))
        .content_width(640)
        .content_height(560)
        .build();
    // The header carries the title and the close button; the review actions
    // sit in a bar at the bottom, removal apart on the right.
    let page = BigDialogPage::plain();
    let root = page.content().clone();
    root.set_spacing(12);
    let description = gtk::Label::builder()
        .label(i18n(
            "Reconnect external drives before reviewing. Removing records forgets their ratings and saved playlist links, but never deletes media files or interrupts current playback.",
        ))
        .wrap(true)
        .xalign(0.0)
        .css_classes(["dimmed"])
        .build();
    root.append(&description);
    let status = gtk::Label::builder()
        .label(i18n("Checking the library…"))
        .wrap(true)
        .xalign(0.0)
        .css_classes(["heading"])
        .build();
    root.append(&status);
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    big_media_widgets::list::row_keys::activate_rows_on_space(&list);
    list.connect_row_activated(|_, row| {
        let check = big_gtk_kit::widget_tree::descendants(row)
            .find_map(|widget| widget.downcast::<gtk::CheckButton>().ok());
        if let Some(check) = check {
            check.set_active(!check.is_active());
        }
    });
    list.add_css_class("boxed-list");
    let scroll = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&list)
        .build();
    root.append(&scroll);

    let actions = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    let restart = gtk::Button::with_label(&i18n("Restart Review"));
    let refresh = gtk::Button::with_label(&i18n("Check Again"));
    let next = gtk::Button::with_label(&i18n("Continue Checking"));
    let remove = gtk::Button::builder()
        .label(i18n("Remove Selected Records"))
        .hexpand(true)
        .halign(gtk::Align::End)
        .css_classes(["destructive-action"])
        .build();
    actions.append(&restart);
    actions.append(&refresh);
    actions.append(&next);
    actions.append(&remove);
    page.root().add_bottom_bar(&actions);
    dialog.set_child(Some(page.root()));
    let view = View {
        state: Rc::new(RefCell::new(PageState::default())),
        busy: Rc::new(Cell::new(false)),
        cancel: Arc::new(AtomicBool::new(false)),
        db,
        status: status.downgrade(),
        list: list.downgrade(),
        refresh: refresh.downgrade(),
        next: next.downgrade(),
        remove: remove.downgrade(),
        parent: parent.downgrade(),
        removed: Rc::new(on_removed),
        queue_unsaved: Rc::new(queue_unsaved),
    };
    let v = view.clone();
    restart.connect_clicked(move |_| {
        if !v.busy.get() {
            v.state.borrow_mut().upper = None;
            v.load(0);
        }
    });
    let v = view.clone();
    refresh.connect_clicked(move |_| {
        let cursor = v.state.borrow().cursor;
        v.load(cursor);
    });
    let v = view.clone();
    next.connect_clicked(move |_| {
        let cursor = v.state.borrow().next;
        if let Some(cursor) = cursor {
            v.load(cursor);
        }
    });
    let v = view.clone();
    remove.connect_clicked(move |_| v.confirm_removal());
    let cancel = view.cancel.clone();
    dialog.connect_closed(move |_| {
        cancel.store(true, Ordering::Release);
    });
    dialog.present();
    view.load(0);
}

impl View {
    fn message(&self, text: &str) {
        if let Some(status) = self.status.upgrade() {
            status.set_text(text);
        }
    }
    fn busy(&self, busy: bool) {
        self.busy.set(busy);
        if let Some(next) = self.next.upgrade() {
            next.set_sensitive(!busy && self.state.borrow().next.is_some());
        }
        if let Some(remove) = self.remove.upgrade() {
            remove.set_sensitive(
                !busy
                    && self
                        .state
                        .borrow()
                        .entries
                        .iter()
                        .any(|(item, _)| item.availability == Availability::Missing),
            );
        }
    }
    fn load(&self, cursor: i64) {
        if self.cancel.load(Ordering::Acquire) || self.busy.get() {
            return;
        }
        self.busy(true);
        self.message(&i18n("Checking the library…"));
        let db = self.db.clone();
        let cancel = self.cancel.clone();
        let upper = self.state.borrow().upper;
        let view = self.clone();
        big_media_runtime::saving::write_in_background(
            true,
            move || unavailable::page(&db, cursor, upper, &cancel).map_err(std::io::Error::other),
            move |result| {
                if view.cancel.load(Ordering::Acquire) {
                    return;
                }
                match result {
                    Ok(page) => view.show_page(cursor, page),
                    Err(_) => view.message(&i18n(
                        "The library could not be checked completely. Previous results are kept. Check the drive or database and retry.",
                    )),
                }
                view.busy(false);
                view.keep_focus();
            },
        );
    }
    /// Move the keyboard to Check Again when the row or button it was on is gone
    /// or off: with the focus nowhere, Escape does not close the dialog.
    fn keep_focus(&self) {
        let Some(refresh) = self.refresh.upgrade() else {
            return;
        };
        let focus = refresh.root().and_then(|root| root.focus());
        let held = focus.is_some_and(|focus| {
            focus.is_mapped()
                && focus.is_sensitive()
                && (focus.is::<gtk::Button>()
                    || focus.is::<gtk::CheckButton>()
                    || focus.is::<gtk::ListBoxRow>())
        });
        if !held {
            refresh.grab_focus();
        }
    }
    fn show_page(&self, cursor: i64, page: unavailable::ReviewPage) {
        let Some(list) = self.list.upgrade() else {
            return;
        };
        while let Some(child) = list.first_child() {
            list.remove(&child);
        }
        let count = page.entries.len();
        // An empty list would stand as a blank card: the status says it all.
        if let Some(scroll) = list.ancestor(gtk::ScrolledWindow::static_type()) {
            scroll.set_visible(count > 0);
        }
        let mut state = self.state.borrow_mut();
        state.entries.clear();
        state.cursor = cursor;
        state.upper = Some(page.upper_id);
        state.next = page.next_after;
        for item in page.entries {
            let check = review_row(&list, &item);
            state.entries.push((item, check));
        }
        drop(state);
        let progress = if page.next_after.is_none() {
            i18n("End of this review snapshot. Restart to include new imports.")
        } else {
            i18n("Continue to check the next part of your library.")
        };
        let checked = ni18n(
            "{count} record checked",
            "{count} records checked",
            page.checked as u64,
        )
        .replace("{count}", &page.checked.to_string());
        let found = ni18n(
            "{count} record needs review",
            "{count} records need review",
            count as u64,
        )
        .replace("{count}", &count.to_string());
        self.message(&format!("{checked} · {found}. {progress}"));
    }
    /// Whether the queue in use is not saved yet, which the person is then told.
    fn waits_for_queue(&self) -> bool {
        let waits = (self.queue_unsaved)();
        if waits {
            self.message(&i18n(
                "The playback queue has changes that are not saved yet, so nothing was removed. Try again once they are saved.",
            ));
        }
        waits
    }
    fn confirm_removal(&self) {
        if self.busy.get() || self.cancel.load(Ordering::Acquire) {
            return;
        }
        let selected: Vec<_> = self
            .state
            .borrow()
            .entries
            .iter()
            .filter(|(item, check)| item.availability == Availability::Missing && check.is_active())
            .map(|(item, _)| item.clone())
            .collect();
        if selected.is_empty() {
            self.message(&i18n("Select the missing records you want to remove."));
            return;
        }
        if self.waits_for_queue() {
            return;
        }
        let Some(parent) = self.parent.upgrade() else {
            return;
        };
        let mut body = format!(
            "{}: {}. {}",
            i18n("Selected records"),
            selected.len(),
            i18n(
                "Their ratings and saved playlist links will be removed. Media files will not be deleted. A restored file or changed record cancels the whole selection.",
            )
        );
        let queued = selected.iter().filter(|item| item.in_queue).count();
        if queued > 0 {
            body.push('\n');
            body.push_str(
                &ni18n(
                    "{count} selected song is in the playback queue.",
                    "{count} selected songs are in the playback queue.",
                    queued as u64,
                )
                .replace("{count}", &queued.to_string()),
            );
        }
        let view = self.clone();
        let answered = move |remove: bool| {
            if !remove || view.cancel.load(Ordering::Acquire) || view.waits_for_queue() {
                return;
            }
            // Not while the question is open: the button it was asked from takes
            // the focus back.
            view.busy(true);
            view.message(&i18n("Rechecking the selection and updating the library…"));
            let db = view.db.clone();
            let cancel = view.cancel.clone();
            let selected = selected.clone();
            let ids = selected.iter().map(|item| item.track.id).collect();
            let view = view.clone();
            big_media_runtime::saving::write_in_background(
                false,
                move || {
                    unavailable::remove_reviewed(&db, &selected, &cancel)
                        .map_err(std::io::Error::other)
                },
                move |result| {
                    if result.is_ok() {
                        (view.removed)(ids);
                    }
                    if view.cancel.load(Ordering::Acquire) {
                        return;
                    }
                    view.busy(false);
                    if result.is_ok() {
                        view.state.borrow_mut().upper = None;
                        view.load(0);
                    } else {
                        view.message(&i18n(
                            "Removal was not confirmed. A file may be available again or a record changed. Check again before selecting records.",
                        ));
                        view.keep_focus();
                    }
                },
            );
        };
        big_relm4_components::feedback::confirm::confirm_destructive(
            Some(&parent),
            &i18n("Remove Selected Library Records?"),
            &body,
            &i18n("Remove Records"),
            &i18n("Cancel"),
            answered,
        );
    }
}

/// Append one review row to `list` and return its selection check button.
fn review_row(list: &gtk::ListBox, item: &ReviewItem) -> gtk::CheckButton {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    row.set_margin_top(8);
    row.set_margin_bottom(8);
    row.set_margin_start(10);
    row.set_margin_end(10);
    let check = gtk::CheckButton::new();
    check.set_sensitive(item.availability == Availability::Missing);
    check.set_valign(gtk::Align::Center);
    check.update_property(&[gtk::accessible::Property::Label(&format!(
        "{} {}",
        i18n("Select"),
        item.track.display_title()
    ))]);
    row.append(&check);
    let text = gtk::Box::new(gtk::Orientation::Vertical, 3);
    text.set_hexpand(true);
    let title = gtk::Label::new(Some(&item.track.display_title()));
    title.set_xalign(0.0);
    title.set_ellipsize(pango::EllipsizeMode::End);
    text.append(&title);
    let path_text = if item.availability == Availability::NotLocal {
        i18n("Remote or unsupported location: not eligible for removal here")
    } else {
        item.track.file_path.clone()
    };
    let path = gtk::Label::new(Some(&path_text));
    path.set_xalign(0.0);
    path.set_ellipsize(pango::EllipsizeMode::Middle);
    path.add_css_class("dimmed");
    text.append(&path);
    let reason = match item.availability {
        Availability::Missing => {
            i18n("Not found; select only if you want to forget this library record")
        }
        Availability::FolderMissing => i18n(
            "Its music folder is not connected; reconnect the drive, or remove the folder in Music Folders and review again to forget its songs",
        ),
        Availability::NoAccess => {
            i18n("Access could not be verified; check permissions before reviewing")
        }
        Availability::NotRegular => i18n("This location is not a regular media file"),
        Availability::NotLocal => i18n("Remote items are not checked as local files"),
        Availability::Present => i18n("Available again"),
    };
    let mut facts = format!(
        "{reason} · {}: {} · {}: {}",
        i18n("Rating"),
        item.track.rating,
        i18n("Saved playlists"),
        item.playlist_count
    );
    if item.in_queue {
        facts.push_str(" · ");
        facts.push_str(&i18n("In the playback queue"));
    }
    let detail = gtk::Label::new(Some(&facts));
    detail.set_wrap(true);
    detail.set_xalign(0.0);
    text.append(&detail);
    row.append(&text);
    let entry = gtk::ListBoxRow::builder()
        .child(&row)
        .activatable(item.availability == Availability::Missing)
        .build();
    entry.update_property(&[
        gtk::accessible::Property::Label(&item.track.display_title()),
        gtk::accessible::Property::Description(&facts),
    ]);
    list.append(&entry);
    check
}

#[cfg(test)]
mod tests {
    use super::*;
    use big_media_data::db::{models::Track, queries, schema};
    use std::sync::Mutex;

    fn find(root: &gtk::Widget, wanted: impl Fn(&gtk::Widget) -> bool) -> Option<gtk::Widget> {
        big_gtk_kit::widget_tree::descendants(root).find(wanted)
    }

    /// Guards: security refusal: Cancel removes nothing, and a record whose
    /// place is not simply empty is never removed with the missing ones.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn only_confirmed_missing_records_go() {
        gtk::init().expect("isolated GTK session");
        adw::init().expect("libadwaita");
        let music = tempfile::tempdir().expect("music folder");
        let missing = music.path().join("missing.flac");
        let folder = music.path().join("folder.flac");
        std::fs::create_dir(&folder).expect("a folder where the song was");
        let conn = rusqlite::Connection::open_in_memory().expect("library");
        schema::run_migrations(&conn).expect("schema");
        for path in [&missing, &folder] {
            let path = big_media_engines::url::path_text(path);
            queries::insert_track(&conn, &Track::new_external_path(path)).expect("song");
        }
        let db: DbHandle = Arc::new(Mutex::new(conn));
        let window = big_media_widgets::layout::secondary_window::secondary_window(|builder| {
            builder.default_width(900).default_height(700)
        });
        window.present();
        let context = gtk::glib::MainContext::default();
        let settle = || {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(700);
            while std::time::Instant::now() < until {
                context.iteration(false);
            }
        };
        let press = |label: &str| {
            let button = find(window.upcast_ref(), |widget| {
                widget.is_mapped()
                    && widget
                        .downcast_ref::<gtk::Button>()
                        .is_some_and(|button| button.label().as_deref() == Some(label))
            });
            let button = button.unwrap_or_else(|| panic!("no {label} button"));
            button.grab_focus();
            button
                .downcast_ref::<gtk::Button>()
                .expect("button")
                .emit_clicked();
            settle();
        };
        let asked = || {
            find(window.upcast_ref(), |widget| {
                widget.is_mapped() && widget.is::<adw::AlertDialog>()
            })
            .is_some()
        };
        let focused = || {
            let button = gtk::prelude::GtkWindowExt::focus(&window).and_downcast::<gtk::Button>();
            button.and_then(|button| button.label())
        };
        let check_all = || {
            let list = find(window.upcast_ref(), gtk::Widget::is::<gtk::ListBox>);
            let list = list.and_downcast::<gtk::ListBox>().expect("list");
            for index in 0..2 {
                let row = list.row_at_index(index).expect("row");
                let check = find(row.upcast_ref(), gtk::Widget::is::<gtk::CheckButton>);
                check
                    .and_downcast::<gtk::CheckButton>()
                    .expect("check")
                    .set_active(true);
            }
        };
        let left = || {
            let conn = db.lock().expect("library lock");
            let tracks = queries::get_library_tracks(&conn, &[], "", None).expect("songs");
            tracks.len()
        };

        let gone = Rc::new(RefCell::new(HashSet::new()));
        let removed = gone.clone();
        let unsaved = Rc::new(Cell::new(false));
        let queue_unsaved = unsaved.clone();
        show(
            &window.clone().upcast(),
            db.clone(),
            move |ids| removed.borrow_mut().extend(ids),
            move || queue_unsaved.get(),
        );
        settle();
        check_all();
        press("Remove Selected Records");
        press("Cancel");
        assert_eq!(left(), 2);
        assert!(gone.borrow().is_empty());
        assert_eq!(focused().as_deref(), Some("Remove Selected Records"));
        unsaved.set(true);
        press("Remove Selected Records");
        assert!(!asked(), "asked with an unsaved queue");
        unsaved.set(false);
        press("Remove Selected Records");
        unsaved.set(true);
        press("Remove Records");
        assert_eq!(left(), 2);
        unsaved.set(false);
        press("Remove Selected Records");
        press("Remove Records");
        assert_eq!(left(), 1);
        assert_eq!(*gone.borrow(), HashSet::from([1]));
        let conn = db.lock().expect("library lock");
        let folder = big_media_engines::url::path_text(&folder);
        let kept = queries::get_track_by_path(&conn, &folder).expect("song");
        assert!(kept.is_some());
        drop(conn);
        window.destroy();
    }
}
