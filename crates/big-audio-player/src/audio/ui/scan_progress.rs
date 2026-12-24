//! Progress reflects committed imports; only Cancel Scan stops the scan, which
//! goes on when the dialog is closed.
//! A scan that ends cleanly within a second shows nothing, as the library
//! filling in says it; one that runs longer shows its progress and closes on
//! a clean end; a skip, a failure or a cancellation stays on screen.
use crate::audio::library_scan_engine::{LeftOut, ScanControl, ScanProblems};
use crate::i18n::{i18n, ni18n};
use adw::prelude::*;
use big_media_app::files::abbreviate_home;
use big_media_widgets::list::detail_row::{BigDetailRow, BigDetailRowSpec};
use big_relm4_components::layout::dialog_page::BigDialogPage;
use std::sync::{Arc, atomic::Ordering};

/// Wait before showing a scan, so a quick clean one never flashes a dialog.
const SHOW_AFTER: std::time::Duration = std::time::Duration::from_secs(1);

/// The scan finished with every file imported: nothing to report.
fn ended_clean(control: &ScanControl) -> bool {
    control.finished.load(Ordering::Acquire)
        && !control.cancelled.load(Ordering::Acquire)
        && !control.failed.load(Ordering::Acquire)
        && control.skipped.load(Ordering::Acquire) == 0
}

fn reason_text(reason: LeftOut) -> String {
    match reason {
        LeftOut::FolderMissing => {
            i18n("This folder was not found. If it is on a drive, connect it and scan again.")
        }
        LeftOut::FolderIncomplete => i18n("This folder could not be read to the end."),
        LeftOut::FolderLocked => i18n("You do not have permission to read this folder."),
        LeftOut::Unreadable => i18n("The player could not read this file."),
    }
}

/// A file by its name, a folder by its path.
fn left_out_name(path: &str, reason: LeftOut) -> String {
    let file = big_media_engines::url::media_path(path);
    match file.file_name() {
        Some(name) if reason == LeftOut::Unreadable => name.to_string_lossy().into_owned(),
        _ => abbreviate_home(path),
    }
}

/// One line for what a scan left out, or `None` when that is nothing.
pub(super) fn problems_text(problems: &ScanProblems) -> Option<String> {
    let (path, reason) = problems.named.first()?;
    let name = left_out_name(path, *reason);
    let others = problems.count - 1;
    let said = if others == 0 {
        format!(
            "{} {}",
            i18n("“{name}” could not be scanned.").replace("{name}", &name),
            reason_text(*reason)
        )
    } else {
        ni18n(
            "“{name}” and {count} other could not be scanned.",
            "“{name}” and {count} others could not be scanned.",
            others as u64,
        )
        .replace("{count}", &others.to_string())
        .replace("{name}", &name)
    };
    Some(format!("{said} {}", kept_text()))
}

fn kept_text() -> String {
    i18n("Songs already in the library were kept.")
}

/// The named problems, each with its reason, and how many more there were.
fn problems_list(problems: &ScanProblems) -> gtk::ScrolledWindow {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    list.update_property(&[gtk::accessible::Property::Label(&i18n("Not scanned"))]);
    for (path, reason) in &problems.named {
        let row = BigDetailRow::new(
            BigDetailRowSpec::new(left_out_name(path, *reason)).subtitle(reason_text(*reason)),
        )
        .into_root();
        row.set_tooltip_text(Some(
            &big_media_engines::url::media_path(path).to_string_lossy(),
        ));
        list.append(&row);
    }
    let unnamed = problems.count - problems.named.len();
    if unnamed > 0 {
        let more = ni18n("And {count} more", "And {count} more", unnamed as u64)
            .replace("{count}", &unnamed.to_string());
        list.append(&BigDetailRow::new(BigDetailRowSpec::new(more)).into_root());
    }
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(240)
        .child(&list)
        .build()
}

/// Show the scan `control` watches once it lasts, or did not end clean.
pub(super) fn show_if_it_lasts(parent: &gtk::Window, control: Arc<ScanControl>) {
    let parent = parent.downgrade();
    glib::timeout_add_local_once(SHOW_AFTER, move || {
        if let Some(parent) = parent.upgrade()
            && !ended_clean(&control)
        {
            show(&parent, control);
        }
    });
}

/// Show where the scan `control` watches is, or how it ended.
pub(super) fn show(parent: &gtk::Window, control: Arc<ScanControl>) {
    control.in_background.store(false, Ordering::Release);
    let dialog = big_gtk_kit::dialog::Dialog::builder(Some(parent))
        .title(i18n("Scanning the Library"))
        .content_width(440)
        .build();
    let page = BigDialogPage::plain();
    let content = page.content().clone();
    content.set_spacing(18);
    content.add_css_class("scan-progress");

    // A spinner while it reads, then an icon that says how it ended.
    let spinner = adw::Spinner::builder()
        .width_request(48)
        .height_request(48)
        .halign(gtk::Align::Center)
        .build();
    let outcome = gtk::Image::builder()
        .pixel_size(48)
        .halign(gtk::Align::Center)
        .visible(false)
        .css_classes(["scan-outcome"])
        .build();
    content.append(&spinner);
    content.append(&outcome);

    let status = gtk::Label::builder()
        .label(i18n("Reading media information…"))
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes(["title-3"])
        .build();
    content.append(&status);
    let progress = gtk::ProgressBar::builder()
        .show_text(true)
        .visible(false)
        .build();
    content.append(&progress);

    let stats = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .homogeneous(true)
        .build();
    let examined = stat_card(&stats, &i18n("Examined"));
    let imported = stat_card(&stats, &i18n("Imported"));
    let updated = stat_card(&stats, &i18n("Updated"));
    let skipped = stat_card(&stats, &i18n("Skipped"));
    content.append(&stats);

    let explanation = gtk::Label::builder()
        .label(i18n(
            "You can close this window and keep using the player: the scan goes on. Scan Now in Music Folders opens it again. Cancelling keeps earlier confirmed imports and never deletes media files.",
        ))
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes(["caption", "dim-label"])
        .build();
    content.append(&explanation);

    let cancel = gtk::Button::builder()
        .label(i18n("Cancel Scan"))
        .halign(gtk::Align::Center)
        .css_classes(["pill"])
        .build();
    content.append(&cancel);
    dialog.set_child(Some(page.root()));

    let revoke = control.clone();
    let close_dialog = dialog.downgrade();
    cancel.connect_clicked(move |button| {
        if revoke.finished.load(Ordering::Acquire) {
            if let Some(dialog) = close_dialog.upgrade() {
                dialog.close();
            }
            return;
        }
        revoke.cancelled.store(true, Ordering::Release);
        button.set_sensitive(false);
    });
    let closed = control.clone();
    dialog.connect_closed(move |_| {
        if !closed.finished.load(Ordering::Acquire) {
            closed.in_background.store(true, Ordering::Release);
        }
    });
    let weak_status = status.downgrade();
    let weak_counts = StatLabels {
        examined: examined.downgrade(),
        imported: imported.downgrade(),
        updated: updated.downgrade(),
        skipped: skipped.downgrade(),
    };
    let weak_progress = progress.downgrade();
    let weak_content = content.downgrade();
    let weak_cancel = cancel.downgrade();
    let weak_explanation = explanation.downgrade();
    let weak_dialog = dialog.downgrade();
    let weak_spinner = spinner.downgrade();
    let weak_outcome = outcome.downgrade();
    let timer = std::rc::Rc::new(std::cell::RefCell::new(None::<glib::SourceId>));
    let mapped = timer.clone();
    let ended = std::rc::Rc::new(std::cell::Cell::new(false));
    // Polls the worker's counters while the dialog is mapped and stops once the
    // scan has finished, so a finished dialog left open costs no wakeups.
    content.connect_map(move |_| {
        if ended.get() || mapped.borrow().is_some() {
            return;
        }
        let control = control.clone();
        let content = weak_content.clone();
        let progress = weak_progress.clone();
        let status = weak_status.clone();
        let counts = weak_counts.clone();
        let cancel = weak_cancel.clone();
        let explanation = weak_explanation.clone();
        let dialog = weak_dialog.clone();
        let spinner = weak_spinner.clone();
        let outcome = weak_outcome.clone();
        let ended = ended.clone();
        let mut last = None;
        let mut tick = move || {
            let (
                Some(status),
                Some(progress),
                Some(counts),
                Some(cancel),
                Some(spinner),
                Some(outcome),
            ) = (
                status.upgrade(),
                progress.upgrade(),
                counts.upgrade(),
                cancel.upgrade(),
                spinner.upgrade(),
                outcome.upgrade(),
            ) else {
                return glib::ControlFlow::Break;
            };
            let values = (
                control.total.load(Ordering::Acquire),
                control.examined.load(Ordering::Acquire),
                control.imported.load(Ordering::Acquire),
                control.updated.load(Ordering::Acquire),
                control.skipped.load(Ordering::Acquire),
                control.cancelled.load(Ordering::Acquire),
                control.finished.load(Ordering::Acquire),
                control.failed.load(Ordering::Acquire),
            );
            if last == Some(values) {
                return glib::ControlFlow::Continue;
            }
            last = Some(values);
            let (total, examined, imported, updated, skipped, cancelled, finished, failed) =
                values;
            progress.set_visible(total > 0 && !finished);
            if total > 0 {
                progress.set_fraction(examined as f64 / total as f64);
                progress.set_text(Some(
                    &i18n("{done} of {total}")
                        .replace("{done}", &examined.to_string())
                        .replace("{total}", &total.to_string()),
                ));
            }
            counts.examined.set_text(&examined.to_string());
            counts.imported.set_text(&imported.to_string());
            counts.updated.set_text(&updated.to_string());
            counts.skipped.set_text(&skipped.to_string());
            let message = if finished && cancelled {
                i18n("Scan cancelled. Earlier confirmed imports were kept.")
            } else if finished && failed {
                i18n("Scan incomplete. Earlier confirmed imports were kept; check storage and retry.")
            } else if finished {
                i18n("Library scan finished.")
            } else if cancelled {
                i18n("Cancellation requested. Finishing the current safe step…")
            } else if total == 0 {
                i18n("Looking for songs…")
            } else {
                i18n("Reading media information…")
            };
            status.set_text(&message);
            cancel.set_label(&if finished {
                i18n("Close")
            } else {
                i18n("Cancel Scan")
            });
            cancel.set_sensitive(finished || !cancelled);
            if ended_clean(&control) {
                if let Some(dialog) = dialog.upgrade() {
                    dialog.close();
                }
                return glib::ControlFlow::Break;
            }
            if finished {
                ended.set(true);
                cancel.add_css_class("suggested-action");
                let (icon, class) = if cancelled {
                    ("process-stop-symbolic", "dim-label")
                } else if failed {
                    ("dialog-warning-symbolic", "warning")
                } else {
                    ("object-select-symbolic", "success")
                };
                outcome.set_icon_name(Some(icon));
                outcome.add_css_class(class);
                outcome.set_visible(true);
                spinner.set_visible(false);
                let problems = control.problems();
                // A finished scan has nothing left to cancel.
                if let Some(explanation) = explanation.upgrade() {
                    explanation.set_text(&kept_text());
                    explanation.set_visible(problems.count > 0);
                }
                if problems.count > 0
                    && let Some(content) = content.upgrade()
                {
                    let list = problems_list(&problems);
                    content.insert_child_after(&list, cancel.prev_sibling().as_ref());
                }
                if let Some(dialog) = dialog.upgrade() {
                    dialog.set_title(&i18n("Library Scan"));
                }
            }
            if finished {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        };
        // A window opened again after the scan ended shows how at once.
        if tick().is_break() {
            return;
        }
        let source = glib::timeout_add_local(std::time::Duration::from_millis(250), tick);
        *mapped.borrow_mut() = Some(source);
    });
    content.connect_unmap(move |_| {
        if let Some(timer) = timer.borrow_mut().take() {
            big_gtk_kit::source::remove(timer);
        }
    });
    dialog.present();
}

/// One count under the status: a large number over its name.
fn stat_card(row: &gtk::Box, name: &str) -> gtk::Label {
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .css_classes(["card", "scan-stat"])
        .build();
    let value = gtk::Label::builder()
        .label("0")
        .css_classes(["scan-stat-value", "numeric"])
        .build();
    let caption = gtk::Label::builder()
        .label(name)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption", "dim-label"])
        .build();
    card.append(&value);
    card.append(&caption);
    row.append(&card);
    value
}

/// The count labels, held weakly by the polling timer.
#[derive(Clone)]
struct StatLabels {
    examined: glib::WeakRef<gtk::Label>,
    imported: glib::WeakRef<gtk::Label>,
    updated: glib::WeakRef<gtk::Label>,
    skipped: glib::WeakRef<gtk::Label>,
}

/// The live labels for one tick.
struct StatValues {
    examined: gtk::Label,
    imported: gtk::Label,
    updated: gtk::Label,
    skipped: gtk::Label,
}

impl StatLabels {
    fn upgrade(&self) -> Option<StatValues> {
        Some(StatValues {
            examined: self.examined.upgrade()?,
            imported: self.imported.upgrade()?,
            updated: self.updated.upgrade()?,
            skipped: self.skipped.upgrade()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{ended_clean, problems_text};
    use crate::audio::library_scan_engine::{LeftOut, ScanControl, ScanProblems};
    use std::sync::atomic::Ordering;

    #[test]
    fn problems_name_the_first_one() {
        let named = vec![
            ("/media/usb/song.mp3".to_owned(), LeftOut::Unreadable),
            ("/media/other".to_owned(), LeftOut::FolderMissing),
        ];
        assert_eq!(problems_text(&ScanProblems::default()), None);
        let one = ScanProblems {
            named: named[..1].to_vec(),
            count: 1,
        };
        assert!(problems_text(&one).unwrap().contains("“song.mp3”"));
        let many = ScanProblems { named, count: 8 };
        let text = problems_text(&many).unwrap();
        assert!(text.contains("song.mp3") && text.contains('7'), "{text}");
    }

    /// Only a finished scan with nothing skipped, failed or cancelled passes
    /// without a dialog.
    #[test]
    fn only_clean_scans_stay_silent() {
        for (finished, cancelled, failed, skipped, clean) in [
            (true, false, false, 0, true),
            (false, false, false, 0, false),
            (true, true, false, 0, false),
            (true, false, true, 0, false),
            (true, false, false, 2, false),
        ] {
            let control = ScanControl::default();
            control.finished.store(finished, Ordering::Release);
            control.cancelled.store(cancelled, Ordering::Release);
            control.failed.store(failed, Ordering::Release);
            control.skipped.store(skipped, Ordering::Release);
            assert_eq!(
                ended_clean(&control),
                clean,
                "finished={finished} cancelled={cancelled} failed={failed} skipped={skipped}"
            );
        }
    }
}
