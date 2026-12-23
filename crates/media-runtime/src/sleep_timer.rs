//! Sleep timer: labels, settings persistence, and the countdown both players run.

use big_media_app::desktop::BigSystemPowerAction;
use big_media_components::player_chrome::spawn_blocking_result;
use big_media_widgets::display::sleep_timer::{
    BIG_SLEEP_ACTION_POWEROFF, BIG_SLEEP_ACTION_QUIT, BIG_SLEEP_ACTION_SUSPEND,
    BigSleepTimerAction, BigSleepTimerSetupLabels, standard_sleep_timer_actions,
};
use big_media_widgets::layout::media_window::MediaNotice;
use gtk::prelude::*;
use std::rc::Rc;
use std::time::Duration;

use crate::i18n::{i18n, ni18n};
use crate::player::mpv_backend::MpvBackend;
use crate::settings::{Settings, keys};

/// The sound fades out over the last seconds of the countdown.
const FADE_SECS: u32 = 10;
/// Delay before closing, so the notice can be read.
const CLOSE_GRACE: Duration = Duration::from_secs(2);
/// Time to cancel before the computer suspends or shuts down.
const POWER_COUNTDOWN_SECS: u32 = 30;

pub fn sleep_timer_actions() -> Vec<BigSleepTimerAction> {
    standard_sleep_timer_actions(
        i18n("Stop playback"),
        i18n("Close the player"),
        i18n("Suspend computer"),
        i18n("Shut down computer"),
    )
}

pub fn sleep_timer_setup_labels() -> BigSleepTimerSetupLabels {
    BigSleepTimerSetupLabels {
        duration_group: i18n("Duration"),
        minutes_title: i18n("Minutes"),
        action_group: i18n("Action"),
        action_title: i18n("When timer ends"),
        start_button: i18n("Start Timer"),
    }
}

pub fn load_sleep_timer_preferences(settings: Option<&Settings>) -> (i32, String) {
    let saved_minutes = settings.map_or(30, |settings| {
        let value = settings.get_int(keys::SLEEP_TIMER_MINUTES);
        if value > 0 { value } else { 30 }
    });
    let saved_action = settings.map_or_else(
        || "pause".to_string(),
        |settings| settings.get_string(keys::SLEEP_TIMER_ACTION),
    );

    (saved_minutes, saved_action)
}

pub fn save_sleep_timer_preferences(settings: Option<&Settings>, minutes: u32, action: &str) {
    if let Some(settings) = settings {
        let _ = settings.put_int(keys::SLEEP_TIMER_MINUTES, minutes as i32);
        let _ = settings.put_string(keys::SLEEP_TIMER_ACTION, action);
    }
}

/// A sleep-timer countdown driven by a one-second source the timer owns.
///
/// The sound fades out over the last seconds and is back when the timer is
/// cancelled or expires. The volume the person sees and that is saved never
/// moves.
#[derive(Default)]
pub struct SleepTimer {
    source: Option<glib::SourceId>,
    remaining_secs: u32,
    action: String,
    /// Gain in decibels when the fade-out began; `None` until then.
    pre_fade_gain: Option<f64>,
    /// The last countdown, once playback paused for a power action.
    power: Option<PowerCountdown>,
}

#[derive(Debug, PartialEq)]
enum Step {
    Countdown,
    Fade(f64),
    Expire {
        action: String,
        restore_gain: Option<f64>,
    },
}

impl SleepTimer {
    pub fn is_armed(&self) -> bool {
        self.source.is_some()
    }

    pub fn remaining_secs(&self) -> u32 {
        self.remaining_secs
    }

    /// The countdown source, for checks that it does not outlive its player.
    pub fn source(&self) -> Option<&glib::SourceId> {
        self.source.as_ref()
    }

    /// Arm the timer for `minutes`, replacing any armed one; `on_tick` runs every
    /// second and must lead to [`SleepTimer::tick`].
    pub fn start(
        &mut self,
        minutes: u32,
        action: String,
        mpv: Option<&MpvBackend>,
        on_tick: impl Fn() + 'static,
    ) {
        self.cancel(mpv);
        self.arm(minutes, action);
        self.source = Some(glib::timeout_add_seconds_local(1, move || {
            on_tick();
            glib::ControlFlow::Continue
        }));
    }

    /// Disarm the timer, putting back the sound if the fade-out had begun.
    /// Playback paused for a power action stays paused.
    pub fn cancel(&mut self, mpv: Option<&MpvBackend>) {
        self.remove_source();
        if let Some(power) = self.power.take() {
            power.notice.withdraw(&power.message);
        }
        if let Some(gain) = self.disarm()
            && let Some(mpv) = mpv
        {
            mpv.set_volume_gain(gain);
        }
    }

    /// Count one second down. On expiry pause playback and run the chosen action,
    /// said in `notice`; suspending and shutting down count down there first,
    /// with a button that runs `on_cancel`, which must lead to
    /// [`SleepTimer::cancel`]. True when the timer expired or ended.
    pub fn tick(
        &mut self,
        mpv: Option<&MpvBackend>,
        notice: &MediaNotice,
        on_cancel: impl FnOnce() + 'static,
    ) -> bool {
        if !self.is_armed() {
            return false;
        }
        if let Some(mut power) = self.power.take() {
            self.remaining_secs = self.remaining_secs.saturating_sub(1);
            if self.remaining_secs == 0 {
                self.remove_source();
                power.finish();
                return true;
            }
            power.show(self.remaining_secs, on_cancel);
            self.power = Some(power);
            return false;
        }
        match self.advance(|| mpv.map(MpvBackend::volume_gain)) {
            Step::Countdown => false,
            Step::Fade(gain) => {
                if let Some(mpv) = mpv {
                    mpv.set_volume_gain(gain);
                }
                false
            }
            Step::Expire {
                action,
                restore_gain,
            } => {
                if let Some(mpv) = mpv {
                    mpv.pause();
                    if let Some(gain) = restore_gain {
                        mpv.set_volume_gain(gain);
                    }
                }
                if let Some(power) = power_action(&action) {
                    let mut power = PowerCountdown::new(power, notice);
                    self.remaining_secs = POWER_COUNTDOWN_SECS;
                    power.show(self.remaining_secs, on_cancel);
                    self.power = Some(power);
                } else {
                    self.remove_source();
                    notice.show(&close_or_stay_paused(&action));
                }
                true
            }
        }
    }

    fn arm(&mut self, minutes: u32, action: String) {
        self.remaining_secs = minutes.saturating_mul(60);
        self.action = action;
        self.pre_fade_gain = None;
    }

    fn disarm(&mut self) -> Option<f64> {
        self.remaining_secs = 0;
        self.pre_fade_gain.take()
    }

    fn remove_source(&mut self) {
        if let Some(source) = self.source.take() {
            big_gtk_kit::source::remove(source);
        }
    }

    /// `current_gain` is read only on the first second of the fade-out.
    fn advance(&mut self, current_gain: impl FnOnce() -> Option<f64>) -> Step {
        if self.remaining_secs <= 1 {
            let action = std::mem::take(&mut self.action);
            let restore_gain = self.disarm();
            return Step::Expire {
                action,
                restore_gain,
            };
        }
        self.remaining_secs -= 1;
        if self.remaining_secs > FADE_SECS {
            return Step::Countdown;
        }
        if self.pre_fade_gain.is_none() {
            self.pre_fade_gain = current_gain();
        }
        let Some(pre_fade) = self.pre_fade_gain else {
            return Step::Countdown;
        };
        // As loud as a volume slider moved down evenly: its scale is cubic.
        let left = f64::from(self.remaining_secs) / f64::from(FADE_SECS);
        Step::Fade(pre_fade + 60.0 * left.log10())
    }
}

impl Drop for SleepTimer {
    fn drop(&mut self) {
        self.remove_source();
    }
}

/// A power action counting down in `notice`, whose button cancels it.
struct PowerCountdown {
    power: BigSystemPowerAction,
    notice: MediaNotice,
    message: String,
}

impl PowerCountdown {
    fn new(power: BigSystemPowerAction, notice: &MediaNotice) -> Self {
        Self {
            power,
            notice: notice.clone(),
            message: String::new(),
        }
    }

    fn show(&mut self, seconds: u32, on_cancel: impl FnOnce() + 'static) {
        let message = match self.power {
            BigSystemPowerAction::Suspend => ni18n(
                "The computer will suspend in {seconds} second",
                "The computer will suspend in {seconds} seconds",
                u64::from(seconds),
            ),
            BigSystemPowerAction::PowerOff => ni18n(
                "The computer will shut down in {seconds} second",
                "The computer will shut down in {seconds} seconds",
                u64::from(seconds),
            ),
        };
        self.message = message.replace("{seconds}", &seconds.to_string());
        self.notice
            .show_action(&self.message, &i18n("Cancel"), on_cancel);
    }

    /// Ask the system for the action once settings are saved. A refusal stays
    /// in the notice: the computer is still on, against what was asked.
    fn finish(self) {
        let Self { power, notice, .. } = self;
        let (doing, refused) = match power {
            BigSystemPowerAction::Suspend => (
                i18n("Sleep timer: suspending computer"),
                i18n("Could not suspend the computer: {error}"),
            ),
            BigSystemPowerAction::PowerOff => (
                i18n("Sleep timer: shutting down"),
                i18n("Could not shut down the computer: {error}"),
            ),
        };
        notice.show(&doing);
        #[expect(
            clippy::disallowed_methods,
            reason = "the owner of power actions, run after settings writes"
        )]
        let ask = move || power.run();
        crate::settings::saving::after_writes(move || {
            spawn_blocking_result(ask, move |answer| match answer {
                Ok(()) if power == BigSystemPowerAction::Suspend => {
                    notice.withdraw(&doing);
                }
                Ok(()) => {}
                Err(error) => {
                    log::warn!("sleep timer: {power:?} failed: {error}");
                    notice.show(&refused.replace("{error}", &error));
                }
            });
        });
    }
}

/// The power action a sleep-timer action id asks for.
fn power_action(action: &str) -> Option<BigSystemPowerAction> {
    match action {
        BIG_SLEEP_ACTION_SUSPEND => Some(BigSystemPowerAction::Suspend),
        BIG_SLEEP_ACTION_POWEROFF => Some(BigSystemPowerAction::PowerOff),
        _ => None,
    }
}

/// Close the player after a grace period when `action` asks for it, and return
/// the notice; any other action only pauses.
fn close_or_stay_paused(action: &str) -> String {
    if action != BIG_SLEEP_ACTION_QUIT {
        return paused_text();
    }
    glib::timeout_add_local_once(CLOSE_GRACE, || {
        if let Some(app) = gio::Application::default().and_downcast::<gtk::Application>() {
            crate::settings::saving::quit(&app);
        }
    });
    i18n("Sleep timer: closing player")
}

/// The notice of a timer that paused; it ends when playback goes on.
#[must_use]
pub fn paused_text() -> String {
    i18n("Sleep timer: playback paused")
}

/// Pictures of the sleep timer pages, and the size of their header picture
/// on each page.
pub struct SleepTimerArt {
    /// Header of the page shown while the timer runs.
    pub active: Option<gtk::Widget>,
    /// Header, minutes row and action row of the page that starts a timer.
    pub setup: [Option<gtk::Widget>; 3],
    /// Header size while the timer runs, then on the setup page.
    pub icon_sizes: (i32, i32),
}

/// The page a player shows for its sleep timer: the countdown with Cancel
/// while `timer` runs, else the minutes and action to start one, read from
/// and saved to `settings`. `close` runs after Cancel or Start and when the
/// countdown ends; `on_start` gets the minutes and the action id.
pub fn sleep_timer_page(
    timer: &SleepTimer,
    settings: &Settings,
    art: SleepTimerArt,
    anchor: &impl IsA<gtk::Widget>,
    on_cancel: impl Fn() + 'static,
    on_start: impl Fn(u32, String) + 'static,
    close: impl Fn() + 'static,
) -> adw::PreferencesPage {
    let SleepTimerArt {
        active,
        setup,
        icon_sizes: (active_size, setup_size),
    } = art;
    if timer.is_armed() {
        return countdown_page(
            timer.remaining_secs(),
            active,
            active_size,
            on_cancel,
            Rc::new(close),
        );
    }
    let saved_to = settings.clone();
    start_page(
        settings,
        setup,
        setup_size,
        anchor,
        move |minutes, action| {
            save_sleep_timer_preferences(Some(&saved_to), minutes, &action);
            on_start(minutes, action);
        },
        close,
    )
}

fn countdown_page(
    remaining: u32,
    header: Option<gtk::Widget>,
    icon_size: i32,
    on_cancel: impl Fn() + 'static,
    close: Rc<dyn Fn()>,
) -> adw::PreferencesPage {
    use big_media_widgets::display::sleep_timer::{
        BigSleepTimerActiveLabels, BigSleepTimerActivePage, BigSleepTimerActiveSpec,
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "the owner of the sleep timer pages"
    )]
    let page = BigSleepTimerActivePage::new(
        BigSleepTimerActiveSpec {
            labels: BigSleepTimerActiveLabels {
                title: i18n("Timer Active"),
                cancel_button: i18n("Cancel Timer"),
            },
            remaining_seconds: remaining,
            icon_size,
        },
        header,
    );
    let ended = close.clone();
    page.start_preview_countdown(remaining, move || ended());
    page.cancel_button().connect_clicked(move |_| {
        on_cancel();
        close();
    });
    page.into_page()
}

fn start_page(
    settings: &Settings,
    [header, minutes_art, action_art]: [Option<gtk::Widget>; 3],
    icon_size: i32,
    anchor: &impl IsA<gtk::Widget>,
    start: impl Fn(u32, String) + 'static,
    close: impl Fn() + 'static,
) -> adw::PreferencesPage {
    use big_media_widgets::display::sleep_timer::{
        BigSleepTimerSetupPage, BigSleepTimerSetupSpec, connect_sleep_timer_start_with_close,
    };
    let (saved_minutes, saved_action) = load_sleep_timer_preferences(Some(settings));
    #[expect(
        clippy::disallowed_methods,
        reason = "the owner of the sleep timer pages"
    )]
    let page = BigSleepTimerSetupPage::new(
        BigSleepTimerSetupSpec {
            labels: sleep_timer_setup_labels(),
            actions: sleep_timer_actions(),
            saved_minutes,
            saved_action_id: saved_action,
            icon_size,
        },
        header,
        minutes_art,
        action_art,
    );
    connect_sleep_timer_start_with_close(
        &page,
        anchor.upcast_ref(),
        move |_, minutes, action| start(minutes, action),
        close,
    );
    page.into_page()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn armed(minutes: u32) -> SleepTimer {
        let mut timer = SleepTimer::default();
        timer.arm(minutes, "pause".into());
        timer
    }

    fn advance_to(timer: &mut SleepTimer, remaining_secs: u32, gain: f64) {
        while timer.remaining_secs > remaining_secs {
            timer.advance(|| Some(gain));
        }
    }

    #[test]
    fn fade_starts_from_current_gain() {
        let mut timer = armed(1);
        advance_to(&mut timer, 11, 8.0);
        assert_eq!(timer.advance(|| Some(-3.0)), Step::Fade(-3.0));
        advance_to(&mut timer, 6, 9.0);
        // Half of the slider is an eighth of the sound, 18 dB less.
        let Step::Fade(gain) = timer.advance(|| Some(9.0)) else {
            panic!("the fade goes on");
        };
        assert!((gain - -21.06).abs() < 0.01, "{gain}");
    }

    #[test]
    fn cancel_mid_fade_restores_gain() {
        let mut timer = armed(1);
        advance_to(&mut timer, 5, 60.0);
        assert_eq!(timer.disarm(), Some(60.0));
        assert_eq!(timer.remaining_secs, 0);

        let mut timer = armed(1);
        advance_to(&mut timer, 30, 60.0);
        assert_eq!(timer.disarm(), None, "no fade, nothing to restore");
    }

    #[test]
    fn expiry_returns_action_and_gain() {
        let mut timer = armed(1);
        timer.action = BIG_SLEEP_ACTION_SUSPEND.into();
        advance_to(&mut timer, 1, 70.0);
        assert_eq!(
            timer.advance(|| Some(0.0)),
            Step::Expire {
                action: BIG_SLEEP_ACTION_SUSPEND.into(),
                restore_gain: Some(70.0),
            }
        );
        assert_eq!(timer.remaining_secs, 0);
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn power_action_waits_for_cancel() {
        gtk::init().unwrap();
        adw::init().unwrap();
        let notice = MediaNotice::new();
        let banner = notice.widget();
        let mut timer = SleepTimer::default();
        // The source never runs: the test ticks by hand, short of the action.
        timer.start(1, BIG_SLEEP_ACTION_POWEROFF.into(), None, || {});
        for _ in 0..59 {
            assert!(!timer.tick(None, &notice, || {}));
        }
        assert!(!banner.is_revealed());
        assert!(timer.tick(None, &notice, || {}), "playback pauses");
        assert_eq!(banner.title(), "The computer will shut down in 30 seconds");

        let pressed = Rc::new(std::cell::Cell::new(false));
        let press = pressed.clone();
        assert!(!timer.tick(None, &notice, move || press.set(true)));
        assert_eq!(banner.title(), "The computer will shut down in 29 seconds");
        assert_eq!(timer.remaining_secs(), 29);
        assert_eq!(banner.button_label().as_deref(), Some("Cancel"));
        banner.emit_by_name::<()>("button-clicked", &[]);
        assert!(pressed.get());

        assert!(!timer.tick(None, &notice, || {}));
        timer.cancel(None);
        assert!(!timer.is_armed());
        assert!(!banner.is_revealed(), "a cancel from elsewhere closes it");
    }

    #[test]
    fn minutes_saturate_to_seconds() {
        assert_eq!(armed(30).remaining_secs, 1800);
        assert_eq!(armed(u32::MAX).remaining_secs, u32::MAX);
    }
}
