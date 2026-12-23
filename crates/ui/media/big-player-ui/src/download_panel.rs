//! Relm4 download-queue panel: a slide-up revealer with a per-download
//! progress row, driven by a 500 ms tick.
//!
//! Self-contained Component: it owns the task list, the threads the downloads
//! run on (shared `transfer` worker), and the tick timer. The shell only sends
//! `DownloadQueueInput::Enqueue` (after picking a destination); everything
//! else (progress, cancel, clear, hide) is internal. Manual `impl Component`
//! idiom.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use adw::prelude::*;
use big_gtk_kit::tooltip;
use big_media_components::bytes;
use relm4::{Component, ComponentParts, ComponentSender};

use crate::download::transfer::{ExistingDestination, download_file};
use crate::download::{DownloadProgress, DownloadStatus, DownloadTask};
use big_media_data::i18n::i18n;

/// Downloads that run at once; the rest wait their turn.
const MAX_RUNNING: u32 = 3;

/// Messages accepted by [`DownloadQueuePanel`].
#[derive(Debug)]
pub enum DownloadQueueInput {
    /// Start downloading `url` (display name `title`) to `dest`, replacing a
    /// file there: the person confirmed it in a save dialog.
    Enqueue {
        /// Source URL.
        url: String,
        /// Display title for the row.
        title: String,
        /// Destination file path.
        dest: PathBuf,
    },
    /// Like `Enqueue`, but the download fails instead of replacing a file at `dest`.
    EnqueueNoReplace {
        /// Source URL.
        url: String,
        /// Display title for the row.
        title: String,
        /// Destination file path.
        dest: PathBuf,
    },
    /// Internal 500 ms tick: refresh progress rows.
    Tick,
    /// Remove finished/cancelled/failed rows; hide if none remain.
    ClearFinished,
    /// Hide the panel.
    Hide,
}

/// Relm4 download-queue panel component.
pub struct DownloadQueuePanel {
    revealer: gtk::Revealer,
    list_box: gtk::Box,
    tasks: Vec<Rc<DownloadTask>>,
    timer: Option<gtk::glib::SourceId>,
    /// Apart from GIO's pool, which runs the library queries and covers.
    workers: gtk::glib::ThreadPool,
}

/// A pool that runs [`MAX_RUNNING`] downloads and keeps no idle thread.
fn download_workers() -> gtk::glib::ThreadPool {
    gtk::glib::ThreadPool::shared(Some(MAX_RUNNING))
        .expect("only an exclusive pool starts threads, which can fail, when made")
}

impl Drop for DownloadQueuePanel {
    fn drop(&mut self) {
        for task in &self.tasks {
            if task.status.get() == DownloadStatus::Downloading {
                task.progress.cancelled.store(true, Ordering::Relaxed);
            }
        }
        if let Some(timer) = self.timer.take() {
            big_gtk_kit::source::remove(timer);
        }
    }
}

impl Component for DownloadQueuePanel {
    type Init = ();
    type Input = DownloadQueueInput;
    type Output = ();
    type CommandOutput = ();
    type Root = gtk::Revealer;
    type Widgets = ();

    fn init_root() -> Self::Root {
        gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideUp)
            .transition_duration(200)
            .reveal_child(false)
            .build()
    }

    fn init(
        _init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        header.set_margin_start(12);
        header.set_margin_end(8);
        header.set_margin_top(6);
        header.set_margin_bottom(2);

        let header_icon = gtk::Image::from_icon_name("folder-download-symbolic");
        header_icon.add_css_class("dim-label");
        header.append(&header_icon);

        let header_label = gtk::Label::builder()
            .label(i18n("Downloads"))
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["heading"])
            .build();
        header.append(&header_label);

        let clear_button = tooltip::icon_button(
            "edit-clear-all-symbolic",
            &i18n("Clear completed downloads"),
            &[],
        );
        clear_button.set_has_frame(false);
        let s = sender.clone();
        clear_button.connect_clicked(move |_| {
            let _ = s.input_sender().send(DownloadQueueInput::ClearFinished);
        });
        header.append(&clear_button);

        let close_button = tooltip::icon_button(
            "window-close-symbolic",
            &i18n("Hide downloads panel"),
            &["circular"],
        );
        close_button.set_has_frame(false);
        close_button.connect_clicked(move |_| {
            let _ = sender.input_sender().send(DownloadQueueInput::Hide);
        });
        header.append(&close_button);

        panel.append(&header);
        panel.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let list_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
        list_box.set_margin_top(4);
        list_box.set_margin_bottom(4);
        list_box.set_margin_start(12);
        list_box.set_margin_end(12);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .min_content_height(140)
            .max_content_height(280)
            .child(&list_box)
            .build();
        panel.append(&scroll);

        root.set_child(Some(&panel));

        ComponentParts {
            model: Self {
                revealer: root,
                list_box,
                tasks: Vec::new(),
                timer: None,
                workers: download_workers(),
            },
            widgets: (),
        }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            DownloadQueueInput::Enqueue { url, title, dest } => {
                self.enqueue(&url, &title, &dest, ExistingDestination::Replace, &sender);
            }
            DownloadQueueInput::EnqueueNoReplace { url, title, dest } => {
                self.enqueue(&url, &title, &dest, ExistingDestination::Keep, &sender);
            }
            DownloadQueueInput::Tick => {
                if self.tick_downloads()
                    && let Some(id) = self.timer.take()
                {
                    big_gtk_kit::source::remove(id);
                }
            }
            DownloadQueueInput::ClearFinished => self.clear_finished(),
            DownloadQueueInput::Hide => self.revealer.set_reveal_child(false),
        }
    }
}

impl DownloadTask {
    fn show_cancelled(&self) {
        self.status.set(DownloadStatus::Cancelled);
        self.status_label.set_label(&i18n("Cancelled"));
        self.progress_bar.set_fraction(0.0);
        self.cancel_button.set_visible(false);
    }
}

/// The row of one download, its cancel button wired to `progress`.
fn download_task(title: &str, progress: &Arc<DownloadProgress>) -> DownloadTask {
    let row_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
    row_box.set_margin_top(4);
    row_box.set_margin_bottom(4);
    row_box.add_css_class("download-panel-row");

    let header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let title_label = gtk::Label::builder()
        .label(title)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(40)
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["caption-heading"])
        .build();
    let cancel_button = tooltip::icon_button(
        "process-stop-symbolic",
        &i18n("Cancel download"),
        &["circular"],
    );
    header.append(&title_label);
    header.append(&cancel_button);

    let progress_bar = gtk::ProgressBar::new();
    progress_bar.set_show_text(false);

    let status_label = gtk::Label::builder()
        .label(i18n("Waiting…"))
        .xalign(0.0)
        .css_classes(["caption", "dim-label"])
        .build();

    row_box.append(&header);
    row_box.append(&progress_bar);
    row_box.append(&status_label);

    let prog_ref = Arc::clone(progress);
    cancel_button.connect_clicked(move |button| {
        if !prog_ref.finished.load(Ordering::Relaxed) {
            prog_ref.cancelled.store(true, Ordering::Relaxed);
            button.set_sensitive(false);
        }
    });

    DownloadTask {
        title: title.to_string(),
        progress: Arc::clone(progress),
        status: Cell::new(DownloadStatus::Downloading),
        row_box,
        progress_bar,
        status_label,
        cancel_button,
    }
}

impl DownloadQueuePanel {
    /// Build a progress row, register the task, reveal the panel, and hand the
    /// streamed HTTP download to the workers. Closing the player waits for it.
    fn enqueue(
        &mut self,
        url: &str,
        title: &str,
        dest: &Path,
        existing: ExistingDestination,
        sender: &ComponentSender<Self>,
    ) {
        let progress = Arc::new(DownloadProgress::default());
        let task = Rc::new(download_task(title, &progress));
        self.list_box.append(&task.row_box);
        self.tasks.push(Rc::clone(&task));
        self.revealer.set_reveal_child(true);
        self.ensure_timer(sender);

        let url = url.to_string();
        let dest = dest.to_path_buf();
        let cancelled = Arc::clone(&progress);
        let pending = big_media_data::background::track_download(move || {
            cancelled.cancelled.store(true, Ordering::Relaxed);
        });
        let unstarted = Arc::clone(&progress);
        let queued = self.workers.push(move || {
            let _pending = pending;
            if !progress.cancelled.load(Ordering::Relaxed) {
                progress.started.store(true, Ordering::Relaxed);
                progress.finish(download_file(&url, &dest, existing, &progress));
            }
        });
        if let Err(error) = queued {
            unstarted.finish(Err(error.to_string()));
        }
    }

    /// Start the 500 ms progress tick if it is not already running.
    fn ensure_timer(&mut self, sender: &ComponentSender<Self>) {
        if self.timer.is_some() {
            return;
        }
        let s = sender.clone();
        let id = gtk::glib::timeout_add_local(std::time::Duration::from_millis(500), move || {
            let _ = s.input_sender().send(DownloadQueueInput::Tick);
            gtk::glib::ControlFlow::Continue
        });
        self.timer = Some(id);
    }

    /// Refresh every in-flight row; return `true` once none are downloading.
    fn tick_downloads(&self) -> bool {
        let mut all_done = true;
        for task in &self.tasks {
            if task.status.get() != DownloadStatus::Downloading {
                continue;
            }
            let prog = &task.progress;

            let cancelled = prog.cancelled.load(Ordering::Relaxed);
            if cancelled && !prog.started.load(Ordering::Relaxed) {
                task.show_cancelled();
                continue;
            }
            if prog.finished.load(Ordering::Acquire) {
                let err = prog
                    .error_msg
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take();
                match err {
                    Some(_) if cancelled => task.show_cancelled(),
                    Some(e) => {
                        task.status.set(DownloadStatus::Failed);
                        task.status_label.set_label(&format!("⚠ {e}"));
                        task.cancel_button.set_visible(false);
                        log::warn!("Download failed for {}: {e}", task.title);
                    }
                    // A cancel that came after the file was published is too late.
                    None => {
                        task.status.set(DownloadStatus::Complete);
                        task.status_label
                            .set_label(&format!("✓ {}", i18n("Complete")));
                        task.progress_bar.set_fraction(1.0);
                        task.progress_bar.add_css_class("accent");
                        task.cancel_button.set_visible(false);
                    }
                }
                continue;
            }

            all_done = false;
            if !prog.started.load(Ordering::Relaxed) {
                continue;
            }

            let downloaded = prog.bytes_downloaded.load(Ordering::Relaxed);
            let total = prog.total_bytes.load(Ordering::Relaxed);
            if total > 0 {
                let frac = downloaded as f64 / total as f64;
                task.progress_bar.set_fraction(frac.min(1.0));
                task.status_label.set_label(&format!(
                    "{} / {}  ({}%)",
                    bytes::binary_transfer(downloaded),
                    bytes::binary_transfer(total),
                    (frac * 100.0) as u32,
                ));
            } else {
                task.progress_bar.pulse();
                task.status_label.set_label(&if downloaded > 0 {
                    format!("{}…", bytes::binary_transfer(downloaded))
                } else {
                    i18n("Starting…")
                });
            }
        }
        all_done
    }

    /// Drop every finished/cancelled/failed row; hide the panel when empty.
    fn clear_finished(&mut self) {
        let list = &self.list_box;
        self.tasks.retain(|t| {
            if t.status.get() == DownloadStatus::Downloading {
                true
            } else {
                list.remove(&t.row_box);
                false
            }
        });
        if self.tasks.is_empty() {
            self.revealer.set_reveal_child(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use relm4::ComponentController;
    use std::io::{Read as _, Write as _};
    use std::time::{Duration, Instant};

    /// The panel waits its turn with more downloads than run at once, and a
    /// close waits for all of them.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn downloads_wait_their_turn() {
        gtk::init().unwrap();
        let folder = std::env::temp_dir().join(format!("download-turns-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let panel = DownloadQueuePanel::builder().launch(()).detach();
        let total = MAX_RUNNING as usize + 2;
        for index in 0..total {
            panel.emit(DownloadQueueInput::EnqueueNoReplace {
                url: format!("http://{address}/{index}.mp3"),
                title: index.to_string(),
                dest: folder.join(format!("{index}.mp3")),
            });
        }
        let context = gtk::glib::MainContext::default();
        let iterate_until = |what: &str, done: &mut dyn FnMut() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !done() {
                assert!(Instant::now() < deadline, "{what}");
                if !context.iteration(false) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        };
        let labels = |text: &str| {
            big_gtk_kit::widget_tree::descendants(panel.widget().upcast_ref::<gtk::Widget>())
                .filter_map(|child| child.downcast::<gtk::Label>().ok())
                .filter(|label| label.label() == text)
                .count()
        };
        listener.set_nonblocking(true).unwrap();
        let mut open = Vec::new();
        iterate_until("the first downloads connect", &mut || {
            open.extend(listener.accept().map(|(stream, _)| stream));
            open.len() == MAX_RUNNING as usize
        });
        iterate_until("the others wait", &mut || {
            labels("Waiting…") == 2 && labels("Starting…") == MAX_RUNNING as usize
        });
        assert!(listener.accept().is_err(), "more downloads than allowed");
        assert_eq!(big_media_data::background::pending(), total);

        let mut served = 0;
        iterate_until("every download completes", &mut || {
            open.extend(listener.accept().map(|(stream, _)| stream));
            for mut stream in open.drain(..) {
                stream.set_nonblocking(false).unwrap();
                assert!(stream.read(&mut [0; 2048]).unwrap() > 0);
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc",
                    )
                    .unwrap();
                served += 1;
            }
            labels("✓ Complete") == total
        });
        assert_eq!(served, total);
        assert_eq!(big_media_data::background::pending(), 0);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn dropping_download_panel_removes_progress_source() {
        gtk::init().unwrap();
        let context = gtk::glib::MainContext::default();
        for _ in 0..25 {
            let timer = gtk::glib::timeout_add_local(std::time::Duration::from_secs(60), || {
                gtk::glib::ControlFlow::Continue
            });
            let source = context.find_source_by_id(&timer).unwrap();
            let progress = Arc::new(DownloadProgress::default());
            let panel = DownloadQueuePanel {
                revealer: gtk::Revealer::new(),
                list_box: gtk::Box::new(gtk::Orientation::Vertical, 0),
                tasks: vec![Rc::new(DownloadTask {
                    title: String::new(),
                    progress: progress.clone(),
                    status: Cell::new(DownloadStatus::Downloading),
                    row_box: gtk::Box::new(gtk::Orientation::Vertical, 0),
                    progress_bar: gtk::ProgressBar::new(),
                    status_label: gtk::Label::new(None),
                    cancel_button: gtk::Button::new(),
                })],
                timer: Some(timer),
                workers: download_workers(),
            };
            drop(panel);
            assert!(
                progress.cancelled.load(Ordering::Relaxed),
                "worker was not cancelled"
            );
            assert!(
                source.is_destroyed(),
                "download progress source outlived its panel"
            );
        }
    }
}
