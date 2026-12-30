//! The bar and window shape rows of the Appearance preferences: controls bar
//! (radius, margins, padding, folded in one expander row), and the window corner
//! radius and window-button sizing. The Buttons group stands among them.

use std::rc::Rc;

use adw::prelude::*;
use big_media_data::i18n::{gettext_noop, i18n};
use big_media_data::settings::{Settings, keys};
use big_player_ui::preference_rows::{add_combo_row, add_spin_int_row, add_switch_row};
use big_relm4_components::layout::preferences::BigPreferencesGroupSpec;

use super::buttons_group::build_buttons_group;
use crate::video::ui::appearance::is_floating;

/// Add the look of the controls and their buttons to `page` before its color
/// rows, and the shape groups after them.
pub(in crate::video) fn add_layout_groups(
    page: &adw::PreferencesPage,
    settings: &Settings,
    on_changed: &Rc<dyn Fn()>,
) {
    page.add(&build_window_group(settings, on_changed));
    let shape = build_controls_bar_group(settings, on_changed);
    // The islands have one shape.
    shape.set_visible(!is_floating(settings));
    page.insert(&build_look_group(settings, on_changed, &shape), 0);
    page.insert(&build_buttons_group(settings, on_changed), 1);
    page.add(&shape);
}

fn build_look_group(
    settings: &Settings,
    on_changed: &Rc<dyn Fn()>,
    shape: &adw::PreferencesGroup,
) -> adw::PreferencesGroup {
    let group = BigPreferencesGroupSpec::new(i18n("Controls over the Video")).build();
    let on_changed = on_changed.clone();
    let shape = shape.downgrade();
    add_combo_row(
        &group,
        &i18n("Controls Style"),
        "",
        &[&i18n("Floating"), &i18n("Full-Width Bars")],
        &["floating", "bars"],
        keys::UI_LOOK,
        settings,
        move |look| {
            if let Some(shape) = shape.upgrade() {
                shape.set_visible(look == "bars");
            }
            on_changed();
        },
    );
    group
}

fn build_controls_bar_group(
    settings: &Settings,
    on_changed: &Rc<dyn Fn()>,
) -> adw::PreferencesGroup {
    let bar_group = BigPreferencesGroupSpec::new(i18n("Controls Bar")).build();

    let spin_items: &[(&str, keys::IntKey, f64, f64)] = &[
        (
            gettext_noop("Corner Radius"),
            keys::UI_CONTROLS_RADIUS,
            0.0,
            48.0,
        ),
        (
            gettext_noop("Bottom Margin"),
            keys::UI_CONTROLS_MARGIN_BOTTOM,
            0.0,
            100.0,
        ),
        (
            gettext_noop("Side Margin"),
            keys::UI_CONTROLS_MARGIN_SIDE,
            0.0,
            100.0,
        ),
        (
            gettext_noop("Padding Top"),
            keys::UI_CONTROLS_PADDING_TOP,
            0.0,
            48.0,
        ),
        (
            gettext_noop("Padding Bottom"),
            keys::UI_CONTROLS_PADDING_BOTTOM,
            0.0,
            48.0,
        ),
        (
            gettext_noop("Padding Left"),
            keys::UI_CONTROLS_PADDING_LEFT,
            0.0,
            48.0,
        ),
        (
            gettext_noop("Padding Right"),
            keys::UI_CONTROLS_PADDING_RIGHT,
            0.0,
            48.0,
        ),
    ];
    let shape = adw::ExpanderRow::builder()
        .title(i18n("Customize Bar Shape"))
        .subtitle(i18n("Corner radius, margins and padding"))
        .build();
    bar_group.add(&shape);
    for (label, key, min, max) in spin_items {
        let on_changed = on_changed.clone();
        let row = add_spin_int_row(
            &bar_group,
            &i18n(label),
            "",
            *key,
            *min,
            *max,
            1.0,
            settings,
            move |_| on_changed(),
        );
        // The shared row builder appends to a group; these rows live in the expander.
        bar_group.remove(&row);
        shape.add_row(&row);
    }
    bar_group
}

fn build_window_group(settings: &Settings, on_changed: &Rc<dyn Fn()>) -> adw::PreferencesGroup {
    let window_group = BigPreferencesGroupSpec::new(i18n("Window")).build();
    let custom_radius = add_switch_row(
        &window_group,
        &i18n("Custom Window Corner Radius"),
        "",
        keys::UI_WINDOW_RADIUS_CUSTOM,
        settings,
        notify(on_changed),
    );
    let window_radius_row = add_spin_int_row(
        &window_group,
        &i18n("Window Corner Radius"),
        "",
        keys::UI_WINDOW_RADIUS,
        0.0,
        48.0,
        1.0,
        settings,
        notify(on_changed),
    );
    custom_radius
        .bind_property("active", &window_radius_row, "visible")
        .sync_create()
        .build();
    add_switch_row(
        &window_group,
        &i18n("Window Buttons Follow Custom Size"),
        &i18n("Also resize the minimize, maximize and close buttons"),
        keys::UI_WINDOW_BUTTON_CUSTOM_SIZE,
        settings,
        notify(on_changed),
    );
    window_group
}

/// A row change handler that only reapplies the layout.
pub(super) fn notify<T>(on_changed: &Rc<dyn Fn()>) -> impl Fn(T) + 'static {
    let on_changed = on_changed.clone();
    move |_| on_changed()
}
