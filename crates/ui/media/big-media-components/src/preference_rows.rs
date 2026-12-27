//! Small libadwaita preference-row builders for media apps.
//!
//! These helpers know GTK/libadwaita layout only. Apps pass current values and
//! callbacks, so the same rows work with players, converters, and daemons with
//! optional UI.

use adw::prelude::*;
use big_media_widgets::input::preference_cards::BigSpinRange;
use big_media_widgets::input::spin_button::{BigSpinRow, BigSpinRowSpec, read_typed_numbers};
use big_relm4_components::input::spin_row;
use gtk::glib;

use crate::text::{decimal_text, ptext};
use crate::time::{parse_playback_time, playback_time_hundredths};

#[derive(Debug, Clone, PartialEq, Eq)]
struct PreferenceSwitchRowSpec {
    title: String,
    subtitle: Option<String>,
    active: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct PreferenceSpinRowSpec {
    title: String,
    subtitle: Option<String>,
    value: f64,
    minimum: f64,
    maximum: f64,
    step: f64,
    page_increment: f64,
    digits: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PreferenceEntryRowSpec {
    title: String,
    tooltip_text: Option<String>,
    text: String,
}

/// Append an [`adw::SwitchRow`] bound to `on_change` to `group`.
pub fn switch_row(
    group: &adw::PreferencesGroup,
    title: &str,
    subtitle: &str,
    active: bool,
    on_change: impl Fn(bool) + 'static,
) -> adw::SwitchRow {
    let spec = switch_row_spec(title, subtitle, active);
    let row = adw::SwitchRow::builder()
        .title(&spec.title)
        .active(spec.active)
        .build();
    if let Some(subtitle) = spec.subtitle.as_deref() {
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
    let spec = spin_row_spec(title, subtitle, f64::from(value), min, max, step, 0);
    add_spin_row(group, &spec, move |value| on_change(value as i32))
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
    let spec = spin_row_spec(title, subtitle, value, min, max, step, digits);
    add_spin_row(group, &spec, on_change)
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

fn add_spin_row(
    group: &adw::PreferencesGroup,
    spec: &PreferenceSpinRowSpec,
    on_change: impl Fn(f64) + 'static,
) -> adw::SpinRow {
    let adj = gtk::Adjustment::new(
        spec.value,
        spec.minimum,
        spec.maximum,
        spec.step,
        spec.page_increment,
        0.0,
    );
    let row = spin_row::builder()
        .title(&spec.title)
        .adjustment(&adj)
        .digits(spec.digits)
        .build();
    if let Some(subtitle) = spec.subtitle.as_deref() {
        row.set_subtitle(subtitle);
    }
    use_language_decimals(&row);
    adj.connect_value_changed(move |a| on_change(a.value()));
    group.add(&row);
    row
}

/// Append an [`adw::EntryRow`] with optional `tooltip_text` to `group`.
pub fn entry_row(
    group: &adw::PreferencesGroup,
    title: &str,
    tooltip_text: &str,
    text: &str,
    on_change: impl Fn(&str) + 'static,
) -> adw::EntryRow {
    let spec = entry_row_spec(title, tooltip_text, text);
    let row = big_relm4_components::input::entry_row::build(
        adw::EntryRow::builder().title(&spec.title).text(&spec.text),
    );
    if let Some(tooltip_text) = spec.tooltip_text.as_deref() {
        row.set_tooltip_text(Some(tooltip_text));
    }
    row.connect_changed(move |r| on_change(&r.text()));
    group.add(&row);
    row
}

fn switch_row_spec(title: &str, subtitle: &str, active: bool) -> PreferenceSwitchRowSpec {
    PreferenceSwitchRowSpec {
        title: title.to_string(),
        subtitle: optional_non_empty_text(subtitle),
        active,
    }
}

fn spin_row_spec(
    title: &str,
    subtitle: &str,
    value: f64,
    minimum: f64,
    maximum: f64,
    step: f64,
    digits: u32,
) -> PreferenceSpinRowSpec {
    PreferenceSpinRowSpec {
        title: title.to_string(),
        subtitle: optional_non_empty_text(subtitle),
        value,
        minimum,
        maximum,
        step,
        page_increment: spin_page_increment(step),
        digits,
    }
}

fn entry_row_spec(title: &str, tooltip_text: &str, text: &str) -> PreferenceEntryRowSpec {
    PreferenceEntryRowSpec {
        title: title.to_string(),
        tooltip_text: optional_non_empty_text(tooltip_text),
        text: text.to_string(),
    }
}

fn optional_non_empty_text(text: &str) -> Option<String> {
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

fn spin_page_increment(step: f64) -> f64 {
    step * 10.0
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
        let text =
            playback_time_hundredths(spin.value()).replace('.', &ptext("decimal separator", "."));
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

    #[test]
    fn empty_optional_text_is_omitted() {
        assert_eq!(optional_non_empty_text(""), None);
        assert_eq!(optional_non_empty_text("Shown"), Some("Shown".to_string()));
    }

    #[test]
    fn switch_spec_preserves_subtitle_contract() {
        let switch_spec = switch_row_spec("Shuffle", "Keep current track first", true);
        assert_eq!(switch_spec.title, "Shuffle");
        assert_eq!(
            switch_spec.subtitle,
            Some("Keep current track first".to_string())
        );
        assert!(switch_spec.active);
    }

    #[test]
    fn spin_specs_keep_increment_and_digits() {
        assert_eq!(spin_page_increment(0.25), 2.5);

        let double_spec = spin_row_spec("Speed", "", 1.25, 0.25, 4.0, 0.25, 2);
        assert_eq!(double_spec.subtitle, None);
        assert_eq!(double_spec.value, 1.25);
        assert_eq!(double_spec.page_increment, 2.5);
        assert_eq!(double_spec.digits, 2);
    }

    #[test]
    fn entry_keeps_optional_text() {
        let entry_spec = entry_row_spec("Command", "Shell-free argv", "mpv");
        assert_eq!(entry_spec.title, "Command");
        assert_eq!(entry_spec.tooltip_text, Some("Shell-free argv".to_string()));
        assert_eq!(entry_spec.text, "mpv");
    }
}
