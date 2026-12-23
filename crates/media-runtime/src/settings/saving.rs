//! Save status and normal-close draining. The data store owns generations and
//! persistence; this module only presents acknowledged state on the GTK thread.
use super::{SavePhase, Settings};
use crate::i18n::i18n;
use adw::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// Work that ends within this time closes the window without a dialog.
const SHORT_WAIT: Duration = Duration::from_millis(250);

thread_local! {
    /// The person asked to quit: the close that follows ends the player even
    /// where a plain close hides its window. Keep Open takes the quit back.
    static QUITTING: Cell<bool> = const { Cell::new(false) };
}

/// Whether the person asked to quit and has not taken it back.
pub fn quitting() -> bool {
    QUITTING.get()
}

/// Record that the person asked to quit, or took it back.
pub fn set_quitting(quitting: bool) {
    QUITTING.set(quitting);
}

/// End the player of `window`: close its dialogs and the windows over it, which
/// would take the close, then the window, asking what a normal close asks. A
/// dialog that refuses to close keeps the player open.
pub fn quit_window(window: &gtk::Window) {
    if quitting() {
        window.present();
        return;
    }
    // Preferences belongs to no application, so `Application::windows` misses it.
    for other in gtk::Window::list_toplevels() {
        if let Ok(other) = other.downcast::<gtk::Window>()
            && other.transient_for().as_ref() == Some(window)
        {
            other.close();
        }
    }
    if let Some(window) = window.downcast_ref::<adw::ApplicationWindow>() {
        let dialogs: Vec<_> = window.dialogs().iter::<adw::Dialog>().flatten().collect();
        if !dialogs.iter().rev().all(adw::Dialog::close) {
            window.present();
            return;
        }
    }
    set_quitting(true);
    window.close();
}

/// Quit `app` through its player's window, when it has one.
pub fn quit(app: &gtk::Application) {
    let Some(mut window) = app.active_window() else {
        app.quit();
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
    let file = settings.refused_file()?;
    Some(
        i18n(
            "The settings file {path} could not be read, so the player uses the default settings and saves no changes. Correct or remove the file, then open the player again.",
        )
        .replace("{path}", &file.display().to_string()),
    )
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

/// Bind normal close to pending writes and explicit consent for unsaved edits.
/// In a shared host, the status covers live documents across mounted players.
/// A failed save is not silently converted into closing a now-hidden window.
pub fn bind_write_drain(root: &impl IsA<gtk::Widget>) {
    bind_write_drain_with_unsaved(root, || false);
}

/// Include an independently acknowledged store in normal-close protection.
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
        let deciding = Rc::new(Cell::new(false));
        let discard = Rc::new(Cell::new(false));
        let extra_unsaved = extra_unsaved.clone();
        window.connect_close_request(move |window| {
            if deciding.get() {
                window.present();
                return glib::Propagation::Stop;
            }
            if big_media_data::background::pending() > 0 {
                deciding.set(true);
                wait_for_pending_work(window, &deciding);
                return glib::Propagation::Stop;
            }
            if discard.replace(false) || !(unsaved_changes() || extra_unsaved()) {
                set_quitting(false);
                return glib::Propagation::Proceed;
            }
            deciding.set(true);
            let weak = window.downgrade();
            let waiting = deciding.clone();
            let approved = discard.clone();
            ask_to_discard(window, move |discard| {
                waiting.set(false);
                if discard {
                    approved.set(true);
                    if let Some(window) = weak.upgrade() {
                        window.close();
                    }
                } else {
                    set_quitting(false);
                }
            });
            glib::Propagation::Stop
        });
    });
}

/// Close `window` once the pending saves are done. A wait longer than
/// [`SHORT_WAIT`] is told to the person, who may keep the window open.
fn wait_for_pending_work(window: &gtk::Window, deciding: &Rc<Cell<bool>>) {
    let (wake, changes) = async_channel::bounded(1);
    let answer = wake.clone();
    let kept = Rc::new(Cell::new(false));
    let watch = big_media_data::background::watch(move || {
        let _ = wake.try_send(());
    });
    let weak = window.downgrade();
    let deciding = deciding.clone();
    let hold = window.application().map(|app| app.hold());
    glib::spawn_future_local(async move {
        let _watch = watch;
        let _hold = hold;
        let done = async {
            while !kept.get() && big_media_data::background::pending() != 0 {
                let _ = changes.recv().await;
            }
        };
        let mut done = std::pin::pin!(done);
        let mut dialog = None;
        if glib::future_with_timeout(SHORT_WAIT, done.as_mut())
            .await
            .is_err()
        {
            dialog = weak.upgrade().map(|window| {
                let (kept, deciding) = (kept.clone(), deciding.clone());
                pending_work_dialog(&window, move || {
                    if !kept.replace(true) {
                        deciding.set(false);
                        set_quitting(false);
                        let _ = answer.try_send(());
                    }
                })
            });
            done.await;
        }
        if !kept.replace(true) {
            deciding.set(false);
            if let Some(dialog) = dialog {
                dialog.close();
            }
            if let Some(window) = weak.upgrade() {
                window.close();
            }
        }
    });
}

/// Say over `window` that saves are finishing; `closed` runs when the dialog
/// closes, which Keep Open does.
fn pending_work_dialog(
    window: &gtk::Window,
    closed: impl Fn() + 'static,
) -> big_gtk_kit::alert::Alert {
    let body = i18n(
        "Saves and exports are still finishing. The window will close afterwards. Keeping it open does not cancel those operations.",
    );
    let dialog = big_gtk_kit::alert::Alert::builder(Some(window))
        .heading(i18n("Finishing Pending Work"))
        .body(body)
        .build();
    dialog.add_response("keep", &i18n("Keep Open"));
    dialog.set_close_response("keep");
    dialog.connect_response(None, move |_, _| closed());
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
    big_relm4_components::feedback::confirm::confirm_destructive(
        Some(parent),
        &i18n("Some Changes Are Not Confirmed as Saved"),
        &i18n(
            "Keep the player open to review saving errors and retry. Continuing may discard unsaved session changes; it does not mark them as saved.",
        ),
        &i18n("Continue Without Saved Changes"),
        &i18n("Keep Open"),
        answered,
    );
}

/// Run an owned, acknowledged operation off GTK. The operation outlives a
/// disappearing widget; use weak widgets in `done`. No exception path strands
/// a dialog in Saving. Keyring prompts use the separate service lane.
pub fn acknowledged_task<T: Send + 'static>(
    service: bool,
    work: impl FnOnce() -> std::io::Result<T> + Send + 'static,
    done: impl FnOnce(std::io::Result<T>) + 'static,
) {
    let (tx, rx) = async_channel::bounded(1);
    let job = move || {
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or_else(|_| {
                Err(std::io::Error::other(
                    "operation interrupted; recovery may be required",
                ))
            });
        let _ = tx.try_send(result);
    };
    let admitted = if service {
        big_media_data::background::submit_service(job)
    } else {
        big_media_data::background::submit(job)
    };
    match admitted {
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

/// Small persistence indicator for independent state stores (IPTV/favorites).
/// Refreshes only while mapped, uses weak widgets, and never displays document data.
pub fn document_status(
    snapshot: impl Fn() -> Option<big_media_data::deferred::Status> + 'static,
    retry: impl Fn() + 'static,
) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let label = gtk::Label::new(None);
    label.set_wrap(true);
    label.set_xalign(0.0);
    label.set_hexpand(true);
    let button = gtk::Button::with_label(&i18n("Retry Saving"));
    button.set_valign(gtk::Align::Center);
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
            let phase = status.as_ref().map(|s| s.phase);
            label.set_label(&i18n(match phase {
                None | Some(Phase::Saved) => "Changes are saved.",
                Some(Phase::Pending | Phase::Saving) => "Saving your changes…",
                Some(Phase::Failed) => {
                    "Your changes work for now but could not be saved. Check free disk space, then retry."
                }
            }));
            button.set_sensitive(matches!(phase, Some(Phase::Failed)));
            last = status;
        }
    });
    root
}

/// Drain normal system actions and ask before leaving unconfirmed local edits.
/// Forced termination and hosts bypassing this helper are outside this contract.
pub fn after_writes(action: impl FnOnce() + 'static) {
    after_writes_inner(Box::new(action), true);
}
fn after_writes_inner(action: Box<dyn FnOnce()>, confirm: bool) {
    let hold = gio::Application::default().map(|app| app.hold());
    let (wake, changes) = async_channel::bounded(1);
    let watch = big_media_data::background::watch(move || {
        let _ = wake.try_send(());
    });
    glib::spawn_future_local(async move {
        let _hold = hold;
        while big_media_data::background::pending() != 0 {
            let _ = changes.recv().await;
        }
        drop(watch);
        if confirm && unsaved_changes() {
            let parent = gio::Application::default()
                .and_downcast::<gtk::Application>()
                .and_then(|app| app.active_window());
            if let Some(parent) = parent {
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
        let context = glib::MainContext::default();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "nothing happened in 10 s");
            if !context.iteration(false) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// A player window hidden to the tray, bound to the close checks.
    fn hidden_window() -> (adw::Application, adw::ApplicationWindow) {
        adw::init().unwrap();
        let app = adw::Application::builder()
            .application_id("br.com.biglinux.QuitHiddenTest")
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
        assert!(window.is_visible() && quitting());
        window.visible_dialog().unwrap().close();
        iterate_until(|| !quitting());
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

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn quit_shows_pending_work_over_hidden_window() {
        let (app, window) = hidden_window();
        let export = big_media_data::background::track_operation();
        quit_then_keep_open(&window);
        quit_window(window.upcast_ref());
        drop(export);
        iterate_until(|| app.windows().is_empty());
    }
}
