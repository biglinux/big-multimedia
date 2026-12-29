//! Days as a person says them.

use gtk::glib;

use big_media_data::i18n::i18n;

/// The day of `at`: "Today", "Yesterday" or its date.
pub(super) fn day_in_words(at: &glib::DateTime) -> String {
    match days_since(at) {
        Some(0) => i18n("Today"),
        Some(1) => i18n("Yesterday"),
        _ => date_in_words(at),
    }
}

/// The date of `at`, with the year where it may not be this one.
pub(super) fn date_in_words(at: &glib::DateTime) -> String {
    // The month by its name, as this language writes a date.
    let form = if days_since(at).is_some_and(|days| days < 300) {
        i18n("%B %-d")
    } else {
        i18n("%B %-d, %Y")
    };
    at.format(&form).map_or_default(Into::into)
}

/// How many midnights there were since `then`.
pub(super) fn days_since(then: &glib::DateTime) -> Option<i32> {
    let day = |at: &glib::DateTime| {
        let (year, month, day) = at.ymd();
        glib::DateTime::from_utc(year, month, day, 0, 0, 0.0).ok()
    };
    let now = glib::DateTime::now_local().ok()?;
    let days = day(&now)?.difference(&day(then)?).as_days();
    i32::try_from(days).ok()
}
