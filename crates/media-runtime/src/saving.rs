//! Closing a window with changes unsaved: it waits for the saves that run,
//! shows the wait, and asks about those that failed. Also the banner that tells
//! of a failed save.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use big_media_data::i18n::i18n;
use big_media_data::settings::{SavePhase, Settings};

/// How long the players' volume stays put before it is saved.
pub const VOLUME_SAVE_DELAY: Duration = Duration::from_millis(500);

/// Work that ends within this time closes the window without a dialog.
const SHORT_WAIT: Duration = Duration::from_millis(250);

/// What the person decided about the close of one window under way.
#[derive(Default)]
struct Closing {
    /// They asked to quit: the close ends the player even where a plain close
    /// hides its window.
    quitting: Cell<bool>,
    /// A question or a wait for pending work holds the close.
    deciding: Cell<bool>,
    /// They consented to lose the unsaved changes.
    discard: Cell<bool>,
}

impl Closing {
    /// Forget every decision: the close took place, or Keep Open took it back.
    fn reset(&self) {
        self.quitting.set(false);
        self.deciding.set(false);
        self.discard.set(false);
    }
}

thread_local! {
    static CLOSING: RefCell<Vec<(glib::WeakRef<gtk::Window>, Rc<Closing>)>> =
        const { RefCell::new(Vec::new()) };
}

fn closing(window: &gtk::Window) -> Rc<Closing> {
    CLOSING.with_borrow_mut(|windows| {
        windows.retain(|(window, _)| window.upgrade().is_some());
        let known = windows
            .iter()
            .find(|(known, _)| known.upgrade().as_ref() == Some(window));
        if let Some((_, closing)) = known {
            return closing.clone();
        }
        let closing = Rc::<Closing>::default();
        windows.push((window.downgrade(), closing.clone()));
        closing
    })
}

/// Whether the person asked to quit `window` and has not taken it back.
pub fn quitting(window: &gtk::Window) -> bool {
    closing(window).quitting.get()
}

/// End the player of `window`: close what is open over it, which would take the
/// close, then the window, asking what a normal close asks. A dialog or window
/// that refuses to close keeps the player open.
pub fn quit_window(window: &gtk::Window) {
    let closing = closing(window);
    if closing.quitting.get() {
        window.present();
    } else if close_over(window) {
        closing.quitting.set(true);
        window.close();
    }
}

/// Close the windows and dialogs over `window`, each with what is over it. False
/// when one stays open, which is then presented.
fn close_over(window: &gtk::Window) -> bool {
    // Preferences belongs to no application, so `Application::windows` misses it.
    for other in gtk::Window::list_toplevels() {
        let Ok(other) = other.downcast::<gtk::Window>() else {
            continue;
        };
        if !other.is_visible() || other.transient_for().as_ref() != Some(window) {
            continue;
        }
        if !close_over(&other) {
            return false;
        }
        other.close();
        if other.is_visible() {
            other.present();
            return false;
        }
    }
    let dialogs = window
        .downcast_ref::<adw::ApplicationWindow>()
        .map(adw::ApplicationWindow::dialogs)
        .or_else(|| {
            window
                .downcast_ref::<adw::Window>()
                .map(adw::Window::dialogs)
        });
    let dialogs: Vec<_> = dialogs
        .iter()
        .flat_map(|dialogs| dialogs.iter::<adw::Dialog>().flatten())
        .collect();
    let closed = dialogs.iter().rev().all(adw::Dialog::close);
    if !closed {
        window.present();
    }
    closed
}

/// Quit `app` through its player's window, else through the active one, or once
/// its saves end when it has none.
pub fn quit(app: &gtk::Application) {
    let window = crate::app::open_player_window().or_else(|| app.active_window());
    let Some(mut window) = window else {
        let app = app.clone();
        after_writes(move || app.quit());
        return;
    };
    while let Some(parent) = window.transient_for() {
        window = parent;
    }
    quit_window(&window);
}

/// Put a save-problem banner on `page`. It stays hidden while saving works and
/// appears with a retry action only when the store reports a failed or
/// unconfirmed write. A refused settings file shows its own problem instead,
/// which a retry cannot solve.
pub fn attach_save_status_banner(page: &adw::PreferencesPage, settings: &Settings) {
    let banner = big_media_widgets::layout::media_window::plain_banner();
    if let Some(problem) = refused_settings_message(settings) {
        banner.set_title(&problem);
        banner.set_revealed(true);
        page.set_banner(Some(&banner));
        return;
    }
    banner.set_button_label(Some(&i18n("Retry Saving")));
    page.set_banner(Some(&banner));
    let store = settings.clone();
    banner.connect_button_clicked(move |_| {
        let _ = store.request_flush();
    });
    let store = settings.clone();
    let weak_banner = banner.downgrade();
    let mut last = None;
    refresh_while_mapped(page, move || {
        let Some(banner) = weak_banner.upgrade() else {
            return;
        };
        let status = store.save_status();
        if last.as_ref() != Some(&status) {
            let problem = match status.phase {
                SavePhase::Failed => Some(i18n(
                    "Your changes work for now but could not be saved. Check free disk space, then retry.",
                )),
                SavePhase::Saved | SavePhase::Pending | SavePhase::Saving => None,
            };
            if let Some(problem) = &problem {
                banner.set_title(problem);
            }
            banner.set_revealed(problem.is_some());
            last = Some(status);
        }
    });
}

/// What to tell the person when the settings file was refused at start.
#[must_use]
pub fn refused_settings_message(settings: &Settings) -> Option<String> {
    settings.refused_file().map(|file| refused_message(&file))
}

fn refused_message(file: &std::path::Path) -> String {
    i18n(
        "The settings file {path} could not be read, so the player uses the default settings and saves no changes. Correct or remove the file, then open the player again.",
    )
    .replace("{path}", &file.display().to_string())
}

/// Call `refresh` when `widget` maps and after each background save change
/// until it unmaps, so nothing runs while saves are idle.
fn refresh_while_mapped(widget: &impl IsA<gtk::Widget>, refresh: impl FnMut() + 'static) {
    let refresh = Rc::new(RefCell::new(refresh));
    let watch = Rc::new(RefCell::new(None::<big_media_data::background::Watch>));
    let mapped = watch.clone();
    widget.connect_map(move |_| {
        if mapped.borrow().is_some() {
            return;
        }
        let (wake, changes) = async_channel::bounded(1);
        *mapped.borrow_mut() = Some(big_media_data::background::watch(move || {
            let _ = wake.try_send(());
        }));
        (refresh.borrow_mut())();
        let refresh = refresh.clone();
        // Ends when unmap drops the watch, which closes the channel.
        glib::spawn_future_local(async move {
            while changes.recv().await.is_ok() {
                (refresh.borrow_mut())();
            }
        });
    });
    widget.connect_unmap(move |_| {
        watch.borrow_mut().take();
    });
}

/// Closing the window first waits for the pending saves, and asks before it
/// drops changes that could not be saved.
pub fn bind_write_drain(root: &impl IsA<gtk::Widget>) {
    bind_write_drain_with_unsaved(root, || false);
}

/// [`bind_write_drain`], asking too while `extra_unsaved` tells of changes kept
/// outside the settings.
pub fn bind_write_drain_with_unsaved(
    root: &impl IsA<gtk::Widget>,
    extra_unsaved: impl Fn() -> bool + 'static,
) {
    let extra_unsaved = Rc::new(extra_unsaved);
    let bound = Rc::new(Cell::new(false));
    root.connect_map(move |widget| {
        if bound.get() {
            return;
        }
        let Some(window) = widget.root().and_downcast::<gtk::Window>() else {
            return;
        };
        bound.set(true);
        let closing = closing(&window);
        let extra_unsaved = extra_unsaved.clone();
        window.connect_close_request(move |window| {
            if closing.deciding.get() {
                window.present();
                return glib::Propagation::Stop;
            }
            match close_step(&closing.discard, &*extra_unsaved) {
                CloseStep::Close => {
                    closing.reset();
                    return glib::Propagation::Proceed;
                }
                CloseStep::WaitForWork => {
                    closing.deciding.set(true);
                    wait_for_pending_work(window, &closing);
                    return glib::Propagation::Stop;
                }
                CloseStep::AskToDiscard => {}
            }
            closing.deciding.set(true);
            let weak = window.downgrade();
            let closing = closing.clone();
            ask_to_discard(window, move |discard| {
                if !discard {
                    closing.reset();
                    return;
                }
                closing.deciding.set(false);
                closing.discard.set(true);
                if let Some(window) = weak.upgrade() {
                    window.close();
                }
            });
            glib::Propagation::Stop
        });
    });
}

#[derive(Debug, PartialEq)]
enum CloseStep {
    WaitForWork,
    AskToDiscard,
    Close,
}

/// What a close has to do first. `discard` is the person's consent to lose the
/// unsaved changes, spent by the close it allows.
fn close_step(discard: &Cell<bool>, extra_unsaved: &dyn Fn() -> bool) -> CloseStep {
    if big_media_data::background::pending() > 0 {
        CloseStep::WaitForWork
    } else if discard.replace(false) || !(unsaved_changes() || extra_unsaved()) {
        CloseStep::Close
    } else {
        CloseStep::AskToDiscard
    }
}

/// Close `window` once the pending work is done, unless the person keeps it
/// open.
fn wait_for_pending_work(window: &gtk::Window, closing: &Rc<Closing>) {
    let weak = window.downgrade();
    let closing = closing.clone();
    let hold = window.application().map(|app| app.hold());
    glib::spawn_future_local(async move {
        let _hold = hold;
        let kept = closing.clone();
        if !work_done(|| weak.upgrade(), move || kept.reset()).await {
            return;
        }
        closing.deciding.set(false);
        if let Some(window) = weak.upgrade() {
            window.close();
        }
    });
}

/// How the wait of [`work_done`] ended.
#[derive(Clone, Copy)]
enum WaitEnd {
    KeepOpen,
    CancelDownloads,
    WorkDone,
}

/// Wait until no work is pending. A wait longer than [`SHORT_WAIT`] is told
/// over `window`, where there is one; choosing Keep Open there calls `keep_open`
/// and returns false.
async fn work_done(
    window: impl Fn() -> Option<gtk::Window>,
    keep_open: impl Fn() + 'static,
) -> bool {
    let (wake, changes) = async_channel::bounded(1);
    let answered = wake.clone();
    let _watch = big_media_data::background::watch(move || {
        let _ = wake.try_send(());
    });
    let end = Rc::new(Cell::new(None));
    let keep_open = Rc::new(keep_open);
    let settled = async || {
        while end.get().is_none() && big_media_data::background::pending() != 0 {
            let _ = changes.recv().await;
        }
    };
    while glib::future_with_timeout(SHORT_WAIT, settled())
        .await
        .is_err()
    {
        let dialog = window().map(|window| {
            let (end, keep_open, answered) = (end.clone(), keep_open.clone(), answered.clone());
            pending_work_dialog(&window, move |answer| {
                if end.get().is_some() {
                    return;
                }
                end.set(Some(answer));
                if matches!(answer, WaitEnd::KeepOpen) {
                    keep_open();
                }
                let _ = answered.try_send(());
            })
        });
        settled().await;
        match end.replace(Some(WaitEnd::WorkDone)) {
            Some(WaitEnd::KeepOpen) => return false,
            Some(WaitEnd::CancelDownloads) => {
                end.set(None);
                big_media_data::background::cancel_downloads();
            }
            Some(WaitEnd::WorkDone) | None => {
                if let Some(dialog) = dialog {
                    dialog.close();
                }
                return true;
            }
        }
    }
    true
}

/// Say over `window` what is finishing, with a way to cancel the downloads
/// when there are any; `answered` runs when the dialog closes.
fn pending_work_dialog(
    window: &gtk::Window,
    answered: impl Fn(WaitEnd) + 'static,
) -> big_gtk_kit::alert::Alert {
    const CANCEL_DOWNLOADS: &str = "cancel-downloads";
    let downloading = big_media_data::background::downloading();
    let body = if downloading {
        i18n(
            "Episodes are still downloading, and the player waits for them to finish. Canceling deletes the unfinished files.",
        )
    } else {
        i18n(
            "Saves and exports are still finishing. The window will close afterwards. Keeping it open does not cancel those operations.",
        )
    };
    let dialog = big_gtk_kit::alert::Alert::builder(Some(window))
        .heading(i18n("Finishing Pending Work"))
        .body(body)
        .build();
    if downloading {
        dialog.add_response(CANCEL_DOWNLOADS, &i18n("Cancel Downloads"));
    }
    dialog.add_response("keep", &i18n("Keep Open"));
    dialog.set_close_response("keep");
    dialog.connect_response(None, move |_, response| {
        answered(if response == CANCEL_DOWNLOADS {
            WaitEnd::CancelDownloads
        } else {
            WaitEnd::KeepOpen
        });
    });
    window.present();
    dialog.present();
    dialog
}

fn unsaved_changes() -> bool {
    Settings::any_unsaved() || big_media_data::deferred::any_unsaved()
}

/// Ask over `parent`, shown first in case it is hidden in the tray, whether to
/// go on without the unsaved changes; `answered` is told once, true for going on.
fn ask_to_discard(parent: &gtk::Window, answered: impl FnOnce(bool) + 'static) {
    parent.present();
    let body = Settings::refused_unsaved().map_or_else(
        || {
            i18n(
                "Keep the player open to review saving errors and retry. Continuing may discard unsaved session changes; it does not mark them as saved.",
            )
        },
        |file| refused_message(&file),
    );
    big_relm4_components::feedback::confirm::confirm_destructive(
        Some(parent),
        &i18n("Some Changes Are Not Confirmed as Saved"),
        &body,
        &i18n("Continue Without Saved Changes"),
        &i18n("Keep Open"),
        answered,
    );
}

/// Run `work` on a background worker and give its result to `done` on the main
/// thread. The work goes on when the widget that asked for it is gone, so `done`
/// holds widgets weakly. `service` is for work that may wait long, such as the
/// keyring ([`big_media_data::background::submit_service`]).
pub fn write_in_background<T: Send + 'static>(
    service: bool,
    work: impl FnOnce() -> std::io::Result<T> + Send + 'static,
    done: impl FnOnce(std::io::Result<T>) + 'static,
) {
    let (tx, rx) = async_channel::bounded(1);
    let job = move || {
        let _ = tx.try_send(work());
    };
    let queued = if service {
        big_media_data::background::submit_service(job)
    } else {
        big_media_data::background::submit(job)
    };
    match queued {
        Err(error) => done(Err(error)),
        Ok(()) => {
            glib::spawn_future_local(async move {
                let result = rx.recv().await.unwrap_or_else(|_| {
                    Err(std::io::Error::other("worker did not confirm completion"))
                });
                done(result);
            });
        }
    }
}

/// Tells that the state store `snapshot` looks at could not be saved, and lets
/// the person `retry`. Empty while there is nothing to tell.
pub fn document_status(
    snapshot: impl Fn() -> Option<big_media_data::deferred::Status> + 'static,
    retry: impl Fn() + 'static,
) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let label = gtk::Label::builder()
        .label(i18n(
            "Your changes work for now but could not be saved. Check free disk space, then retry.",
        ))
        .wrap(true)
        .xalign(0.0)
        .hexpand(true)
        .visible(false)
        .build();
    let button = gtk::Button::builder()
        .label(i18n("Retry Saving"))
        .valign(gtk::Align::Center)
        .visible(false)
        .build();
    root.append(&label);
    root.append(&button);
    button.connect_clicked(move |_| retry());
    let weak_label = label.downgrade();
    let weak_button = button.downgrade();
    let mut last = None;
    refresh_while_mapped(&root, move || {
        let (Some(label), Some(button)) = (weak_label.upgrade(), weak_button.upgrade()) else {
            return;
        };
        let status = snapshot();
        if status != last {
            use big_media_data::deferred::Phase;
            let has_failed = (status.as_ref()).is_some_and(|status| status.phase == Phase::Failed);
            label.set_visible(has_failed);
            button.set_visible(has_failed);
            last = status;
        }
    });
    root
}

/// Drain normal system actions and ask before leaving unconfirmed local edits.
/// Downloads can take long, so waiting for them is told over the open window,
/// where Keep Open drops the action.
/// Forced termination and hosts bypassing this helper are outside this contract.
pub fn after_writes(action: impl FnOnce() + 'static) {
    after_writes_inner(Box::new(action), true);
}
fn after_writes_inner(action: Box<dyn FnOnce()>, confirm: bool) {
    let hold = gio::Application::default().map(|app| app.hold());
    let active_window = || {
        gio::Application::default()
            .and_downcast::<gtk::Application>()
            .and_then(|app| app.active_window())
    };
    glib::spawn_future_local(async move {
        let _hold = hold;
        let told_over = || {
            big_media_data::background::downloading()
                .then(active_window)
                .flatten()
        };
        if !work_done(told_over, || {}).await {
            return;
        }
        if confirm && unsaved_changes() {
            if let Some(parent) = active_window() {
                ask_to_discard(&parent, move |discard| {
                    if discard {
                        after_writes_inner(action, false);
                    }
                });
            } else {
                log::warn!(
                    "system action cancelled: unconfirmed settings and no confirmation window"
                );
            }
        } else {
            action();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use big_media_data::deferred::Document;
    use std::time::Instant;

    /// A document whose edit no save can write.
    fn unsaved_document() -> Document {
        let document = Document::reviewed("relative".into(), None);
        document.replace(b"edit".to_vec()).unwrap_err();
        document
    }

    fn iterate_until(done: impl Fn() -> bool) {
        iterate_context_until(&glib::MainContext::default(), done);
    }

    /// The step once the pending jobs of other tests are done.
    fn settled_step(discard: &Cell<bool>, extra_unsaved: &dyn Fn() -> bool) -> CloseStep {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let step = close_step(discard, extra_unsaved);
            if step != CloseStep::WaitForWork || Instant::now() > deadline {
                return step;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn close_waits_for_pending_work() {
        let export = big_media_data::background::track_operation();
        let discard = Cell::new(true);
        assert_eq!(close_step(&discard, &|| false), CloseStep::WaitForWork);
        assert!(discard.get(), "a wait that ends goes on to close");
        drop(export);
        assert_eq!(settled_step(&discard, &|| true), CloseStep::Close);
    }

    #[test]
    fn close_asks_about_unsaved_changes() {
        let discard = Cell::new(false);
        assert_eq!(settled_step(&discard, &|| true), CloseStep::AskToDiscard);
        let document = unsaved_document();
        assert_eq!(settled_step(&discard, &|| false), CloseStep::AskToDiscard);
        discard.set(true);
        assert_eq!(settled_step(&discard, &|| false), CloseStep::Close);
        assert_eq!(settled_step(&discard, &|| false), CloseStep::AskToDiscard);
        drop(document);
    }

    /// Run `test` with a main context of its own.
    fn with_context(test: impl FnOnce(&glib::MainContext)) {
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| test(&context))
            .expect("a new context has no owner");
    }

    fn iterate_context_until(context: &glib::MainContext, done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "nothing happened in 10 s");
            if !context.iteration(false) {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }

    #[test]
    fn system_action_waits_for_pending_work() {
        with_context(|context| {
            let export = big_media_data::background::track_operation();
            let ran = Rc::new(Cell::new(false));
            let action = ran.clone();
            after_writes_inner(Box::new(move || action.set(true)), false);
            while context.iteration(false) {}
            assert!(!ran.get(), "ran beside an export");
            drop(export);
            iterate_context_until(context, || ran.get());
        });
    }

    /// Without a window to ask over, unsaved changes refuse the action.
    #[test]
    fn unsaved_changes_refuse_system_action() {
        with_context(|context| {
            let document = unsaved_document();
            let ran = Rc::new(Cell::new(false));
            let action = ran.clone();
            after_writes(move || action.set(true));
            iterate_context_until(context, || Rc::strong_count(&ran) == 1);
            assert!(!ran.get(), "ran with unsaved changes");
            drop(document);
        });
    }

    /// A player window hidden to the tray, bound to the close checks.
    fn hidden_window() -> (adw::Application, adw::ApplicationWindow) {
        adw::init().unwrap();
        let app = adw::Application::builder()
            .application_id("br.com.biglinux.QuitHiddenTest")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(gio::Cancellable::NONE).unwrap();
        let content = gtk::Box::default();
        bind_write_drain(&content);
        let window = adw::ApplicationWindow::builder()
            .application(&app)
            .content(&content)
            .build();
        window.present();
        iterate_until(|| content.is_mapped());
        window.set_visible(false);
        (app, window)
    }

    /// Quit `window` and choose Keep Open in the dialog that appears.
    fn quit_then_keep_open(window: &adw::ApplicationWindow) {
        quit_window(window.upcast_ref());
        iterate_until(|| {
            window
                .visible_dialog()
                .is_some_and(|asked| asked.is_mapped())
        });
        assert!(window.is_visible() && quitting(window.upcast_ref()));
        window.visible_dialog().unwrap().close();
        iterate_until(|| !quitting(window.upcast_ref()));
        assert!(window.is_visible(), "Keep Open leaves the window open");
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn quit_asks_over_hidden_window() {
        let (app, window) = hidden_window();
        let document = unsaved_document();
        quit_then_keep_open(&window);
        drop(document);
        window.close();
        iterate_until(|| app.windows().is_empty());
    }

    fn asked(window: &adw::ApplicationWindow) -> Option<adw::AlertDialog> {
        let dialog = window.visible_dialog().filter(WidgetExt::is_mapped)?;
        dialog.downcast().ok()
    }

    /// Click the button named `label` under `widget`.
    fn press(widget: &gtk::Widget, label: &str) {
        big_gtk_kit::widget_tree::descendants(widget)
            .filter_map(|child| child.downcast::<gtk::Button>().ok())
            .find(|button| button.label().as_deref() == Some(label))
            .expect("a button with this label")
            .emit_clicked();
    }

    /// Continuing without the unsaved changes, then Keep Open while an export
    /// ends, asks again at the next close.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn keep_open_forgets_discard_consent() {
        let (app, window) = hidden_window();
        window.present();
        let document = unsaved_document();
        window.close();
        iterate_until(|| asked(&window).is_some());
        let export = big_media_data::background::track_operation();
        let question = asked(&window).unwrap();
        press(question.upcast_ref(), "Continue Without Saved Changes");
        // The kit asks again with the same dialog, so its words tell them apart.
        iterate_until(|| {
            asked(&window)
                .is_some_and(|dialog| dialog.heading().as_deref() == Some("Finishing Pending Work"))
        });
        asked(&window).unwrap().close();
        iterate_until(|| window.visible_dialog().is_none());
        drop(export);
        window.close();
        iterate_until(|| asked(&window).is_some() || app.windows().is_empty());
        assert!(asked(&window).is_some(), "closed without asking");
        drop(document);
        window.destroy();
    }

    /// A window over the player, as Preferences is, with a dialog open in it.
    fn window_with_dialog(player: &adw::ApplicationWindow) -> (adw::Window, adw::Dialog) {
        let over = big_media_widgets::layout::secondary_window::secondary_window(|builder| {
            builder
                .transient_for(player)
                .modal(true)
                .content(&gtk::Box::default())
        });
        over.present();
        iterate_until(|| over.is_mapped());
        let dialog = big_gtk_kit::dialog::Dialog::builder(Some(&over))
            .child(&gtk::Box::default())
            .build();
        dialog.present();
        let dialog = dialog.dialog().clone();
        iterate_until(|| dialog.is_mapped());
        (over, dialog)
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn quit_closes_dialogs_over_preferences() {
        let (app, window) = hidden_window();
        window.present();
        let (over, dialog) = window_with_dialog(&window);
        dialog.set_can_close(false);
        quit_window(window.upcast_ref());
        assert!(over.is_visible() && window.is_visible());
        assert!(
            !quitting(window.upcast_ref()),
            "a refused quit stays pending"
        );
        dialog.set_can_close(true);
        quit_window(window.upcast_ref());
        iterate_until(|| app.windows().is_empty());
        assert!(!over.is_visible());
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn quit_action_closes_open_dialog() {
        let (app, window) = hidden_window();
        crate::app::install_app_actions(
            &app,
            crate::app::AboutDialogConfig {
                app_name: "Player",
                app_icon: "player",
                comments: "",
                credits: None,
            },
        );
        window.present();
        app.activate_action("about", None);
        iterate_until(|| window.visible_dialog().is_some_and(|open| open.is_mapped()));
        app.activate_action("quit", None);
        iterate_until(|| app.windows().is_empty());
    }

    /// Canceling from the close dialog closes the window once the download
    /// has stopped.
    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn close_cancels_downloads_when_asked() {
        let (app, window) = hidden_window();
        window.present();
        let (stop, stopped) = async_channel::bounded(1);
        let download = big_media_data::background::track_download(move || {
            let _ = stop.try_send(());
        });
        window.close();
        iterate_until(|| asked(&window).is_some());
        press(asked(&window).unwrap().upcast_ref(), "Cancel Downloads");
        iterate_until(|| stopped.try_recv().is_ok());
        assert!(
            !app.windows().is_empty(),
            "closed before the download ended"
        );
        drop(download);
        iterate_until(|| app.windows().is_empty());
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn hidden_quit_shows_pending_work() {
        let (app, window) = hidden_window();
        let export = big_media_data::background::track_operation();
        quit_then_keep_open(&window);
        quit_window(window.upcast_ref());
        drop(export);
        iterate_until(|| app.windows().is_empty());
    }
}
