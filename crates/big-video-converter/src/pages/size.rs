//! The largest file wanted, and how a video is made to fit in it.

use adw::prelude::*;
use big_media_convert::Fitting;
use big_media_data::i18n::i18n;
use big_media_widgets::input::preference_cards::BigSpinRange;
use big_media_widgets::input::spin_button::accessible_spin_button;

use crate::choices::{Limit, TARGETS};
use crate::controls::Controls;
use crate::names;

pub fn fill(content: &gtk::Box, controls: &mut Controls) {
    content.set_spacing(24);
    let places = adw::PreferencesGroup::builder()
        .title(i18n("Where the Video Is Going"))
        .description(i18n("Every converted video comes out no bigger than this."))
        .build();
    let mut limits = vec![(
        Limit::None,
        i18n("No limit"),
        i18n("The size follows the quality"),
    )];
    limits.extend(TARGETS.iter().map(|target| {
        let size = names::whole_size(target.bytes);
        (Limit::Place(target), names::target(target), size)
    }));
    limits.push((Limit::Custom, i18n("Another size"), i18n("In megabytes")));
    let rows = controls.rows(
        |choices| choices.limit,
        |choices, limit| choices.limit = limit,
        limits,
    );
    for row in &rows {
        places.add(row);
    }
    if let Some(another) = rows.last() {
        another.add_suffix(&megabytes(controls));
    }
    content.append(&places);

    let ways = adw::PreferencesGroup::builder()
        .title(i18n("How to Fit It"))
        .build();
    let offered = [Fitting::Automatic, Fitting::Detail, Fitting::Files]
        .map(|fitting| (fitting, names::fitting(fitting), about(fitting)));
    let rows = controls.rows(
        |choices| choices.fitting,
        |choices, fitting| choices.fitting = fitting,
        offered.into(),
    );
    for row in &rows {
        ways.add(row);
    }
    controls.enable(&ways, |choices| choices.limit != Limit::None);
    content.append(&ways);
}

fn about(fitting: Fitting) -> String {
    match fitting {
        Fitting::Automatic => i18n(
            "Copies what already fits, lowers the bitrate and the resolution, and splits only when nothing else fits",
        ),
        Fitting::Detail => {
            i18n("Only the bitrate goes down; refuses a video that would need a smaller picture")
        }
        Fitting::Files => i18n("Keeps the quality and makes several files, each under the size"),
    }
}

/// The size of [`Limit::Custom`]; changing it chooses that.
fn megabytes(controls: &mut Controls) -> gtk::SpinButton {
    let range = BigSpinRange {
        min: 1.0,
        max: 1_000_000.0,
        step: 1.0,
        page_step: 10.0,
    };
    let spin = accessible_spin_button(&i18n("Size in megabytes"), range, 1.0, 0, 7);
    spin.set_valign(gtk::Align::Center);
    controls.number(
        &spin,
        |choices| choices.custom_megabytes,
        |choices, megabytes| {
            if megabytes.total_cmp(&choices.custom_megabytes).is_ne() {
                choices.custom_megabytes = megabytes;
                choices.limit = Limit::Custom;
            }
        },
    );
    spin
}
