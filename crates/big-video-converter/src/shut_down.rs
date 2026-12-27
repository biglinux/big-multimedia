//! The computer shuts down once a conversion is over, if nobody stops it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use big_media_app::desktop::BigSystemPowerAction;
use big_media_data::i18n::i18n;
use big_media_runtime::power::{COUNTDOWN_SECS, countdown_text};
use big_relm4_components::feedback::confirm::confirm_destructive;
use gtk::glib;

/// Count down over `window`, under what the conversion came to. `answered` is
/// told whether to shut down, once the time is over too.
pub fn count_down(
    window: &adw::ApplicationWindow,
    heading: &str,
    answered: impl FnOnce(bool) + 'static,
) {
    let told = |seconds| countdown_text(BigSystemPowerAction::PowerOff, seconds);
    let clock = Rc::new(RefCell::new(None::<glib::SourceId>));
    let answered = Cell::new(Some(answered));
    let answer = Rc::new(move |is_wanted| {
        if let Some(answered) = answered.take() {
            answered(is_wanted);
        }
    });
    let alert = confirm_destructive(
        Some(window),
        heading,
        &told(COUNTDOWN_SECS),
        &i18n("Shut Down Now"),
        &i18n("Cancel"),
        {
            let (clock, answer) = (Rc::clone(&clock), Rc::clone(&answer));
            move |is_wanted| {
                if let Some(clock) = clock.take() {
                    big_gtk_kit::source::remove(clock);
                }
                answer(is_wanted);
            }
        },
    );
    let left = Cell::new(COUNTDOWN_SECS);
    let alert = alert.downgrade();
    let source = glib::timeout_add_seconds_local(1, move || {
        let Some(alert) = alert.upgrade() else {
            return glib::ControlFlow::Break;
        };
        left.set(left.get().saturating_sub(1));
        if left.get() == 0 {
            answer(true);
            alert.force_close();
            return glib::ControlFlow::Break;
        }
        alert.set_body(&told(left.get()));
        glib::ControlFlow::Continue
    });
    clock.replace(Some(source));
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn a_person_stops_the_countdown() {
        gtk::init().expect("GTK");
        adw::init().expect("libadwaita");
        let window = adw::ApplicationWindow::builder().build();
        window.present();
        let answers = Rc::new(RefCell::new(Vec::new()));
        let heard = Rc::clone(&answers);
        count_down(&window, "Done", move |is_wanted| {
            heard.borrow_mut().push(is_wanted);
        });
        let dialog = window.visible_dialog().and_downcast::<adw::AlertDialog>();
        let dialog = dialog.expect("the question");
        let wait = |what: &str, is_done: &dyn Fn() -> bool| {
            let started = Instant::now();
            while !is_done() {
                assert!(started.elapsed() < Duration::from_secs(10), "{what}");
                glib::MainContext::default().iteration(false);
            }
        };
        let first = dialog.body();
        wait("a second", &|| dialog.body() != first);
        assert_eq!(dialog.body(), "The computer will shut down in 29 seconds");
        dialog.close();
        wait("the answer", &|| !answers.borrow().is_empty());
        assert_eq!(*answers.borrow(), [false]);
    }
}
