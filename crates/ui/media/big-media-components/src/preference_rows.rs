//! Small libadwaita preference-row builders for media apps.
//!
//! These helpers know GTK/libadwaita layout only. Apps pass current values and
//! callbacks, so the same rows work with players, converters, and daemons with
//! optional UI.

use adw::prelude::*;
use big_media_widgets::input::spin_button::{
    BigSpinRange, BigSpinRow, BigSpinRowSpec, read_typed_numbers,
};
use big_relm4_components::input::spin_row;
use gtk::glib;

use crate::text::{decimal_text, precise_time};
use crate::time::parse_playback_time;

/// Append an [`adw::SwitchRow`] bound to `on_change` to `group`.
pub fn switch_row(
    group: &adw::PreferencesGroup,
    title: &str,
    subtitle: &str,
    active: bool,
    on_change: impl Fn(bool) + 'static,
) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder()
        .title(title)
        .active(active)
        .build();
    if !subtitle.is_empty() {
        row.set_subtitle(subtitle);
    }
    row.connect_active_notify(move |r| on_change(r.is_active()));
    group.add(&row);
    row
}

/// Append an [`adw::ComboRow`] listing `labels` with `selected` chosen.
pub fn combo_row(
    group: &adw::PreferencesGroup,
    title: &str,
    subtitle: &str,
    labels: &[&str],
    selected: u32,
    on_change: impl Fn(u32) + 'static,
) -> adw::ComboRow {
    let row = big_relm4_components::input::dropdown::build(
        adw::ComboRow::builder()
            .title(title)
            .model(&gtk::StringList::new(labels))
            .selected(selected.min(labels.len().saturating_sub(1) as u32)),
    );
    if !subtitle.is_empty() {
        row.set_subtitle(subtitle);
    }
    row.connect_selected_notify(move |row| on_change(row.selected()));
    group.add(&row);
    row
}

/// Append an integer-valued [`adw::SpinRow`] over `[min, max]` with step `step`.
pub fn spin_int_row(
    group: &adw::PreferencesGroup,
    title: &str,
    subtitle: &str,
    value: i32,
    min: f64,
    max: f64,
    step: f64,
    on_change: impl Fn(i32) + 'static,
) -> adw::SpinRow {
    let adjustment = gtk::Adjustment::new(f64::from(value), min, max, step, step * 10.0, 0.0);
    add_spin_row(group, title, subtitle, &adjustment, 0, move |value| {
        on_change(value as i32);
    })
}

/// Append a floating-point [`adw::SpinRow`] showing `digits` decimal places.
#[expect(
    clippy::too_many_arguments,
    reason = "each argument is one property of the row"
)]
pub fn spin_double_row(
    group: &adw::PreferencesGroup,
    title: &str,
    subtitle: &str,
    value: f64,
    min: f64,
    max: f64,
    step: f64,
    digits: u32,
    on_change: impl Fn(f64) + 'static,
) -> adw::SpinRow {
    let adjustment = gtk::Adjustment::new(value, min, max, step, step * 10.0, 0.0);
    add_spin_row(group, title, subtitle, &adjustment, digits, on_change)
}

fn add_spin_row(
    group: &adw::PreferencesGroup,
    title: &str,
    subtitle: &str,
    adjustment: &gtk::Adjustment,
    digits: u32,
    on_change: impl Fn(f64) + 'static,
) -> adw::SpinRow {
    let row = spin_row::builder()
        .title(title)
        .adjustment(adjustment)
        .digits(digits)
        .build();
    if !subtitle.is_empty() {
        row.set_subtitle(subtitle);
    }
    use_language_decimals(&row);
    adjustment.connect_value_changed(move |adjustment| on_change(adjustment.value()));
    group.add(&row);
    row
}

/// Write the numbers of `row` with the separator of the interface's language,
/// and read them with either a point or a comma. GTK itself follows the C
/// numeric locale the players run with.
pub fn use_language_decimals(row: &adw::SpinRow) {
    read_typed_numbers(row);
    if row.digits() > 0 {
        // GTK would refuse the comma's key.
        row.set_numeric(false);
        row.connect_output(|row| {
            row.set_text(&decimal_text(row.value(), row.digits() as usize));
            true
        });
        row.update();
    }
}

/// Append an [`adw::EntryRow`] with optional `tooltip_text` to `group`.
pub fn entry_row(
    group: &adw::PreferencesGroup,
    title: &str,
    tooltip_text: &str,
    text: &str,
    on_change: impl Fn(&str) + 'static,
) -> adw::EntryRow {
    let row = big_relm4_components::input::entry_row::build(
        adw::EntryRow::builder().title(title).text(text),
    );
    if !tooltip_text.is_empty() {
        row.set_tooltip_text(Some(tooltip_text));
    }
    row.connect_changed(move |r| on_change(&r.text()));
    group.add(&row);
    row
}

/// A row for a moment of a recording `duration` seconds long, starting at
/// `value`: written as clock time to the hundredth, and typed as clock time or
/// plain seconds.
#[must_use]
pub fn playback_time_row(title: impl Into<String>, value: f64, duration: f64) -> BigSpinRow {
    let range = BigSpinRange::new(0.0, duration, 0.1, 5.0);
    let row = BigSpinRow::new(
        BigSpinRowSpec::new(title, value, range)
            .digits(2)
            .width_chars(11),
    );
    row.spin()
        .connect_input(|spin| Some(parse_playback_time(&spin.text()).ok_or(())));
    row.spin().connect_output(|spin| {
        let text = precise_time(spin.value());
        if spin.text() != text {
            spin.set_text(&text);
        }
        spin.update_property(&[gtk::accessible::Property::ValueText(&text)]);
        glib::Propagation::Stop
    });
    // The first text was written before the row's own format was set.
    row.spin().update();
    row
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    #[ignore = "requires an isolated GTK session"]
    #[expect(clippy::disallowed_methods, reason = "tests the rows the owner builds")]
    fn unreadable_number_keeps_the_saved_one() {
        gtk::init().expect("isolated GTK session");
        adw::init().expect("libadwaita");
        crate::install_media_components_translator(|message| match message {
            "decimal separator\u{4}." => ",".to_string(),
            other => other.to_string(),
        });
        let group = adw::PreferencesGroup::new();
        let saved = Rc::new(Cell::new(0.0));
        let save = |saved: &Rc<Cell<f64>>| {
            let saved = saved.clone();
            move |value| saved.set(value)
        };
        let decimal = spin_double_row(
            &group,
            "Extra Volume",
            "",
            6.0,
            0.0,
            20.0,
            0.5,
            1,
            save(&saved),
        );
        let whole = spin_int_row(&group, "Maximum Volume", "", 172, 100.0, 300.0, 5.0, {
            let save = save(&saved);
            move |value| save(f64::from(value))
        });
        for (row, typed, value) in [
            (&decimal, "4,5", 4.5),
            (&decimal, "2.5", 2.5),
            (&decimal, "", 2.5),
            (&decimal, "abc", 2.5),
            (&decimal, "21", 2.5),
            (&whole, "150", 150.0),
            (&whole, "", 150.0),
            (&whole, "abc", 150.0),
            (&whole, "20", 150.0),
        ] {
            row.set_text(typed);
            row.update();
            assert_eq!((row.value(), saved.get()), (value, value), "{typed:?}");
        }
        assert_eq!(decimal.text(), "2,5");
    }
}
