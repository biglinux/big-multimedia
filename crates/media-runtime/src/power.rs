//! The computer suspends or shuts down, after a countdown a person can stop.

use big_media_app::desktop::BigSystemPowerAction;
use big_media_components::player_chrome::spawn_blocking_result;

use crate::i18n::{i18n, ni18n};

/// Time to cancel before the computer suspends or shuts down.
pub const COUNTDOWN_SECS: u32 = 30;

/// What to say while `power` is `seconds` away.
#[must_use]
pub fn countdown_text(power: BigSystemPowerAction, seconds: u32) -> String {
    let text = match power {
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
    text.replace("{seconds}", &seconds.to_string())
}

/// Ask the system for `power` once settings are saved. `answered` gets the
/// refusal in words when the computer stays as it is.
pub fn ask_system(
    power: BigSystemPowerAction,
    answered: impl FnOnce(Result<(), String>) + 'static,
) {
    #[expect(
        clippy::disallowed_methods,
        reason = "the owner of power actions, run after settings writes"
    )]
    let ask = move || power.run();
    crate::settings::saving::after_writes(move || {
        spawn_blocking_result(ask, move |answer| {
            answered(answer.map_err(|error| {
                log::warn!("{power:?} was refused: {error}");
                let refused = match power {
                    BigSystemPowerAction::Suspend => {
                        i18n("Could not suspend the computer: {error}")
                    }
                    BigSystemPowerAction::PowerOff => {
                        i18n("Could not shut down the computer: {error}")
                    }
                };
                refused.replace("{error}", &error)
            }));
        });
    });
}
