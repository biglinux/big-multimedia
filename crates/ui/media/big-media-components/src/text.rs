//! Process-local text hook for reusable GTK components.
//!
//! Components inside this crate never bind a gettext domain directly so
//! they can ship in a shared crate. Each app installs a translator
//! function via [`install_media_components_translator`] at startup, and
//! [`text`] funnels every UI string through it.

use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;

use big_media_widgets::time::playback_time_hundredths;

type Translator = Rc<dyn Fn(&str) -> String>;

thread_local! {
    static TRANSLATOR: RefCell<Option<Translator>> = RefCell::new(None);
}

/// Install a translator callback for the current thread.
///
/// Subsequent calls to [`text`] route through `translator`. The closure
/// is stored as an `Rc<dyn Fn>` so it must be cheap to share. Repeated
/// calls replace the previously installed translator.
///
/// # Examples
///
/// ```
/// use big_media_components::install_media_components_translator;
///
/// install_media_components_translator(|message| {
///     // Hand off to gettext, fluent, or any other backend.
///     message.to_string()
/// });
/// ```
pub fn install_media_components_translator<F>(translator: F)
where
    F: Fn(&str) -> String + 'static,
{
    replace_media_components_translator(Some(Rc::new(translator)));
}

fn replace_media_components_translator(translator: Option<Translator>) {
    TRANSLATOR.with(|slot| {
        *slot.borrow_mut() = translator;
    });
}

#[cfg(test)]
fn clear_media_components_translator_for_tests() {
    replace_media_components_translator(None);
}

/// Marks a literal for `xgettext` without translating it, for text kept in a
/// const and shown later through [`text`].
#[must_use]
pub const fn gettext_noop(message: &'static str) -> &'static str {
    message
}

/// `value` with `places` decimals, written with the decimal separator of the
/// interface language ("1,5" in Portuguese). The players run with the C
/// numeric locale that libmpv requires, so the separator comes from the catalog.
#[must_use]
pub fn decimal_text(value: f64, places: usize) -> String {
    let separator = ptext("decimal separator", ".");
    format!("{value:.places$}").replace('.', &separator)
}

/// 1×, 1.5×, 32×, for zooms and speeds: a decimal only where it tells zooms apart.
#[must_use]
pub fn times_text(times: f64) -> String {
    let decimals = usize::from(times < 9.95 && (times - times.round()).abs() >= 0.05);
    format!("{}×", decimal_text(times, decimals))
}

/// [`decimal_text`] with as few decimals as tell `value`, and `most` of them:
/// "48", "44,1".
#[must_use]
pub fn short_decimal_text(value: f64, most: usize) -> String {
    let digits = format!("{value:.most$}");
    let places = digits
        .split_once('.')
        .map_or(0, |(_, decimals)| decimals.trim_end_matches('0').len());
    decimal_text(value, places)
}

/// A place in a file to hundredths of a second, "1:02,50".
#[must_use]
pub fn precise_time(seconds: f64) -> String {
    playback_time_hundredths(seconds).replace('.', &ptext("decimal separator", "."))
}

/// `msgid` within `context`, as gettext's `pgettext` looks it up: the catalog
/// keys it as `context` and `msgid` joined by U+0004, and an untranslated key
/// gives back `msgid` alone.
#[must_use]
pub fn ptext(context: &str, msgid: &str) -> String {
    let key = format!("{context}\u{4}{msgid}");
    let translated = text(&key);
    if translated == key {
        msgid.to_string()
    } else {
        translated
    }
}

/// Translate `message` through the currently installed translator.
///
/// Returns `message.to_string()` when no translator has been installed,
/// keeping widgets usable in plain English during early startup and in
/// crate-local unit tests.
#[must_use]
pub fn text(message: &str) -> String {
    TRANSLATOR.with(|slot| {
        slot.borrow()
            .as_ref()
            .map_or_else(|| message.to_string(), |translator| translator(message))
    })
}

/// `text` with its letters stripped of accents, for matching and ordering
/// names people write either way ("Ágata", "Agata").
#[must_use]
pub(crate) fn without_accents(text: &str) -> Cow<'_, str> {
    if text.is_ascii() {
        return Cow::Borrowed(text);
    }
    let mut plain = gtk::glib::normalize(text, gtk::glib::NormalizeMode::Default).to_string();
    plain.retain(|character| !('\u{300}'..='\u{36f}').contains(&character));
    Cow::Owned(plain)
}

/// `text` as a search reads it: without accents or case.
#[must_use]
pub fn search_text(text: &str) -> String {
    without_accents(text).to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::{
        clear_media_components_translator_for_tests, decimal_text,
        install_media_components_translator, ptext, short_decimal_text, text, times_text,
    };

    #[test]
    fn a_zoom_has_a_decimal_only_while_small() {
        let labels = [1.0, 1.2, 1.44, 9.96, 32.4].map(times_text);
        assert_eq!(labels, ["1×", "1.2×", "1.4×", "10×", "32×"]);
    }

    #[test]
    fn text_returns_original_message_without_installed_translator() {
        clear_media_components_translator_for_tests();

        assert_eq!(text("Volume"), "Volume");
    }

    #[test]
    fn installed_translator_receives_message_text() {
        clear_media_components_translator_for_tests();
        install_media_components_translator(|message| format!("translated:{message}"));

        assert_eq!(text("Volume"), "translated:Volume");
    }

    #[test]
    fn repeated_install_replaces_previous_translator() {
        clear_media_components_translator_for_tests();
        install_media_components_translator(|message| format!("first:{message}"));
        install_media_components_translator(|message| format!("second:{message}"));

        assert_eq!(text("Volume"), "second:Volume");
    }

    #[test]
    fn context_text_falls_back_to_msgid() {
        clear_media_components_translator_for_tests();
        install_media_components_translator(|message| match message {
            "decimal separator\u{4}." => ",".to_string(),
            other => other.to_string(),
        });

        let (context, other, msgid) = ("decimal separator", "other context", ".");
        assert_eq!(ptext(context, msgid), ",");
        assert_eq!(ptext(other, msgid), ".");
        clear_media_components_translator_for_tests();
    }

    #[test]
    fn decimals_follow_interface_separator() {
        clear_media_components_translator_for_tests();
        install_media_components_translator(|message| match message {
            "decimal separator\u{4}." => ",".to_string(),
            other => other.to_string(),
        });

        assert_eq!(decimal_text(-2.5, 1), "-2,5");
        for (value, most, told) in [
            (44.1, 3, "44,1"),
            (22.05, 3, "22,05"),
            (24_000.0 / 1001.0, 3, "23,976"),
            (100.0, 3, "100"),
            (10.0, 0, "10"),
        ] {
            assert_eq!(short_decimal_text(value, most), told);
        }
        clear_media_components_translator_for_tests();
    }
}
