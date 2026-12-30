//! The dialog with everything about the conversion of one file: how it ended,
//! how long it took and FFmpeg's log.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use big_gtk_kit::dialog::{Dialog, WeakDialog};
use big_gtk_kit::dialog_page::BigDialogPage;
use big_gtk_kit::file_dialog::{self, FileRequest};
use big_media_components::player_chrome::spawn_blocking_result;
use big_media_data::i18n::i18n;
use big_os_kit::storage::atomic_save_document;
use big_relm4_components::feedback::announce::announce;
use gtk::{gio, glib};

use crate::log::Log;

/// Room for the unfolded log and what is around it.
const HEIGHT_WITH_LOG: i32 = 560;

/// Bytes of the technical words shown apart from the log, which has them all.
const MOST_TECHNICAL: usize = 1024;

/// A line of the details: "Converting with", "Radeon RX 6600".
#[derive(Debug, Clone)]
pub struct Told {
    /// What is told of.
    pub title: String,
    /// What there is to tell; it may have several lines.
    pub text: String,
}

/// An open dialog with the details of one file.
#[derive(Clone)]
pub struct Details {
    dialog: WeakDialog,
    status: glib::WeakRef<adw::ActionRow>,
}

impl Details {
    /// Show over `parent` what there is to tell of the file `name`: how it
    /// goes, then `told`, then the `log`, which goes on as FFmpeg does.
    pub fn show(
        parent: &impl IsA<gtk::Widget>,
        name: &str,
        status: &str,
        told: &[Told],
        log: &Rc<Log>,
    ) -> Self {
        let title = i18n("Details of {name}").replace("{name}", name);
        let dialog = Dialog::builder(Some(parent))
            .title(&title)
            .content_width(620)
            .build();
        let page = BigDialogPage::scrolled();
        page.header()
            .set_title_widget(Some(&adw::WindowTitle::new(&title, "")));
        page.content().set_spacing(16);
        // As high as what it holds, up to the window.
        let scrolled = page
            .content()
            .ancestor(gtk::ScrolledWindow::static_type())
            .and_downcast::<gtk::ScrolledWindow>();
        if let Some(scrolled) = scrolled {
            scrolled.set_propagate_natural_height(true);
        }

        let list = boxed_list();
        let status = told_row(&i18n("Status"), status);
        list.append(&status);
        for told in told {
            list.append(&told_row(&told.title, &told.text));
        }
        page.content().append(&list);
        if !log.is_empty() {
            page.content().append(&log_list(&dialog, log));
            page.content().append(&log_actions(&dialog, name, log));
        }
        dialog.set_child(Some(&page.into_root()));
        dialog.present();
        Self {
            dialog: dialog.downgrade(),
            status: status.downgrade(),
        }
    }

    /// Say how it goes now. Tells whether the dialog is still open.
    pub fn tell(&self, status: &str) -> bool {
        let row = self.dialog.upgrade().and(self.status.upgrade());
        if let Some(row) = &row {
            row.set_subtitle(status);
        }
        row.is_some()
    }
}

/// The last of the technical words of a failure, which say what ended it.
#[must_use]
pub fn end_of(words: &str) -> &str {
    let from = words.len().saturating_sub(MOST_TECHNICAL);
    &words[words.ceil_char_boundary(from)..]
}

fn boxed_list() -> gtk::ListBox {
    gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build()
}

fn told_row(title: &str, text: &str) -> adw::ActionRow {
    adw::ActionRow::builder()
        .use_markup(false)
        .title(title)
        .subtitle(text)
        .subtitle_selectable(true)
        .css_classes(["property"])
        .build()
}

/// The log, folded: most people never need it.
fn log_list(dialog: &Dialog, log: &Rc<Log>) -> gtk::ListBox {
    let row = adw::ExpanderRow::builder()
        .title(i18n("FFmpeg Log"))
        .subtitle(i18n("In English, for whoever is going to help you"))
        .build();
    // Made when it unfolds, as the text may be long.
    row.connect_expanded_notify({
        let log = Rc::clone(log);
        let dialog = dialog.downgrade();
        let is_made = Cell::new(false);
        move |row| {
            if row.is_expanded() && !is_made.replace(true) {
                row.add_row(&log_view(&log));
                // A dialog keeps the height its content had as it opened.
                if let Some(dialog) = dialog.upgrade() {
                    dialog.set_content_height(HEIGHT_WITH_LOG);
                }
            }
        }
    });
    let list = boxed_list();
    list.append(&row);
    list
}

fn log_view(log: &Rc<Log>) -> gtk::ScrolledWindow {
    let text = gtk::TextView::builder()
        .buffer(&log.buffer())
        .editable(false)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .left_margin(12)
        .right_margin(12)
        .top_margin(12)
        .bottom_margin(12)
        // Tab goes on to the buttons.
        .accepts_tab(false)
        .build();
    text.update_property(&[gtk::accessible::Property::Label(&i18n("FFmpeg Log"))]);
    gtk::ScrolledWindow::builder()
        .child(&text)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .height_request(280)
        .build()
}

fn log_actions(dialog: &Dialog, name: &str, log: &Rc<Log>) -> gtk::Box {
    let said = gtk::Label::builder()
        .label(i18n(
            "The log has the names of files and folders of this computer.",
        ))
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dimmed"])
        .build();
    let copy = gtk::Button::with_label(&i18n("Copy Log"));
    copy.connect_clicked({
        let log = Rc::clone(log);
        let said = said.downgrade();
        move |copy| {
            copy.clipboard().set_text(&log.text());
            say(&said, &i18n("Log copied"));
        }
    });
    let save = gtk::Button::with_label(&i18n("Save Log…"));
    save.connect_clicked({
        let log = Rc::clone(log);
        let said = said.downgrade();
        let dialog = dialog.downgrade();
        let request = FileRequest::save_file(format!("{name}.log")).titled(i18n("Save Log"));
        move |save| {
            let window = save.root().and_downcast::<gtk::Window>();
            let log = Rc::clone(&log);
            let said = said.clone();
            let dialog = dialog.clone();
            file_dialog::present(window.as_ref(), request.clone(), move |chosen| {
                if dialog.upgrade().is_some() {
                    save_log(chosen, &log, said);
                }
            });
        }
    });
    let buttons = gtk::Box::builder()
        .spacing(8)
        .halign(gtk::Align::End)
        .build();
    buttons.append(&copy);
    buttons.append(&save);
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .build();
    column.append(&said);
    column.append(&buttons);
    column
}

/// Write the log where the person chose; `said` tells how that went.
fn save_log(
    chosen: Result<Option<gio::File>, glib::Error>,
    log: &Log,
    said: glib::WeakRef<gtk::Label>,
) {
    let failed = |problem: &str| format!("{} {problem}", i18n("The log could not be saved."));
    let path = match chosen {
        Ok(None) => return,
        Ok(Some(file)) => file.path(),
        Err(error) => return say(&said, &failed(error.message())),
    };
    let Some(path) = path else {
        return say(&said, &failed(&i18n("Choose a folder of this computer.")));
    };
    let text = log.text();
    spawn_blocking_result(
        move || atomic_save_document(&path, text.as_bytes()).map_err(|error| error.to_string()),
        move |saved| match saved {
            Ok(()) => say(&said, &i18n("Log saved")),
            Err(problem) => say(&said, &failed(&problem)),
        },
    );
}

/// Told in the dialog, under the buttons that were pressed.
fn say(said: &glib::WeakRef<gtk::Label>, text: &str) {
    if let Some(said) = said.upgrade() {
        said.set_label(text);
        announce(&said, text, gtk::AccessibleAnnouncementPriority::Medium);
    }
}
